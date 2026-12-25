//! Finds stores that a Vulkan driver was seen to lose.
//!
//! `shades[side]=umbra(..)`, one component of a vector chosen by an index, in
//! a loop that ran once or twice depending on the surface: the translated
//! shader was correct, and the value never arrived. Skin and hair stood in no
//! shadow. A fixed length alone does not help: `v[min(k,1u)]=x` in a loop of
//! six rounds got lost as well. Where the index was the counter itself of a
//! loop up to a number, the value always arrived, so that is let through. So
//! is an array, and a buffer.
//!
//! Instead write the component by name (`if far{v.y=x;}else{v.x=x;}`), take
//! an array, or pick the vector: `v=select(v,vec3f(x),vec3u(0u,1u,2u)==vec3u(k))`.
//!
//! It reads the shaders in files of their own and those written inside Rust.
//!
//! In the shaders with a file of their own it also finds operators that a
//! browser wants parentheses around. The desktop takes `a/3u|b`, and a browser
//! refuses the whole shader.
use std::path::{Path, PathBuf};

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The type or first value of what `name` last stood for, as written, and
/// whether it lies in a buffer.
fn declared<'a>(before: &'a str, name: &str) -> Option<(bool, &'a str)> {
    let mut found = None;
    for (at, _) in before.match_indices("var") {
        let rest = &before[at + 3..];
        if before[..at].ends_with(word) || rest.starts_with(word) {
            continue;
        }
        let (space, rest) = match rest.strip_prefix('<') {
            Some(r) => r.split_once('>').unwrap_or(("", r)),
            None => ("", rest),
        };
        let rest = rest.trim_start();
        if let Some(rest) = rest.strip_prefix(name).filter(|r| !r.starts_with(word)) {
            found = Some((space.starts_with("storage") || space.starts_with("workgroup"), rest.trim_start_matches([' ', ':', '='])));
        }
    }
    found
}

/// Whether a loop around the end of `before` counts `index` up to a number.
fn counted(before: &str, index: &str) -> bool {
    let (mut deep, mut at) = (0, before.len());
    let bytes = before.as_bytes();
    while at > 0 {
        at -= 1;
        match bytes[at] {
            b'}' => deep += 1,
            b'{' if deep > 0 => deep -= 1,
            b'{' => {
                let head = &before[before[..at].rfind(['{', '}']).map_or(0, |b| b + 1)..at];
                let Some(open) = head.rfind("for") else { continue };
                let parts: Vec<_> = head[open..].split(';').collect();
                let [first, last, _] = parts[..] else { continue };
                let first = first.trim_start_matches("for").trim_start_matches([' ', '(']).trim_start_matches("var").trim_start();
                if !first.strip_prefix(index).is_some_and(|r| !r.starts_with(word)) {
                    continue;
                }
                let end = last.trim_start().strip_prefix(index).map(|r| r.trim_start_matches([' ', '<', '=']).trim());
                return end.is_some_and(|e| e.trim_end_matches(['u', 'i']).parse::<u32>().is_ok());
            }
            _ => {}
        }
    }
    false
}

/// The lines of `text` with such a store, from 1.
fn stores(text: &str) -> Vec<usize> {
    // Comments become blanks, so that every place keeps its line.
    let code: String = text.split('\n').map(|l| l.split("//").next().unwrap()).collect::<Vec<_>>().join("\n");
    let mut lines = vec![];
    for (end, _) in code.match_indices(']') {
        let next = code[end + 1..].trim_start();
        let op = next.trim_start_matches(['+', '-', '*', '/', '%', '&', '|', '^']);
        if !op.starts_with('=') || op.starts_with("==") || op.starts_with("=>") {
            continue;
        }
        // Back over `root.field[index][index]`.
        let (mut at, mut deep, mut indices, mut close) = (end + 1, 0, vec![], end);
        while let Some(c) = code[..at].chars().next_back() {
            let from = at - c.len_utf8();
            match c {
                ']' => {
                    if deep == 0 {
                        close = from;
                    }
                    deep += 1;
                }
                '[' => {
                    deep -= 1;
                    if deep < 0 {
                        break;
                    }
                    if deep == 0 {
                        indices.push(code[from + 1..close].trim());
                    }
                }
                _ if deep > 0 || word(c) || c == '.' => {}
                _ => break,
            }
            at = from;
        }
        let place = &code[at..end];
        let Some(root) = place.split(|c| !word(c)).next().filter(|r| r.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')) else { continue };
        let index = indices[0];
        if index.trim_end_matches(['u', 'i']).parse::<u32>().is_ok() {
            continue;
        }
        let Some((buffer, kind)) = declared(&code[..at], root) else { continue };
        // A field has its type in the struct.
        let field = place[root.len()..].strip_prefix('.').map(|f| f.split(|c| !word(c)).next().unwrap());
        let kind = match field {
            Some(f) => code
                .match_indices(f)
                .filter(|&(i, _)| !code[..i].ends_with(word))
                .filter_map(|(i, _)| code[i + f.len()..].trim_start().strip_prefix(':'))
                .map(str::trim_start)
                .next()
                .unwrap_or(""),
            None => kind,
        };
        let whole = kind.starts_with("array") && indices.len() == 1;
        if !buffer && !whole && !counted(&code[..at], index) {
            lines.push(code[..at].matches('\n').count() + 1);
        }
    }
    lines
}

/// Whether these operators may stand side by side without parentheses.
fn mixes(row: &[&str]) -> bool {
    let shift = |o: &str| matches!(o, "<<" | ">>");
    let compare = |o: &str| matches!(o, "==" | "!=" | "<" | ">" | "<=" | ">=");
    let bits = |o: &str| matches!(o, "&" | "|" | "^");
    if row.iter().any(|o| bits(o)) {
        return row.iter().all(|o| *o == row[0]);
    }
    !(row.contains(&"&&") && row.contains(&"||"))
        && row.split(|o| matches!(*o, "&&" | "||")).all(|part| {
            part.iter().filter(|o| compare(o)).count() < 2
                && part.split(|o| compare(o)).all(|side| side.len() < 2 || !side.iter().any(|o| shift(o)))
        })
}

/// The lines of `text` with operators that need parentheses, from 1.
fn unclear(text: &str) -> Vec<usize> {
    const TYPES: [&str; 6] = ["array", "ptr", "atomic", "var", "bitcast", "vec"];
    let mut lines = vec![];
    // The operators since the last comma or the like, for each open bracket.
    let mut open: Vec<Vec<&str>> = vec![vec![]];
    // Whether a value stands before `at`.
    let mut value = false;
    for (n, line) in text.lines().enumerate() {
        let code = line.split("//").next().unwrap();
        let (mut name, mut at) = ("", 0);
        while let Some(c) = code[at..].chars().next() {
            let rest = &code[at..];
            if word(c) || c == '.' {
                name = &rest[..rest.find(|c| !word(c) && c != '.').unwrap_or(rest.len())];
                at += name.len();
                value = !matches!(name, "return" | "if" | "while" | "switch" | "case" | "else");
                continue;
            }
            let template = c == '<' && (TYPES.iter().any(|t| name.starts_with(t)) || name.starts_with("mat") || name.starts_with("texture_"));
            let sign = ["<<=", ">>=", "<<", ">>", "&&", "||", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "->", "++", "--"].into_iter().find(|s| rest.starts_with(s)).unwrap_or(&rest[..c.len_utf8()]);
            if c.is_whitespace() {
                at += c.len_utf8();
                continue;
            }
            if value && template {
                let mut deep = 0;
                at += rest.find(|c| { deep += i32::from(c == '<') - i32::from(c == '>'); deep == 0 }).map_or(rest.len(), |e| e + 1);
                name = "";
                continue;
            }
            name = "";
            at += sign.len();
            let ends = match sign {
                "(" | "[" => {
                    open.push(vec![]);
                    value = false;
                    continue;
                }
                ")" | "]" => {
                    value = true;
                    open.pop().unwrap_or_default()
                }
                "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>" | "&&" | "||" | "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                    if value {
                        open.last_mut().unwrap().push(sign);
                    }
                    value = false;
                    continue;
                }
                "!" | "~" | "@" => continue,
                _ => {
                    value = false;
                    std::mem::take(open.last_mut().unwrap())
                }
            };
            if open.is_empty() {
                open.push(vec![]);
            }
            if !mixes(&ends) {
                lines.push(n + 1);
            }
        }
    }
    lines
}

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if !matches!(path.file_name().and_then(|n| n.to_str()), Some("target" | "node_modules")) {
                files(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "wgsl" || e == "rs") && !path.ends_with(file!().rsplit(['/', '\\']).next().unwrap()) {
            out.push(path);
        }
    }
}

/// Where `find` finds something in the shaders of the engine and its plugins, and in Rust if
/// `inside` says so.
fn search(find: fn(&str) -> Vec<usize>, inside: bool) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut list = vec![];
    files(&root.join("crates"), &mut list);
    files(&root.join("plugins"), &mut list);
    let shaders = list.iter().filter(|p| p.extension().is_some_and(|e| e == "wgsl")).count();
    assert!(shaders > 50 && list.len() > 2 * shaders, "only {shaders} shaders among {} files found", list.len());
    let mut found = vec![];
    for path in list.into_iter().filter(|p| inside || p.extension().is_some_and(|e| e == "wgsl")) {
        let text = std::fs::read_to_string(&path).unwrap();
        for line in find(&text) {
            found.push(format!("{}:{line}: {}", path.strip_prefix(&root).unwrap().display(), text.lines().nth(line - 1).unwrap().trim()));
        }
    }
    found
}

#[test]
fn no_shader_stores_to_a_component_that_a_driver_loses() {
    let found = search(stores, true);
    assert!(found.is_empty(), "{} stores to a component through an index that no loop of a fixed length counts; the head of this file says what to write instead:\n{}", found.len(), found.join("\n"));
}

#[test]
fn operators_have_the_parentheses_that_a_browser_wants() {
    let found = search(unclear, false);
    assert!(found.is_empty(), "a browser refuses these without parentheses:\n{}", found.join("\n"));
    for refused in [
        "let a=S(b.z/3u|(c<<10u),d);",
        "let a=b&c|d;",
        "let a=b+c<<2u;",
        "let a=b<<2u<<c;",
        "if a==b&1u{}",
        "if a&&b||c{}",
        "return a<b==c;",
        "a[i]=(b>>4u\n+c);",
    ] {
        assert_eq!(unclear(refused).len(), 1, "{refused}");
    }
    for taken in [
        "let a=(b.z/3u)|(c<<10u)|~d;",
        "let p=&a[b+1u];*p=-b*-c+d;",
        "let a=b==c\n  &&(d&1u)!=0u\n  &&e>-1.;",
        "var<private> a:array<vec4<f32>,2>;let b=a[0]*2.;",
        "if a+1u<b<<2u&&!c&&d!=e{i++;}",
        "for(var i=0u;i<n;i+=1u){a|=b+c;}",
        "fn f(a:ptr<function,u32>)->vec2<u32>{return vec2<u32>(1u)&b;} // a/b|c",
    ] {
        assert!(unclear(taken).is_empty(), "{taken}");
    }
}

#[test]
fn it_knows_the_store_that_got_lost() {
    let place = |body: &str| stores(&format!("struct S{{a:array<f32,3>,n:vec3f}}\n@group(0) @binding(0) var<storage,read_write> out:array<vec4f>;\nfn f(n:u32){{\n{body}\n}}"));
    for lost in [
        "var v=vec2f(1.);for(var k=0u;k<n;k++){v[k]=1.;}",
        "var v:vec3f;let k=n;v[k]+=1.;",
        "var v=vec2f(1.);for(var k=0u;k<6u;k++){v[min(k,1u)]=1.;}",
        "var v=n*2.;v[n]=1.;",
        "var s:S;s.n[n]=1.;",
        "var a:array<vec4f,2>;for(var i=0u;i<2u;i++){a[i][n]=1.;}",
        "var v=vec3f(0.);for(var k=0u;k<3u;k++){}\nv[n]=1.;",
    ] {
        assert_eq!(place(lost).len(), 1, "{lost}");
    }
    for kept in [
        "var v=vec2f(1.);for(var k=0u;k<2u;k++){if n>1u{v[k]=1.;}}",
        "var v=vec2f(1.);v[1]=1.;v.x=2.;if v[n]==1.{}",
        "var a:array<f32,3>;a[n]=1.;var s:S;s.a[n]=1.;out[n]=vec4f(1.);out[n][n]=1.;",
        "var v=vec3f(0.);// v[n]=1.;",
    ] {
        assert!(place(kept).is_empty(), "{kept}");
    }
}
