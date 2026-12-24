//! A build-only transform. Lower JSX elements to Psychoscript calls. It never
//! evaluates the file and the shipped program contains no source parser.
use crate::Result;
use std::cell::Cell;
use world::Program;
pub const TYPES: &str=include_str!("ui.d.ts");
pub(crate) const FILE: &str = "ui/game.jsx";
/// Elements nested in one another. Each level is a nested call of the parser,
/// so this keeps a runaway file from overflowing the stack. The size of a file
/// and the number of its elements have no limit of their own. The compiled
/// code counts towards the size of the package.
pub const MAX_DEPTH: usize = 128;
const DEPTH: usize = MAX_DEPTH;
pub fn transform(src: &str) -> Result<Program> {
    let mut p = Parser {
        s: src.as_bytes(),
        i: 0,
        line: Cell::new((0, 1, 0)),
        out: Program::default(),
    };
    p.out.open(FILE, src);
    p.code(false, 0)?;
    Ok(p.out)
}
struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    /// A place already found, its line and where that line starts. The next
    /// search goes on from there, so a long file is read once.
    line: Cell<(usize, usize, usize)>,
    out: Program,
}
fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}
impl Parser<'_> {
    fn rest(&self) -> &[u8] {
        &self.s[self.i..]
    }
    fn ch(&self) -> u8 {
        self.s.get(self.i).copied().unwrap_or(0)
    }
    fn has(&self, token: &str) -> bool {
        self.rest().starts_with(token.as_bytes())
    }
    fn take(&mut self, token: &str) -> bool {
        if self.has(token) {
            self.i += token.len();
            true
        } else {
            false
        }
    }
    fn ws(&mut self) {
        while self.ch().is_ascii_whitespace() {
            self.i += 1
        }
    }
    fn text(&self, start: usize) -> String {
        String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
    }
    fn copy(&mut self, start: usize) {
        let text = self.text(start);
        self.out.copy(&text, start)
    }
    fn location(&self) -> String {
        let (mut at, mut line, mut start) = self.line.get();
        if at > self.i {
            (at, line, start) = (0, 1, 0);
        }
        for (i, _) in self.s[at..self.i].iter().enumerate().filter(|&(_, &c)| c == b'\n') {
            line += 1;
            start = at + i + 1;
        }
        self.line.set((self.i, line, start));
        format!("{FILE}:{line}:{}", self.i - start + 1)
    }
    fn err<T>(&self, msg: &str) -> Result<T> {
        Err(format!("{} {msg}", self.location()))
    }
    fn name(&mut self) -> Result<String> {
        let start = self.i;
        while self.ch().is_ascii_alphanumeric() || b"_-.:$".contains(&self.ch()) {
            self.i += 1
        }
        if self.i == start {
            return self.err("expected a JSX name");
        }
        Ok(self.text(start))
    }
    fn string(&mut self) -> Result<()> {
        let q = self.ch();
        self.i += 1;
        while self.i < self.s.len() {
            let c = self.ch();
            self.i += 1;
            if c == q {
                return Ok(());
            }
            if c == b'\\' && self.i < self.s.len() {
                self.i += 1
            }
        }
        self.err("unterminated string")
    }
    fn code(&mut self, end: bool, depth: usize) -> Result<()> {
        if depth > DEPTH * 2 {
            return self.err("JSX nesting limit");
        }
        let mut start = self.i;
        let mut operand = true;
        let mut braces = 0;
        while self.i < self.s.len() {
            let c = self.ch();
            if c.is_ascii_whitespace() {
                self.i += 1;
                continue;
            }
            if self.take("//") {
                while self.i < self.s.len() && self.ch() != b'\n' {
                    self.i += 1
                }
                continue;
            }
            if self.take("/*") {
                while self.i < self.s.len() && !self.has("*/") {
                    self.i += 1
                }
                if !self.take("*/") {
                    return self.err("unterminated comment");
                }
                continue;
            }
            if matches!(c, b'\'' | b'"' | b'`') {
                self.string()?;
                operand = false;
                continue;
            }
            if c.is_ascii_alphabetic() || b"_$".contains(&c) {
                let word = self.i;
                while self.ch().is_ascii_alphanumeric() || b"_$".contains(&self.ch()) {
                    self.i += 1
                }
                operand = matches!(
                    &self.s[word..self.i],
                    b"return" | b"yield" | b"case" | b"throw"
                );
                continue;
            }
            if c == b'<'
                && operand
                && self
                    .s
                    .get(self.i + 1)
                    .is_some_and(|x| x.is_ascii_alphabetic() || *x == b'>')
            {
                self.copy(start);
                self.element(depth + 1)?;
                start = self.i;
                operand = false;
                continue;
            }
            if c == b'{' {
                braces += 1
            }
            if c == b'}' {
                if braces == 0 && end {
                    self.copy(start);
                    self.i += 1;
                    return Ok(());
                }
                braces -= 1;
            }
            operand = b"=!(:[,{;?&|+-*/%>".contains(&c);
            self.i += 1
        }
        if end {
            return self.err("missing } in JSX expression");
        }
        self.copy(start);
        Ok(())
    }
    fn element(&mut self, depth: usize) -> Result<()> {
        if depth > DEPTH {
            return self.err(&format!("JSX elements are nested more than {DEPTH} levels deep"));
        }
        let span = self.location();
        if !self.take("<") {
            return self.err("expected <");
        }
        let start = self.i;
        let tag = if self.has(">") {
            String::new()
        } else {
            self.name()?
        };
        let kind = if tag.starts_with(|c: char| c.is_ascii_uppercase()) {
            if tag.contains(['-', ':']) {
                return self.err("invalid component name");
            }
            tag.clone()
        } else {
            quote(&tag)
        };
        self.out.push_str("__jsx(");
        self.out.copy(&kind, start);
        self.out.push_str(",{");
        let mut first = true;
        let closed = loop {
            self.ws();
            if self.take("/>") {
                break true;
            }
            if self.take(">") {
                break false;
            }
            if !std::mem::take(&mut first) {
                self.out.push_str(",")
            }
            if self.take("{...") {
                self.out.push_str("...(");
                self.code(true, depth + 1)?;
                self.out.push_str(")");
                continue;
            }
            let start = self.i;
            let mut name = self.name()?;
            if name == "className" {
                name = "class".into()
            }
            if name == "__proto__" || name == "constructor" {
                return self.err("reserved JSX property");
            }
            self.out.copy(&quote(&name), start);
            self.out.push_str(":");
            self.ws();
            if self.take("=") {
                self.ws();
                if self.take("{") {
                    self.out.push_str("(");
                    self.code(true, depth + 1)?;
                    self.out.push_str(")");
                } else if matches!(self.ch(), b'\'' | b'"') {
                    let start = self.i;
                    self.string()?;
                    self.copy(start);
                } else {
                    return self.err("expected a quoted value or {expression}");
                }
            } else {
                self.out.push_str("true");
            }
        };
        self.out.push_str("},[");
        let mut first = true;
        if !closed {
            loop {
                if self.i >= self.s.len() {
                    return self.err(&format!("unclosed <{tag}> from {span}"));
                }
                if self.take("</") {
                    let ending = if self.has(">") {
                        String::new()
                    } else {
                        self.name()?
                    };
                    self.ws();
                    if !self.take(">") || tag != ending {
                        return self.err(&format!("expected </{tag}> for {span}"));
                    }
                    break;
                }
                let before = self.out.len();
                if !first {
                    self.out.push_str(",")
                }
                if self.has("<") {
                    self.element(depth + 1)?;
                    first = false;
                    continue;
                }
                if self.take("{") {
                    self.out.push_str("(");
                    let start = self.out.len();
                    self.code(true, depth + 1)?;
                    let expr = self.out[start..].trim();
                    if expr.is_empty() || expr.starts_with("/*") && expr.ends_with("*/") {
                        self.out.truncate(before)
                    } else {
                        self.out.push_str(")");
                        first = false
                    }
                    continue;
                }
                let start = self.i;
                while self.i < self.s.len() && !matches!(self.ch(), b'{' | b'<') {
                    self.i += 1
                }
                let strval = self.text(start);
                let blank = strval.len() - strval.trim_start().len();
                let text = if strval.contains('\n') {
                    strval.split_whitespace().collect::<Vec<_>>().join(" ")
                } else {
                    strval
                };
                if text.is_empty() {
                    self.out.truncate(before)
                } else {
                    let text = quote(
                        &text
                            .replace("&lt;", "<")
                            .replace("&gt;", ">")
                            .replace("&amp;", "&")
                            .replace("&nbsp;", "\u{a0}"),
                    );
                    self.out.copy_shown(&text, start + blank);
                    first = false
                }
            }
        }
        self.out.push_str("],");
        self.out.push_str(&quote(&span));
        self.out.push_str(")");
        Ok(())
    }
}
#[test]
fn long_sources_have_no_size_limit() {
    // More text and more elements than any interface so far.
    let row = "    <text className=\"price\">{u.game.coins + \" é\"}</text>\n";
    let rows = 1024 * 1024 / row.len();
    let source = format!("function view(u) {{ return <screen>\n{}</screen> }}\n", row.repeat(rows));
    assert!(source.len() > 1000 * 1024 && rows > 10_000);
    let out = transform(&source).unwrap();
    assert_eq!(out.matches("__jsx(\"text\",").count(), rows);
    // Elements name their own line, and so does an error on the last one.
    assert!(out.contains("\"ui/game.jsx:2:5\"") && out.contains(&format!("\"ui/game.jsx:{}:5\"", rows + 1)));
    let error = transform(&format!("{source}\nreturn <screen>\n<a></screen>")).unwrap_err();
    assert!(error.starts_with(&format!("ui/game.jsx:{}:", rows + 5)), "{error}");
}
#[test]
fn deep_nesting_is_refused() {
    let nest = |n: usize| transform(&format!("return {}{}", "<a>".repeat(n), "</a>".repeat(n)));
    assert!(nest(40).is_ok());
    assert!(nest(DEPTH).is_ok());
    let error = nest(DEPTH + 1).unwrap_err();
    assert!(
        error.contains(&format!("nested more than {DEPTH} levels deep")),
        "{error}"
    );
    let huge = nest(100_000).unwrap_err();
    assert!(
        huge.contains(&format!("nested more than {DEPTH} levels deep")),
        "{huge}"
    );
}
#[test]
fn jsx_nesting() {
    let s=transform(r#"const a="</>"; // <tag>
  function item(p){ return <><row className="a" n={3}><Item {...p} enabled />{p.v < 5 ? <icon/> : null}</row></> }"#).unwrap();
    assert!(
        s.contains("__jsx(Item,") && s.contains(r#""class":"a""#) && s.contains("p.v < 5 ? __jsx(")
    );
    assert!(
        transform("return <screen>\n<a></screen>")
            .unwrap_err()
            .contains("jsx:2")
    );
    assert!(
        transform("if(tick < timer) return a<b")
            .unwrap()
            .contains("a<b")
    );
}
