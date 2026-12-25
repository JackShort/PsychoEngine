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

#[test]
fn no_shader_stores_to_a_component_that_a_driver_loses() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut list = vec![];
    files(&root.join("crates"), &mut list);
    files(&root.join("plugins"), &mut list);
    let shaders = list.iter().filter(|p| p.extension().is_some_and(|e| e == "wgsl")).count();
    assert!(shaders > 50 && list.len() > 2 * shaders, "only {shaders} shaders among {} files found", list.len());
    let mut found = vec![];
    for path in list {
        let text = std::fs::read_to_string(&path).unwrap();
        for line in stores(&text) {
            found.push(format!("{}:{line}: {}", path.strip_prefix(&root).unwrap().display(), text.lines().nth(line - 1).unwrap().trim()));
        }
    }
    assert!(found.is_empty(), "{} stores to a component through an index that no loop of a fixed length counts; the head of this file says what to write instead:\n{}", found.len(), found.join("\n"));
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
