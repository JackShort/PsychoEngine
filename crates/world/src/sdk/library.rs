//! Safe compile-time purity classification and runtime deep-freeze support for
//! `useLibrary(name)` gameplay helper modules.
//!
//! Stateful libraries (top-level `let`/`var`, mutable containers, top-level
//! `useLibrary` calls, or module-level `const` bindings mutated inside any
//! function) always execute a fresh factory scope per call.
//!
//! Pure data literals (`return <JSON>`) and verified stateless helper modules
//! (only immutable top-level `const` tables and pure functions) are evaluated
//! lazily once per VM session, deep-frozen in native host code via
//! `__engineFreeze`, and reused across calls and ticks. Plain-object exports
//! (up to 256 top-level keys) return a fresh top-level shallow copy sharing
//! the frozen nested tables and functions, preserving per-call top-level
//! scratch attachment (e.g. `m.nodes = routes()`) with zero reconstruction
//! cost and zero possibility of cross-call mutation leaks.

use psychoscript::{HostCtx, HostFunction, Val};
use std::collections::HashSet;

#[cfg(any(feature = "compiler", test))]
use crate::Result;

/// Recursively freeze an object/array/function graph in place using `HostCtx`.
/// Handles cycles via `object_id` deduplication. Runs in native/WASM host code
/// so freezing large static tables consumes a single VM step.
pub(crate) fn deep_freeze<'a>(cx: &mut HostCtx<'a>, root: Val<'a>) {
    let mut stack = vec![root];
    let mut seen = HashSet::new();
    while let Some(v) = stack.pop() {
        let Some(id) = cx.object_id(v) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        if let Some(len) = cx.array_len(v) {
            for i in 0..len {
                if let Ok(elem) = cx.get_index(v, i as u32)
                    && cx.object_id(elem).is_some()
                {
                    stack.push(elem);
                }
            }
        } else {
            let mut props = Vec::new();
            let _ = cx.for_each_own(v, |_k, prop| {
                props.push(prop);
                Ok(())
            });
            for prop in props {
                if cx.object_id(prop).is_some() {
                    stack.push(prop);
                }
            }
            // Not enumerable, but it would keep state between calls.
            if cx.type_of(v) == "function"
                && let Ok(prototype) = cx.get(v, "prototype")
            {
                stack.push(prototype);
            }
        }
        cx.freeze(v);
    }
}

pub(crate) fn freeze_host() -> HostFunction {
    HostFunction::direct(|cx, args| {
        let val = args.get(0);
        deep_freeze(cx, val);
        Ok(val)
    })
}

#[cfg(any(feature = "compiler", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LibraryKind {
    /// `return <valid RFC 8259 JSON>` — parsed once natively via `JSON.parse`
    /// and deep-frozen.
    JsonData(String),
    /// Verified stateless module with immutable top-level `const` bindings and
    /// pure functions. `return_offset` is the byte index of the single
    /// top-level `return` statement so `__engineFreeze(...)` statements can be
    /// injected immediately before it.
    Stateless {
        const_bindings: Vec<String>,
        return_offset: usize,
    },
    /// Potentially stateful or side-effectful — keep fresh factory per call.
    Stateful,
}

#[cfg(any(feature = "compiler", test))]
pub(crate) fn reject_internal_names(script: &str, label: &str) -> Result<()> {
    for word in script.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if matches!(word, "__engineLibrary" | "__engineFreeze") {
            return Err(format!("{label}: unsupported gameplay identifier {word}"));
        }
    }
    Ok(())
}

/// Emit one `if(name==="..."){...}` dispatch arm inside `useLibrary(name)`.
#[cfg(any(feature = "compiler", test))]
pub(crate) fn emit_arm(id: &str, script: &str) -> String {
    match classify(script) {
        LibraryKind::JsonData(json_text) => {
            let escaped = single_quoted_js(&json_text);
            format!(
                "if(name==={id:?}){{return __engineLibrary({id:?},()=>JSON.parse({escaped}))}}\n"
            )
        }
        LibraryKind::Stateless {
            const_bindings,
            return_offset,
        } => {
            let (head, tail) = script.split_at(return_offset);
            let mut freezes = String::new();
            for name in &const_bindings {
                freezes.push_str("__engineFreeze(");
                freezes.push_str(name);
                freezes.push_str(");");
            }
            format!(
                "if(name==={id:?}){{return __engineLibrary({id:?},function(){{\n{head}\n{freezes}\n{tail}\n}})}}\n"
            )
        }
        LibraryKind::Stateful => {
            format!("if(name==={id:?}){{return (function(){{\n{script}\n}})()}}\n")
        }
    }
}

/// Encode a string (typically valid JSON with double quotes) as a single-quoted
/// JS string literal with minimal byte overhead.
#[cfg(any(feature = "compiler", test))]
fn single_quoted_js(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out.push('\'');
    out
}

/// Validate any `__engineLibrary(...)` calls present in code passed to
/// `cook_rules`, guaranteeing that untrusted non-SDK scripts can never use
/// `__engineLibrary` to cache a stateful closure across ticks.
#[cfg(any(feature = "compiler", test))]
pub(crate) fn verify_cooked_cache_calls(text: &str) -> Result<bool> {
    let Some(tokens) = tokenize(text) else {
        // Fallback: if tokenizer rejects exotic syntax, forbid __engineLibrary outright.
        if text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|w| w == "__engineLibrary")
        {
            return Err("unsupported gameplay identifier __engineLibrary".into());
        }
        return Ok(false);
    };
    let mut found = false;
    let mut i = 0;
    while i < tokens.len() {
        if let TokKind::Ident(s) = &tokens[i].kind
            && *s == "__engineLibrary"
        {
            found = true;
            // Must be called as `__engineLibrary("id", <verified factory>)`.
            if tokens.get(i + 1).map(|t| &t.kind) != Some(&TokKind::LParen)
                || !matches!(tokens.get(i + 2).map(|t| &t.kind), Some(TokKind::String))
                || tokens.get(i + 3).map(|t| &t.kind) != Some(&TokKind::Comma)
            {
                return Err("unsupported gameplay identifier __engineLibrary".into());
            }
            let close = find_matching_close(&tokens, i + 1, TokKind::LParen, TokKind::RParen)
                .ok_or("unsupported gameplay identifier __engineLibrary")?;
            let factory = &tokens[i + 4..close];
            if !verify_factory_tokens(factory, text) {
                return Err("unsupported gameplay identifier __engineLibrary".into());
            }
            i = close + 1;
            continue;
        }
        i += 1;
    }
    Ok(found)
}

#[cfg(any(feature = "compiler", test))]
fn verify_factory_tokens(factory: &[Token<'_>], source: &str) -> bool {
    // Pattern A: `() => JSON.parse('...')`
    if factory.len() == 9
        && factory[0].kind == TokKind::LParen
        && factory[1].kind == TokKind::RParen
        && factory[2].kind == TokKind::Arrow
        && factory[3].kind == TokKind::Ident("JSON")
        && factory[4].kind == TokKind::Dot
        && factory[5].kind == TokKind::Ident("parse")
        && factory[6].kind == TokKind::LParen
        && factory[7].kind == TokKind::String
        && factory[8].kind == TokKind::RParen
    {
        return true;
    }
    // Pattern B: `function(){ <stateless body> }`
    if factory.len() >= 5
        && factory[0].kind == TokKind::Ident("function")
        && factory[1].kind == TokKind::LParen
        && factory[2].kind == TokKind::RParen
        && factory[3].kind == TokKind::LBrace
        && factory.last().map(|t| &t.kind) == Some(&TokKind::RBrace)
    {
        let body_start = factory[3].end;
        let body_end = factory.last().unwrap().start;
        let body = &source[body_start..body_end];
        return matches!(classify_stateless(body, true), LibraryKind::Stateless { .. });
    }
    false
}

#[cfg(any(feature = "compiler", test))]
pub(crate) fn classify(script: &str) -> LibraryKind {
    if let Some(json_text) = extract_pure_json_return(script) {
        return LibraryKind::JsonData(json_text);
    }
    classify_stateless(script, false)
}

/// Detect `return <valid RFC 8259 JSON literal>` with optional comments,
/// surrounding parens, and trailing semicolon.
#[cfg(any(feature = "compiler", test))]
fn extract_pure_json_return(script: &str) -> Option<String> {
    let mut s = trim_comments_and_ws(script)?;
    let rest = s.strip_prefix("return")?;
    // Ensure `return` is a standalone keyword, not `returnValue`.
    if rest
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    {
        return None;
    }
    s = trim_comments_and_ws(rest)?;
    if let Some(without_semi) = s.strip_suffix(';') {
        s = trim_comments_and_ws(without_semi)?;
    }
    if let Some(inner) = s.strip_prefix('(').and_then(|v| v.strip_suffix(')')) {
        s = trim_comments_and_ws(inner)?;
    }
    // Must be valid RFC 8259 JSON (no functions, identifiers, or expressions).
    serde_json::from_str::<serde_json::Value>(s).ok()?;
    Some(s.to_owned())
}

#[cfg(any(feature = "compiler", test))]
fn trim_comments_and_ws(mut s: &str) -> Option<&str> {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("//") {
            s = match rest.find('\n') {
                Some(nl) => &rest[nl + 1..],
                None => "",
            };
            continue;
        }
        if let Some(rest) = s.strip_prefix("/*") {
            let end = rest.find("*/")?;
            s = &rest[end + 2..];
            continue;
        }
        break;
    }
    loop {
        s = s.trim_end();
        if let Some(before) = s.strip_suffix("*/") {
            // Only strip a trailing block comment if it has a matching `/*`
            // without an intervening `*/`.
            let open = before.rfind("/*")?;
            if before[open + 2..].contains("*/") {
                break;
            }
            s = &before[..open];
            continue;
        }
        break;
    }
    Some(s)
}

#[cfg(any(feature = "compiler", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokKind<'a> {
    Ident(&'a str),
    Number,
    String,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Semi,
    Comma,
    Dot,
    Colon,
    Question,
    Arrow,
    Assign,       // =, +=, -=, *=, /=, %=, **=, &=, |=, ^=, <<=, >>=, >>>=, &&=, ||=, ??=
    IncDec,       // ++, --
    Other,
}

#[cfg(any(feature = "compiler", test))]
#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: TokKind<'a>,
    start: usize,
    end: usize,
}

#[cfg(any(feature = "compiler", test))]
fn tokenize<'a>(src: &'a str) -> Option<Vec<Token<'a>>> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut out = Vec::with_capacity(n / 4);
    // Track nested template literal `${ ... }` brace depths.
    let mut template_braces: Vec<usize> = Vec::new();
    let mut brace_depth = 0usize;

    while i < n {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            i += 2;
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < n {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            continue;
        }
        // String literal
        if b == b'\'' || b == b'"' {
            let start = i;
            let quote = b;
            i += 1;
            let mut closed = false;
            while i < n {
                let c = bytes[i];
                if c == b'\\' {
                    i += 2;
                    continue;
                }
                if c == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            out.push(Token {
                kind: TokKind::String,
                start,
                end: i,
            });
            continue;
        }
        // Template literal
        if b == b'`' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < n {
                let c = bytes[i];
                if c == b'\\' {
                    i += 2;
                    continue;
                }
                if c == b'`' {
                    i += 1;
                    closed = true;
                    out.push(Token {
                        kind: TokKind::String,
                        start,
                        end: i,
                    });
                    break;
                }
                if c == b'$' && i + 1 < n && bytes[i + 1] == b'{' {
                    out.push(Token {
                        kind: TokKind::String,
                        start,
                        end: i,
                    });
                    out.push(Token {
                        kind: TokKind::LBrace,
                        start: i + 1,
                        end: i + 2,
                    });
                    template_braces.push(brace_depth);
                    brace_depth += 1;
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            continue;
        }
        // Closing `}` of a template `${ ... }` interpolation resumes the template literal
        if b == b'}' && template_braces.last().copied() == Some(brace_depth.saturating_sub(1)) {
            template_braces.pop();
            brace_depth -= 1;
            out.push(Token {
                kind: TokKind::RBrace,
                start: i,
                end: i + 1,
            });
            i += 1;
            let seg_start = i;
            let mut closed = false;
            while i < n {
                let c = bytes[i];
                if c == b'\\' {
                    i += 2;
                    continue;
                }
                if c == b'`' {
                    i += 1;
                    closed = true;
                    out.push(Token {
                        kind: TokKind::String,
                        start: seg_start,
                        end: i,
                    });
                    break;
                }
                if c == b'$' && i + 1 < n && bytes[i + 1] == b'{' {
                    out.push(Token {
                        kind: TokKind::String,
                        start: seg_start,
                        end: i,
                    });
                    out.push(Token {
                        kind: TokKind::LBrace,
                        start: i + 1,
                        end: i + 2,
                    });
                    template_braces.push(brace_depth);
                    brace_depth += 1;
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            continue;
        }
        // Identifier
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < n
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            out.push(Token {
                kind: TokKind::Ident(&src[start..i]),
                start,
                end: i,
            });
            continue;
        }
        // Number
        if b.is_ascii_digit() || (b == b'.' && i + 1 < n && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            i += 1;
            while i < n
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'.'
                    || bytes[i] == b'_')
            {
                if (bytes[i] == b'e' || bytes[i] == b'E')
                    && i + 1 < n
                    && (bytes[i + 1] == b'+' || bytes[i + 1] == b'-')
                {
                    i += 2;
                    continue;
                }
                i += 1;
            }
            out.push(Token {
                kind: TokKind::Number,
                start,
                end: i,
            });
            continue;
        }
        // Punctuation and operators
        let start = i;
        let rem = &bytes[i..];
        let (kind, len) = if rem.starts_with(b">>>=") {
            (TokKind::Assign, 4)
        } else if rem.starts_with(b"===")
            || rem.starts_with(b"!==")
            || rem.starts_with(b">>>")
            || rem.starts_with(b"...")
        {
            (TokKind::Other, 3)
        } else if rem.starts_with(b"**=")
            || rem.starts_with(b"<<=")
            || rem.starts_with(b">>=")
            || rem.starts_with(b"&&=")
            || rem.starts_with(b"||=")
            || rem.starts_with(b"??=")
        {
            (TokKind::Assign, 3)
        } else if rem.starts_with(b"=>") {
            (TokKind::Arrow, 2)
        } else if rem.starts_with(b"++") || rem.starts_with(b"--") {
            (TokKind::IncDec, 2)
        } else if rem.starts_with(b"==")
            || rem.starts_with(b"!=")
            || rem.starts_with(b"<=")
            || rem.starts_with(b">=")
            || rem.starts_with(b"&&")
            || rem.starts_with(b"||")
            || rem.starts_with(b"??")
            || rem.starts_with(b"**")
            || rem.starts_with(b"<<")
            || rem.starts_with(b">>")
            || rem.starts_with(b"?.")
        {
            (TokKind::Other, 2)
        } else if rem.len() >= 2
            && matches!(
                rem[0],
                b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^'
            )
            && rem[1] == b'='
        {
            (TokKind::Assign, 2)
        } else {
            match b {
                b'{' => {
                    brace_depth += 1;
                    (TokKind::LBrace, 1)
                }
                b'}' => {
                    brace_depth = brace_depth.checked_sub(1)?;
                    (TokKind::RBrace, 1)
                }
                b'(' => (TokKind::LParen, 1),
                b')' => (TokKind::RParen, 1),
                b'[' => (TokKind::LBracket, 1),
                b']' => (TokKind::RBracket, 1),
                b';' => (TokKind::Semi, 1),
                b',' => (TokKind::Comma, 1),
                b'.' => (TokKind::Dot, 1),
                b':' => (TokKind::Colon, 1),
                b'?' => (TokKind::Question, 1),
                b'=' => (TokKind::Assign, 1),
                _ => (TokKind::Other, 1),
            }
        };
        i += len;
        out.push(Token {
            kind,
            start,
            end: i,
        });
    }
    if brace_depth != 0 || !template_braces.is_empty() {
        return None;
    }
    Some(out)
}

#[cfg(any(feature = "compiler", test))]
fn find_matching_close(
    tokens: &[Token<'_>],
    open_idx: usize,
    open: TokKind<'_>,
    close: TokKind<'_>,
) -> Option<usize> {
    if tokens.get(open_idx)?.kind != open {
        return None;
    }
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open_idx) {
        if tok.kind == open {
            depth += 1;
        } else if tok.kind == close {
            depth -= 1;
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

#[cfg(any(feature = "compiler", test))]
const MUTATING_METHODS: &[&str] = &[
    "push",
    "pop",
    "shift",
    "unshift",
    "splice",
    "sort",
    "reverse",
    "fill",
    "copyWithin",
    "set",
    "add",
    "delete",
    "clear",
];

#[cfg(any(feature = "compiler", test))]
const FORBIDDEN_TOP_TYPES: &[&str] = &[
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "ArrayBuffer",
    "DataView",
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
];

/// Conservatively classify a non-JSON library script as `Stateless` only when
/// we can prove it has no mutable module-level state or top-level side effects.
#[cfg(any(feature = "compiler", test))]
fn classify_stateless(script: &str, allow_freeze_calls: bool) -> LibraryKind {
    let Some(tokens) = tokenize(script) else {
        return LibraryKind::Stateful;
    };
    if tokens.is_empty() {
        return LibraryKind::Stateful;
    }

    // Pass 1: Walk top-level statements and collect:
    // - `const_bindings`: all module-level `const` variable names
    // - `fn_ranges`: token index ranges of all function bodies (function decls/exprs & arrows)
    // - `return_offset`: exact byte offset of the single top-level `return`
    let mut const_bindings: Vec<String> = Vec::new();
    let mut const_set: HashSet<&str> = HashSet::new();
    let mut fn_ranges: Vec<(usize, usize)> = Vec::new();
    let mut top_return: Option<usize> = None;

    let mut i = 0;
    let n = tokens.len();
    while i < n {
        // After a top-level `return`, only trailing semicolons are allowed.
        if top_return.is_some() {
            if tokens[i].kind == TokKind::Semi {
                i += 1;
                continue;
            }
            return LibraryKind::Stateful;
        }
        match tokens[i].kind {
            TokKind::Semi => {
                i += 1;
            }
            // Top-level `function name(...) { ... }`
            TokKind::Ident("function") => {
                let Some(TokKind::Ident(_name)) = tokens.get(i + 1).map(|t| t.kind) else {
                    return LibraryKind::Stateful;
                };
                let Some(p_close) =
                    find_matching_close(&tokens, i + 2, TokKind::LParen, TokKind::RParen)
                else {
                    return LibraryKind::Stateful;
                };
                let Some(b_close) =
                    find_matching_close(&tokens, p_close + 1, TokKind::LBrace, TokKind::RBrace)
                else {
                    return LibraryKind::Stateful;
                };
                fn_ranges.push((p_close + 1, b_close + 1));
                i = b_close + 1;
            }
            // Top-level `const a = expr, b = expr`
            TokKind::Ident("const") => {
                i += 1;
                loop {
                    let Some(TokKind::Ident(name)) = tokens.get(i).map(|t| t.kind) else {
                        // Reject destructuring or unusual forms at top level conservatively.
                        return LibraryKind::Stateful;
                    };
                    if const_set.insert(name) {
                        const_bindings.push(name.to_owned());
                    }
                    i += 1;
                    if tokens.get(i).map(|t| t.kind) != Some(TokKind::Assign) {
                        return LibraryKind::Stateful;
                    }
                    i += 1;
                    // Scan initializer expression until top-level `,` or statement end.
                    let init_start = i;
                    let Some(init_end) = scan_top_expr(&tokens, init_start, &mut fn_ranges) else {
                        return LibraryKind::Stateful;
                    };
                    if !check_top_expr_safe(
                        &tokens[init_start..init_end],
                        &fn_ranges,
                        init_start,
                        allow_freeze_calls,
                    ) {
                        return LibraryKind::Stateful;
                    }
                    i = init_end;
                    if tokens.get(i).map(|t| t.kind) == Some(TokKind::Comma) {
                        i += 1;
                        continue;
                    }
                    if tokens.get(i).map(|t| t.kind) == Some(TokKind::Semi) {
                        i += 1;
                    }
                    break;
                }
            }
            // Allow a bounded top-level `for (const x of ARR) <stmt>` initialization
            // loop (e.g. populating a read-only lookup table like `sov.director`'s `WORLDS`)
            // provided no `let`/`var`, no closures, and no external calls appear inside.
            TokKind::Ident("for") => {
                let Some(p_close) =
                    find_matching_close(&tokens, i + 1, TokKind::LParen, TokKind::RParen)
                else {
                    return LibraryKind::Stateful;
                };
                // Header must be `(const <ident> of <expr>)`
                if tokens.get(i + 2).map(|t| t.kind) != Some(TokKind::Ident("const"))
                    || !matches!(tokens.get(i + 3).map(|t| t.kind), Some(TokKind::Ident(_)))
                    || tokens.get(i + 4).map(|t| t.kind) != Some(TokKind::Ident("of"))
                {
                    return LibraryKind::Stateful;
                }
                let body_start = p_close + 1;
                let body_end = if tokens.get(body_start).map(|t| t.kind) == Some(TokKind::LBrace) {
                    let Some(b_close) = find_matching_close(
                        &tokens,
                        body_start,
                        TokKind::LBrace,
                        TokKind::RBrace,
                    ) else {
                        return LibraryKind::Stateful;
                    };
                    b_close + 1
                } else {
                    let Some(end) = scan_top_stmt_end(&tokens, body_start) else {
                        return LibraryKind::Stateful;
                    };
                    end
                };
                // Reject any let/var/closure/unsafe construct inside top-level init loop.
                for t in &tokens[i + 1..body_end] {
                    match t.kind {
                        TokKind::Arrow => return LibraryKind::Stateful,
                        TokKind::Ident(
                            "let" | "var" | "function" | "class" | "this" | "new" | "while"
                            | "do" | "try" | "throw" | "return" | "useLibrary" | "__engineWorld"
                            | "__engineScene" | "__engineTelemetry" | "__engineLibrary"
                            | "__engineFreeze",
                        ) => return LibraryKind::Stateful,
                        TokKind::Ident(id) if FORBIDDEN_TOP_TYPES.contains(&id) => {
                            return LibraryKind::Stateful;
                        }
                        _ => {}
                    }
                }
                i = body_end;
                if tokens.get(i).map(|t| t.kind) == Some(TokKind::Semi) {
                    i += 1;
                }
            }
            // Allow `__engineFreeze(ident);` statements only when verifying
            // already-emitted code inside `cook_rules`.
            TokKind::Ident("__engineFreeze") if allow_freeze_calls => {
                if tokens.get(i + 1).map(|t| t.kind) != Some(TokKind::LParen)
                    || !matches!(tokens.get(i + 2).map(|t| t.kind), Some(TokKind::Ident(_)))
                    || tokens.get(i + 3).map(|t| t.kind) != Some(TokKind::RParen)
                {
                    return LibraryKind::Stateful;
                }
                i += 4;
                if tokens.get(i).map(|t| t.kind) == Some(TokKind::Semi) {
                    i += 1;
                }
            }
            // Single final top-level `return <expr>`
            TokKind::Ident("return") => {
                top_return = Some(tokens[i].start);
                i += 1;
                let expr_start = i;
                let Some(expr_end) = scan_top_expr(&tokens, expr_start, &mut fn_ranges) else {
                    return LibraryKind::Stateful;
                };
                if !check_top_expr_safe(
                    &tokens[expr_start..expr_end],
                    &fn_ranges,
                    expr_start,
                    allow_freeze_calls,
                ) {
                    return LibraryKind::Stateful;
                }
                i = expr_end;
            }
            // Anything else at top level (`let`, `var`, `if`, `while`, side-effectful statements, etc.)
            _ => return LibraryKind::Stateful,
        }
    }

    let Some(return_offset) = top_return else {
        return LibraryKind::Stateful;
    };

    // Pass 2: Verify NO function body mutates any top-level `const` binding
    // (or calls `__engineLibrary` / uses forbidden top-level mutable state).
    for &(f_start, f_end) in &fn_ranges {
        if function_mutates_consts(&tokens[f_start..f_end], &const_set) {
            return LibraryKind::Stateful;
        }
    }

    LibraryKind::Stateless {
        const_bindings,
        return_offset,
    }
}

/// Scan a top-level expression (initializer of `const` or `return`), recording
/// nested function/arrow body ranges so we don't confuse their internals with
/// top-level tokens.
#[cfg(any(feature = "compiler", test))]
fn scan_top_expr(
    tokens: &[Token<'_>],
    start: usize,
    fn_ranges: &mut Vec<(usize, usize)>,
) -> Option<usize> {
    let mut i = start;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let n = tokens.len();

    while i < n {
        let tok = tokens[i];
        // At expression top level, stop before `;`, `,`, or a new top-level statement keyword.
        if paren == 0 && bracket == 0 && brace == 0 {
            if matches!(tok.kind, TokKind::Semi | TokKind::Comma) {
                return Some(i);
            }
            if i > start
                && matches!(
                    tok.kind,
                    TokKind::Ident(
                        "const" | "let" | "var" | "function" | "return" | "for" | "if" | "while"
                            | "do" | "switch" | "try" | "throw" | "class" | "__engineFreeze"
                    )
                )
            {
                // Make sure this isn't after an operator or `.` or `:` or `?` or `=>`
                // (e.g. `return function(){}` or `const f = function(){}`).
                let prev = tokens[i - 1].kind;
                let continues = matches!(
                    prev,
                    TokKind::Assign
                        | TokKind::Colon
                        | TokKind::Question
                        | TokKind::Arrow
                        | TokKind::Dot
                        | TokKind::Other
                        | TokKind::Ident("return" | "typeof" | "void" | "new" | "in" | "of")
                );
                if !continues {
                    return Some(i);
                }
            }
        }

        // Capture `function(...) { ... }` expressions (anonymous or named)
        if tok.kind == TokKind::Ident("function") {
            let p_open = if matches!(tokens.get(i + 1).map(|t| t.kind), Some(TokKind::Ident(_))) {
                i + 2
            } else {
                i + 1
            };
            let p_close = find_matching_close(tokens, p_open, TokKind::LParen, TokKind::RParen)?;
            let b_close =
                find_matching_close(tokens, p_close + 1, TokKind::LBrace, TokKind::RBrace)?;
            fn_ranges.push((p_close + 1, b_close + 1));
            i = b_close + 1;
            continue;
        }
        // Capture arrow functions `=> { ... }` or `=> expr`
        if tok.kind == TokKind::Arrow {
            if tokens.get(i + 1).map(|t| t.kind) == Some(TokKind::LBrace) {
                let b_close =
                    find_matching_close(tokens, i + 1, TokKind::LBrace, TokKind::RBrace)?;
                fn_ranges.push((i + 1, b_close + 1));
                i = b_close + 1;
                continue;
            } else {
                // Concise arrow expression `x => expr`: scan until delimiter at this nesting level.
                let body_start = i + 1;
                let mut j = body_start;
                let (mut ap, mut ab, mut ac) = (0usize, 0usize, 0usize);
                while j < n {
                    let k = tokens[j].kind;
                    if ap == 0 && ab == 0 && ac == 0 {
                        if matches!(
                            k,
                            TokKind::Comma
                                | TokKind::Semi
                                | TokKind::RParen
                                | TokKind::RBracket
                                | TokKind::RBrace
                        ) {
                            break;
                        }
                        if j > body_start
                            && matches!(
                                k,
                                TokKind::Ident(
                                    "const"
                                        | "let"
                                        | "var"
                                        | "function"
                                        | "return"
                                        | "for"
                                        | "if"
                                        | "while"
                                        | "__engineFreeze"
                                )
                            )
                        {
                            let prev = tokens[j - 1].kind;
                            let continues = matches!(
                                prev,
                                TokKind::Assign
                                    | TokKind::Colon
                                    | TokKind::Question
                                    | TokKind::Arrow
                                    | TokKind::Dot
                                    | TokKind::Other
                            );
                            if !continues {
                                break;
                            }
                        }
                    }
                    match k {
                        TokKind::LParen => ap += 1,
                        TokKind::RParen => {
                            if ap == 0 {
                                break;
                            }
                            ap -= 1;
                        }
                        TokKind::LBracket => ab += 1,
                        TokKind::RBracket => {
                            if ab == 0 {
                                break;
                            }
                            ab -= 1;
                        }
                        TokKind::LBrace => ac += 1,
                        TokKind::RBrace => {
                            if ac == 0 {
                                break;
                            }
                            ac -= 1;
                        }
                        _ => {}
                    }
                    j += 1;
                }
                fn_ranges.push((body_start, j));
                i = j;
                continue;
            }
        }
        // Capture object method shorthand inside object literals: `{ foo(x) { ... } }`
        if brace > 0
            && matches!(tok.kind, TokKind::Ident(_))
            && tokens.get(i + 1).map(|t| t.kind) == Some(TokKind::LParen)
            && matches!(
                tokens.get(i.saturating_sub(1)).map(|t| t.kind),
                Some(TokKind::LBrace | TokKind::Comma)
            )
            && let Some(p_close) =
                find_matching_close(tokens, i + 1, TokKind::LParen, TokKind::RParen)
            && tokens.get(p_close + 1).map(|t| t.kind) == Some(TokKind::LBrace)
        {
            let b_close =
                find_matching_close(tokens, p_close + 1, TokKind::LBrace, TokKind::RBrace)?;
            fn_ranges.push((p_close + 1, b_close + 1));
            i = b_close + 1;
            continue;
        }

        match tok.kind {
            TokKind::LParen => paren += 1,
            TokKind::RParen => paren = paren.checked_sub(1)?,
            TokKind::LBracket => bracket += 1,
            TokKind::RBracket => bracket = bracket.checked_sub(1)?,
            TokKind::LBrace => brace += 1,
            TokKind::RBrace => brace = brace.checked_sub(1)?,
            _ => {}
        }
        i += 1;
    }
    if paren != 0 || bracket != 0 || brace != 0 {
        return None;
    }
    Some(i)
}

#[cfg(any(feature = "compiler", test))]
fn scan_top_stmt_end(tokens: &[Token<'_>], start: usize) -> Option<usize> {
    let mut dummy = Vec::new();
    let end = scan_top_expr(tokens, start, &mut dummy)?;
    Some(end)
}

/// Ensure tokens in a top-level expression (outside any captured function body)
/// do not invoke `useLibrary`, construct mutable built-in containers (`Map`,
/// `Set`, typed arrays), use `new`/`this`/`class`, or perform host calls.
#[cfg(any(feature = "compiler", test))]
fn check_top_expr_safe(
    expr_tokens: &[Token<'_>],
    fn_ranges: &[(usize, usize)],
    base_offset: usize,
    allow_freeze_calls: bool,
) -> bool {
    for (rel, tok) in expr_tokens.iter().enumerate() {
        let abs = base_offset + rel;
        if fn_ranges.iter().any(|&(s, e)| abs >= s && abs < e) {
            continue;
        }
        if let TokKind::Ident(id) = tok.kind {
            if matches!(
                id,
                "let"
                    | "var"
                    | "class"
                    | "this"
                    | "new"
                    | "useLibrary"
                    | "__engineWorld"
                    | "__engineScene"
                    | "__engineTelemetry"
                    | "__engineLibrary"
            ) || (!allow_freeze_calls && id == "__engineFreeze")
                || FORBIDDEN_TOP_TYPES.contains(&id)
            {
                return false;
            }
        }
    }
    true
}

/// Conservatively check whether a function body could mutate any module-level
/// `const` binding directly, via property/element writes, `delete`, mutating
/// methods (`.push`, `.splice`, `.sort`, etc.), or `Object.assign`/`defineProperty`.
#[cfg(any(feature = "compiler", test))]
fn function_mutates_consts(body: &[Token<'_>], consts: &HashSet<&str>) -> bool {
    if consts.is_empty() {
        return false;
    }
    let n = body.len();
    for i in 0..n {
        let TokKind::Ident(id) = body[i].kind else {
            continue;
        };
        if !consts.contains(id) {
            continue;
        }
        // Ignore property names (`obj.C`) or object literal keys (`{ C: ... }` when not shorthand).
        if i > 0 && body[i - 1].kind == TokKind::Dot {
            continue;
        }
        // Preceded by `++`, `--`, or `delete`
        if i > 0 && matches!(body[i - 1].kind, TokKind::IncDec | TokKind::Ident("delete")) {
            return true;
        }
        // Passed as first argument to `Object.assign(id, ...)` / `defineProperty` / `setPrototypeOf`
        if i >= 4
            && body[i - 1].kind == TokKind::LParen
            && body[i - 3].kind == TokKind::Dot
            && body[i - 4].kind == TokKind::Ident("Object")
            && matches!(
                body[i - 2].kind,
                TokKind::Ident(
                    "assign" | "defineProperty" | "defineProperties" | "setPrototypeOf"
                )
            )
        {
            return true;
        }
        // Walk any member access chain `id.a.b[k]...`
        let mut j = i + 1;
        let mut last_prop: Option<&str> = None;
        while j < n {
            match body[j].kind {
                TokKind::Dot => {
                    if let Some(TokKind::Ident(prop)) = body.get(j + 1).map(|t| t.kind) {
                        last_prop = Some(prop);
                        j += 2;
                    } else {
                        break;
                    }
                }
                TokKind::LBracket => {
                    let Some(close) =
                        find_matching_close(body, j, TokKind::LBracket, TokKind::RBracket)
                    else {
                        return true;
                    };
                    last_prop = None;
                    j = close + 1;
                }
                _ => break,
            }
        }
        // Followed by assignment or `++`/`--`
        if j < n && matches!(body[j].kind, TokKind::Assign | TokKind::IncDec) {
            return true;
        }
        // Followed by a mutating method call `id...push(...)`
        if let Some(prop) = last_prop
            && MUTATING_METHODS.contains(&prop)
            && j < n
            && body[j].kind == TokKind::LParen
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Project, Run, Terrain, cook_rules, fixtures, sdk};
    use serde_json::json;

    fn project_with_lib(root: &str, lib_name: &str, lib_src: &str) -> Project {
        let mut p = fixtures::example();
        p.game.armies.clear();
        p.game.terrain = Some(Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        let mut config = json!({
            "version": 1,
            "libraries": {}
        });
        config["libraries"][lib_name] = json!("lib_main");
        p.game.play = Some(serde_json::from_value(json!({"sdk": config})).unwrap());
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0, 4, 7]}, "Camera": {"target": [0, 0, 0], "fov": 45}}}
            ]
        }))
        .unwrap();
        p.scripts.insert(p.game.rules.clone(), root.into());
        p.scripts.insert("lib_main".into(), lib_src.into());
        p
    }

    #[test]
    fn classifies_json_stateless_and_stateful_libraries() {
        // Pure JSON data literal (e.g. sov.streets)
        assert!(matches!(
            classify(r#"/* comment */ return {"x0":-72,"rows":["abc","def"],"nodes":[[1,2,[0]]]} ;"#),
            LibraryKind::JsonData(_)
        ));
        // Stateless helper module with const tables + init loop (e.g. sov.director)
        let director = r#"
            const _W = [["a", 1, [2, 3]], ["b", 2, [4, 5]]]
            const p3 = p => [p[0], 0, p[1]]
            const WORLDS = {}
            for (const w of _W) WORLDS[w[0]] = { id: w[0], pos: p3(w[2]) }
            function pick(k) { return WORLDS[k] }
            return { WORLDS, pick }
        "#;
        assert!(matches!(
            classify(director),
            LibraryKind::Stateless { .. }
        ));
        // Stateless helper module with object method shorthand
        assert!(matches!(
            classify("const K = {a: 1}; return { get(x){ return K.a + x } }"),
            LibraryKind::Stateless { .. }
        ));
        // Stateful top-level `let`
        assert_eq!(
            classify("let n = 40; return { next() { return ++n } }"),
            LibraryKind::Stateful
        );
        // Stateful top-level `var`
        assert_eq!(
            classify("var n = 0; return { next() { return ++n } }"),
            LibraryKind::Stateful
        );
        // Stateful top-level `const` cache mutated inside function
        assert_eq!(
            classify("const cache = {}; function memo(k, v) { cache[k] = v; return cache[k] } return { memo }"),
            LibraryKind::Stateful
        );
        // Stateful top-level `const` array mutated via .push() inside function
        assert_eq!(
            classify("const log = []; function add(x) { log.push(x); return log.length } return { add }"),
            LibraryKind::Stateful
        );
        // Top-level `const` mutated via Object.assign inside function
        assert_eq!(
            classify("const cfg = {a:1}; function patch(o) { Object.assign(cfg, o) } return { patch }"),
            LibraryKind::Stateful
        );
        // Top-level `useLibrary` call (might wrap a stateful library)
        assert_eq!(
            classify("const inner = useLibrary('cart'); return { next() { return inner.next() } }"),
            LibraryKind::Stateful
        );
        // Top-level Map / Set (not frozen by Object.freeze)
        assert_eq!(
            classify("const m = new Map(); return { set(k,v){ m.set(k,v) } }"),
            LibraryKind::Stateful
        );
        // Top-level infinite loop must stay lazy/stateful
        assert_eq!(
            classify("while (true) {} return {}"),
            LibraryKind::Stateful
        );
    }

    #[test]
    fn json_data_library_is_memoized_deep_frozen_and_deterministic() {
        let p = project_with_lib(
            r#"return {step(f){
                const a = useLibrary("streets")
                const b = useLibrary("streets")
                if (a === b) throw new Error("expected fresh top-level wrapper per call")
                if (a.nodes !== b.nodes || a.rows !== b.rows)
                    throw new Error("expected shared memoized pure data payloads")
                a.scratch = 42
                if (b.scratch !== undefined)
                    throw new Error("top-level scratch attachment must not leak across calls")
                if (!Object.isFrozen(a.nodes) || !Object.isFrozen(a.nodes[0]))
                    throw new Error("expected deep-frozen pure data library")
                let threw = false
                try { a.nodes[0][0] = 999 } catch (e) { threw = true }
                if (!threw || a.nodes[0][0] !== 1) throw new Error("expected strict freeze violation")
                f.state.v = (f.state.v || 0) + a.nodes[0][1] + a.x0
                return {}
            }}"#,
            "streets",
            r#"return {"x0":10,"rows":["ab"],"nodes":[[1,2,[0]]]}"#,
        );
        let linked = sdk::link(&p, &p.scripts[&p.game.rules]).unwrap();
        assert!(linked.contains("JSON.parse("), "{linked}");
        let code = cook_rules(&linked).unwrap();
        let mut r = Run::new(&p, &code, 7, 0).unwrap();
        r.advance(5).unwrap();
        assert_eq!(r.state.play.as_ref().unwrap().state["v"], 60);
        let end = r.state.digest();
        r.seek(2).unwrap();
        r.advance(3).unwrap();
        assert_eq!(r.state.digest(), end);
    }

    #[test]
    fn stateless_module_is_memoized_and_const_tables_are_frozen() {
        let p = project_with_lib(
            r#"return {step(f){
                const a = useLibrary("rules")
                const b = useLibrary("rules")
                if (a === b) throw new Error("expected fresh top-level wrapper per call")
                if (a.TABLE !== b.TABLE || a.hpOf !== b.hpOf)
                    throw new Error("expected shared memoized stateless exports")
                a.extra = "local"
                if (b.extra !== undefined) throw new Error("top-level property leaked")
                if (!Object.isFrozen(a.TABLE) || !Object.isFrozen(a.TABLE.hero))
                    throw new Error("expected frozen nested tables")
                if (!Object.isFrozen(a.hpOf[["proto", "type"].join("")]))
                    throw new Error("expected a frozen function prototype")
                let threw = false
                try { a.TABLE.hero.hp = 999 } catch (e) { threw = true }
                if (!threw || a.TABLE.hero.hp !== 34) throw new Error("expected freeze on const table")
                f.state.hp = a.hpOf("hero") + f.tick
                return {}
            }}"#,
            "rules",
            r#"
                const _R = [["hero", 34]]
                const TABLE = {}
                for (const row of _R) TABLE[row[0]] = { hp: row[1] }
                function hpOf(k) { return TABLE[k].hp }
                return { TABLE, hpOf }
            "#,
        );
        let linked = sdk::link(&p, &p.scripts[&p.game.rules]).unwrap();
        assert!(linked.contains("__engineLibrary(\"rules\""), "{linked}");
        let code = cook_rules(&linked).unwrap();
        let mut r = Run::new(&p, &code, 11, 0).unwrap();
        r.advance(4).unwrap();
        assert_eq!(r.state.play.as_ref().unwrap().state["hp"], 38);
    }

    #[test]
    fn const_cache_library_remains_fresh_per_call() {
        let p = project_with_lib(
            r#"return {step(f){
                const a = useLibrary("memo")
                const x1 = a.hit("k")
                const x2 = a.hit("k")
                const x3 = useLibrary("memo").hit("k")
                f.state.out = [x1, x2, x3]
                return {}
            }}"#,
            "memo",
            r#"
                const counts = {}
                function hit(k) { counts[k] = (counts[k] || 0) + 1; return counts[k] }
                return { hit }
            "#,
        );
        let code = cook_rules(&sdk::link(&p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
        let mut r = Run::new(&p, &code, 5, 0).unwrap();
        r.advance(2).unwrap();
        assert_eq!(
            r.state.play.as_ref().unwrap().state["out"],
            json!([1, 2, 1])
        );
    }

    #[test]
    fn raw_scripts_cannot_abuse_engine_library_cache() {
        let bad = r#"return {step(){return __engineLibrary("x", function(){let n=0;return {next(){return ++n}}})}}"#;
        let err = cook_rules(bad).unwrap_err();
        assert!(err.contains("__engineLibrary"), "{err}");
    }
}
