//! A build-only transform. Lower JSX elements to Psychoscript calls. It never
//! evaluates the file and the shipped program contains no source parser.
use crate::Result;
use world::Program;
pub const TYPES: &str=include_str!("ui.d.ts");
pub(crate) const FILE: &str = "ui/game.jsx";
/// Longest accepted source, in bytes of UTF-8.
const LIMIT: usize = 48 * 1024;
pub fn transform(src: &str) -> Result<Program> {
    if src.len() > LIMIT {
        return Err(format!(
            "{FILE} has {} bytes of UTF-8, {} more than the limit of {LIMIT} (48 KiB). Move fixed data such as item lists and texts to `initial` in ui/config.json and read it from the UI state",
            src.len(),
            src.len() - LIMIT
        ));
    }
    let mut p = Parser {
        s: src.as_bytes(),
        i: 0,
        count: 0,
        out: Program::default(),
    };
    p.out.open(FILE, src);
    p.code(false, 0)?;
    Ok(p.out)
}
struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    count: usize,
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
        let before = &self.s[..self.i];
        format!(
            "{FILE}:{}:{}",
            before.iter().filter(|&&c| c == b'\n').count() + 1,
            before.iter().rev().take_while(|&&c| c != b'\n').count() + 1
        )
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
        if depth > 56 {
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
        if depth > 32 || self.count >= 1024 {
            return self.err("too many JSX elements or levels");
        }
        self.count += 1;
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
fn source_limit_counts_utf8_bytes() {
    // Two bytes each, so the text has far fewer characters than the limit.
    let source = |bytes: usize| {
        let (head, tail) = ("// ", "\nreturn <screen>\n<a></screen>");
        let fill = bytes - head.len() - tail.len();
        format!("{head}{}{}{tail}", "é".repeat(fill / 2), "x".repeat(fill % 2))
    };
    // At the limit the file is read, and its errors name the right line.
    let full = source(LIMIT);
    assert_eq!(full.len(), LIMIT);
    let error = transform(&full).unwrap_err();
    assert!(error.starts_with("ui/game.jsx:3:"), "{error}");
    let error = transform(&source(LIMIT + 1)).unwrap_err();
    assert!(error.starts_with("ui/game.jsx has 49153 bytes of UTF-8, 1 more than the limit of 49152"), "{error}");
    assert!(error.contains("`initial` in ui/config.json"), "{error}");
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
