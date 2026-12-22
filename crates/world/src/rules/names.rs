//! Refuses the names a gameplay script may not use.
//!
//! The check reads the source that is compiled, with the parser the script
//! compiler uses. Every token is checked except string and template text, so
//! `${}` and lowered JSX expressions are covered and quoted text and comments
//! are free. Text only matters where it can act as a name: as a property key,
//! or as one of the names that lead from any value to objects the VM shares.
//! A key assembled at run time cannot be seen here, so those shared objects
//! are also made read-only before the script runs.

use super::Source;
use crate::Result;
use oxc_allocator::Allocator;
use oxc_ast::ast::{BinaryOperator, ComputedMemberExpression, Expression, PropertyKey};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{Kind, ParseOptions, Parser, config::TokensParserConfig};
use oxc_span::{GetSpan, SourceType};

const FORBIDDEN: &[&str] = &[
    "Date", "crypto", "random", "globalThis", "eval", "Function", "constructor", "prototype",
    "__proto__", "import", "export", "console", "Promise", "async", "await", "RegExp", "Atomics",
    "WebAssembly", "SharedArrayBuffer", "setTimeout",
];
/// The other names are globals or keywords, which no string can reach, or
/// `random`, which the VM refuses to run.
const SHARED: &[&str] = &["constructor", "prototype", "__proto__"];
const LONGEST: usize = 17;
/// Only the linker may write these. No string can reach them.
const INTERNAL: &[&str] = &["__engineLibrary", "__engineFreeze"];

/// The message for a refused name, at a byte of the script.
pub(crate) fn refused(script: &(impl Source + ?Sized), at: usize, what: &str) -> String {
    let place = script.locate(at).map_or_else(String::new, |v| v + " ");
    format!("{place}unsupported gameplay identifier {what}")
}
/// Why the compiler refused a script, with the place in the author's file.
/// `import`, `export` and `await` are often syntax errors before any check.
pub(super) fn compile_error(script: &(impl Source + ?Sized), wrapped: &str, head: usize, d: psychoscript::Diagnostic) -> String {
    let at = d.location.and_then(|(line, column)| {
        let start = wrapped.split_inclusive('\n').take(line as usize - 1).map(str::len).sum::<usize>();
        let line = wrapped.get(start..)?;
        let at = start + line.char_indices().nth(column as usize - 1).map_or(line.len(), |(i, _)| i);
        at.checked_sub(head).filter(|at| *at <= script.text().len())
    });
    let Some((at, place)) = at.and_then(|at| Some((at, script.locate(at)?))) else {
        return super::error(d);
    };
    let (before, after) = script.text().split_at(at);
    let word = words(after).next().unwrap_or_default();
    if FORBIDDEN.contains(&word) {
        return refused(script, at, word);
    }
    // In `await call()` the compiler stops at `call`. A comment cannot end in
    // the word here, since the code goes on in the same line.
    let before = before.trim_end_matches([' ', '\t']);
    if before.len() < at && words(before).next_back() == Some("await") {
        return refused(script, before.len() - "await".len(), "await");
    }
    format!("{place} {}: {}", d.kind, d.message_lossy())
}
fn words(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
}

/// Freeze every built-in prototype and its constructor. Runs once when the
/// module loads, on one line so that script line numbers stay the same. An
/// object can still override what it inherits from a frozen prototype.
pub(super) const READ_ONLY_BUILTINS: &str = "for(let value of [{},[],'',0,false,0n,/./,()=>{},\
function*(){},(function*(){})(),[].values().map(x=>x),Iterator.from({next(){}}),Promise.resolve(),\
AggregateError([]),TypeError(),RangeError(),SyntaxError(),ReferenceError(),EvalError(),URIError(),\
new Map,new Set,new WeakMap,new WeakSet,new URL('a:b'),new URLSearchParams,new Headers,\
new TextEncoder,new TextDecoder,Buffer.from(''),new ArrayBuffer(1),new DataView(new ArrayBuffer(1)),\
new Int8Array,new Uint8ClampedArray,new Int16Array,new Uint16Array,new Int32Array,new Uint32Array,\
new Float16Array,new Float32Array,new Float64Array,new BigInt64Array,new BigUint64Array])\
while((value=Object.getPrototypeOf(value))!==null)Object.freeze(Object.freeze(value).constructor);";

/// Check `script`, which starts at `head` in `source`. That has already compiled.
pub(super) fn check(script: &(impl Source + ?Sized), source: &str, head: usize) -> Result<()> {
    // The compiler's own allowance: at most 65536 levels, by build profile.
    let level = if cfg!(debug_assertions) { 16 << 10 } else { 1 << 10 };
    let stack = source.len().min(1 << 16) * level + (1 << 20);
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(stack)
            .spawn_scoped(s, || parse_and_check(script, source, head))
            .map_err(|e| format!("gameplay name check: {e}"))?
            .join()
            .map_err(|_| "gameplay name check failed".to_string())?
    })
}

fn parse_and_check(script: &(impl Source + ?Sized), source: &str, head: usize) -> Result<()> {
    let own = head..head + script.text().len();
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::mjs())
        .with_options(ParseOptions {
            allow_return_outside_function: true,
            preserve_parens: false,
            ..ParseOptions::default()
        })
        .with_config(TokensParserConfig)
        .parse();
    for token in &parsed.tokens {
        let range = token.start() as usize..token.end() as usize;
        if !own.contains(&range.start)
            || matches!(
                token.kind(),
                Kind::Str
                    | Kind::NoSubstitutionTemplate
                    | Kind::TemplateHead
                    | Kind::TemplateMiddle
                    | Kind::TemplateTail
            )
        {
            continue;
        }
        let start = range.start - head;
        let text = &source[range];
        for word in words(text) {
            let at = start + (word.as_ptr() as usize - text.as_ptr() as usize);
            if FORBIDDEN.contains(&word)
                || INTERNAL.contains(&word) && script.linked() && script.locate(at).is_some()
            {
                return Err(refused(script, at, word));
            }
        }
        // An escape can spell any name, including the internal ones.
        if token.kind() != Kind::RegExp && text.contains('\\') {
            return Err(refused(script, start, &format!("{text}: write it without escapes")));
        }
    }
    // The compiler reads some sources in a second way that this one does not.
    if parsed.fatal_error || parsed.diagnostics.errors().next().is_some() {
        return Err("unsupported gameplay syntax".into());
    }
    let mut quoted = Quoted { shown: &|at| script.shown((at as usize).wrapping_sub(head)), first: None };
    quoted.visit_program(&parsed.program);
    quoted.first.map_or(Ok(()), |(at, what)| Err(refused(script, at as usize - head, &what)))
}

struct Quoted<'s> {
    shown: &'s dyn Fn(u32) -> bool,
    /// The first text refused as a name, and where it starts.
    first: Option<(u32, String)>,
}
impl Quoted<'_> {
    fn refuse(&mut self, e: &Expression<'_>, names: &[&str], place: &str) {
        if self.first.is_none()
            && let Some(text) = constant(e, LONGEST)
            && names.contains(&text.as_str())
        {
            self.first = Some((e.span().start, format!("{text} as {place}")));
        }
    }
}
impl<'a> Visit<'a> for Quoted<'_> {
    fn visit_expression(&mut self, e: &Expression<'a>) {
        // A script can read shown text back and use it as a key, but no more
        // than one assembled at run time, which leads nowhere.
        if !(self.shown)(e.span().start) {
            self.refuse(e, SHARED, "a whole string");
        }
        walk::walk_expression(self, e);
    }
    fn visit_computed_member_expression(&mut self, e: &ComputedMemberExpression<'a>) {
        self.refuse(&e.expression, FORBIDDEN, "a quoted key");
        walk::walk_computed_member_expression(self, e);
    }
    fn visit_property_key(&mut self, key: &PropertyKey<'a>) {
        if let Some(e) = key.as_expression() {
            self.refuse(e, FORBIDDEN, "a quoted key");
        }
        walk::walk_property_key(self, key);
    }
}

/// The text of an expression made only of literal pieces, up to `room` bytes.
fn constant(e: &Expression<'_>, room: usize) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => s.value.as_str().filter(|s| s.len() <= room).map(str::to_owned),
        Expression::TemplateLiteral(t) => {
            let mut out = String::new();
            for (i, part) in t.quasis.iter().enumerate() {
                out.push_str(part.value.cooked?.as_str()?);
                if let Some(e) = t.expressions.get(i) {
                    out.push_str(&constant(e, room.checked_sub(out.len())?)?);
                }
            }
            (out.len() <= room).then_some(out)
        }
        Expression::BinaryExpression(b) if b.operator == BinaryOperator::Addition => {
            let right = constant(&b.right, room)?;
            Some(constant(&b.left, room - right.len())? + &right)
        }
        _ => None,
    }
}
