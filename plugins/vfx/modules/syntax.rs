//! Read a small, expression-only subset of Psychoscript. There is no
//! dynamic call, pointer access or runtime name resolution.
use super::*;
#[derive(Clone, Copy)]
struct Token<'a> {
    text: &'a str,
    loc: Loc,
}
fn lex(source: &str) -> Res<Vec<Token<'_>>> {
    let bytes = source.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    let (mut line, mut start) = (1, 0);
    while i < bytes.len() {
        let pos = i;
        let loc = Loc {
            line,
            col: i - start + 1,
            byte: i,
        };
        let c = bytes[i];
        i += 1;
        if c.is_ascii_whitespace() {
            if c == b'\n' {
                line += 1;
                start = i;
            }
            continue;
        }
        if c == b'/' && bytes.get(i) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1
            }
            continue;
        }
        if c == b'/' && bytes.get(i) == Some(&b'*') {
            i += 1;
            while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                if bytes[i] == b'\n' {
                    line += 1;
                    start = i + 1
                }
                i += 1
            }
            if i + 1 >= bytes.len() {
                return Err(loc.err("unterminated block comment"));
            }
            i += 2;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1
            }
        } else if c.is_ascii_digit() || c == b'.' && bytes.get(i).is_some_and(u8::is_ascii_digit) {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1
            }
            if c != b'.' && bytes.get(i) == Some(&b'.') {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1
                }
            }

            if matches!(bytes.get(i), Some(b'e' | b'E')) {
                i += 1;
                if matches!(bytes.get(i), Some(b'+' | b'-')) {
                    i += 1
                }
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1
                }
            }
        } else if b"{}().,;:?+-*/<>=!&|".contains(&c) {
            if i < bytes.len()
                && matches!(
                    (c, bytes[i]),
                    (b'=' | b'!' | b'<' | b'>', b'=') | (b'&', b'&') | (b'|', b'|')
                )
            {
                i += 1;
                if matches!(c, b'=' | b'!') && bytes.get(i) == Some(&b'=') {
                    i += 1
                }
            }
        } else {
            return Err(loc.err("unsupported token in particle function"));
        }
        if out.len() >= 1024 {
            return Err(loc.err("function exceeds 1024 tokens"));
        }
        out.push(Token {
            text: &source[pos..i],
            loc,
        });
    }
    out.push(Token {
        text: "",
        loc: Loc {
            line,
            col: i - start + 1,
            byte: i,
        },
    });
    Ok(out)
}
struct Parser<'s, 'b> {
    tokens: Vec<Token<'s>>,
    index: usize,
    b: &'b mut Builder,
    locals: BTreeMap<String, Reg>,
    depth: u32,
}
pub(super) fn parse(source: &str, b: &mut Builder) -> Res<String> {
    Parser {
        tokens: lex(source)?,
        index: 0,
        b,
        locals: BTreeMap::new(),
        depth: 0,
    }
    .function()
}
impl<'s> Parser<'s, '_> {
    fn current(&self) -> Token<'s> {
        self.tokens[self.index]
    }
    fn take(&mut self) -> Token<'s> {
        let t = self.current();
        if !t.text.is_empty() {
            self.index += 1
        }
        t
    }
    fn eat(&mut self, text: &str) -> bool {
        if self.current().text == text {
            self.take();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, text: &str) -> Res<()> {
        let t = self.take();
        if t.text == text {
            Ok(())
        } else {
            Err(t
                .loc
                .err(format!("expected {text:?}, received {:?}", t.text)))
        }
    }

    fn name(&mut self) -> Res<Token<'s>> {
        let t = self.take();
        if identifier(t.text) {
            Ok(t)
        } else {
            Err(t
                .loc
                .err(format!("expected identifier, received {:?}", t.text)))
        }
    }
    fn lookup(&self, key: Token<'s>) -> Res<Reg> {
        self.locals.get(key.text).copied().ok_or_else(|| {
            key.loc.err(format!(
                "uninitialized local {:?}. Declare constants before use, cycles are forbidden",
                key.text
            ))
        })
    }
    fn function(&mut self) -> Res<String> {
        self.eat("export");
        self.expect("function")?;
        let name = self.name()?;
        for text in ["(", "p", ",", "inputs", ",", "dt", ")", "{"] {
            self.expect(text)?
        }
        while self.eat("const") {
            let local = self.name()?;
            if matches!(local.text, "p" | "inputs" | "dt")
                || local.text == name.text
                || self.locals.contains_key(local.text)
            {
                return Err(local
                    .loc
                    .err(format!("duplicate or reserved binding {}", local.text)));
            }
            self.expect("=")?;
            let r = self.expr(0)?;
            if !self.eat(";") && self.current().loc.line == self.tokens[self.index - 1].loc.line {
                return Err(self.current().loc.err("expected semicolon or line break"));
            }
            self.locals.insert(local.text.into(), r);
        }
        let t = self.take();
        if t.text != "return" {
            return Err(t.loc.err(format!(
                "unsupported statement {:?}, expected const or return",
                t.text
            )));
        }
        if self.current().loc.line != t.loc.line {
            return Err(t.loc.err("expected return object on same line"));
        }
        self.expect("{")?;
        if !self.eat("}") {
            loop {
                let key = self.name()?;
                let value = if self.eat(":") {
                    self.expr(0)?
                } else {
                    self.lookup(key)?
                };
                self.b.write(key.loc, key.text, value)?;
                if self.eat("}") {
                    break;
                }
                self.expect(",")?;
                if self.eat("}") {
                    break;
                }
            }
        }
        self.eat(";");
        self.expect("}")?;
        self.eat(";");
        self.expect("")?;
        Ok(name.text.into())
    }

    fn expr(&mut self, limit: u8) -> Res<Reg> {
        use op::*;
        self.depth += 1;
        if self.depth > 24 {
            return Err(self.current().loc.err("expression nesting exceeds 24"));
        }
        let mut left = self.primary()?;
        loop {
            let t = self.current();
            let (prec, code) = match t.text {
                "||" => (1, OR),
                "&&" => (2, AND),
                "===" | "==" => (3, EQ),
                "!==" | "!=" => (3, NE),
                "<" => (4, LESS),
                ">" => (4, GREATER),
                "<=" => (4, LE),
                ">=" => (4, GE),
                "+" => (5, ADD),
                "-" => (5, SUB),
                "*" => (6, MUL),
                "/" => (6, DIV),
                _ => break,
            };
            if prec <= limit {
                break;
            }
            self.take();
            let right = self.expr(prec)?;
            left = self.b.op(t.loc, code, vec![left, right])?;
        }
        if limit == 0 && self.current().text == "?" {
            let loc = self.take().loc;
            let a = self.expr(0)?;
            self.expect(":")?;
            let b = self.expr(0)?;
            left = self.b.op(loc, SELECT, vec![left, a, b])?;
        }
        self.depth -= 1;
        Ok(left)
    }
    fn primary(&mut self) -> Res<Reg> {
        let tok = self.take();
        let l = tok.loc;
        let mut r = match tok.text {
            "(" => {
                let r = self.expr(0)?;
                self.expect(")")?;
                r
            }
            "-" | "!" => {
                let x = self.expr(7)?;
                self.b
                    .op(l, if tok.text == "-" { op::NEG } else { op::NOT }, vec![x])?
            }
            "dt" => self.b.emit(l, op::GET, 1, field::DT, &[], &[])?,
            "true" | "false" => self
                .b
                .literal(l, u8::from(tok.text == "true") as f32, BOOL)?,

            "p" | "inputs" => {
                self.expect(".")?;
                let key = self.name()?;
                if tok.text == "p" {
                    self.b.field(key.loc, key.text)?
                } else {
                    self.b.input(key.loc, key.text, None)?
                }
            }
            name if identifier(name) && self.eat("(") => self.call(tok)?,
            name if identifier(name) => self.lookup(tok)?,
            value => {
                let n = value
                    .parse::<f32>()
                    .map_err(|_| l.err(format!("expected expression, received {value:?}")))?;
                self.b.literal(l, n, 1)?
            }
        };
        while self.eat(".") {
            let suffix = self.name()?;
            r = self.b.swizzle(suffix.loc, r, suffix.text)?;
        }
        Ok(r)
    }
    fn call(&mut self, tok: Token<'s>) -> Res<Reg> {
        use op::*;
        let l = tok.loc;
        let sample = match tok.text {
            "sampleCurve" => CURVE,
            "sampleGradient" => GRADIENT,
            "sampleTexture" => TEXTURE,
            "sampleField" => FIELD,
            _ => 0,
        };
        if sample != 0 {
            self.expect("inputs")?;
            self.expect(".")?;
            let key = self.name()?;
            self.expect(",")?;
            let at = self.expr(0)?;
            self.expect(")")?;
            return self.b.input(key.loc, key.text, Some((sample, at)));
        }
        let mut args = Vec::new();
        if !self.eat(")") {
            loop {
                if args.len() >= 4 {
                    return Err(l.err("expected at most four arguments"));
                }
                args.push(self.expr(0)?);
                if self.eat(")") {
                    break;
                }
                self.expect(",")?;
                if self.eat(")") {
                    break;
                }
            }
        }
        let op = match tok.text {
            "vec2" => return self.b.pack(l, 2, args),
            "vec3" => return self.b.pack(l, 3, args),
            "vec4" | "color" => return self.b.pack(l, 4, args),
            "max" => MAX,
            "min" => MIN,
            "sqrt" => SQRT,
            "abs" => ABS,
            "saturate" => SATURATE,

            "step" => STEP,
            "smoothstep" => SMOOTH,
            "mix" | "lerp" => MIX,
            "clamp" => CLAMP,
            "sign" => SIGN,
            "sin" => SIN,
            "cos" => COS,
            "ceil" => CEIL,
            "floor" => FLOOR,
            "fract" => FRACT,
            "normalize" => NORMALIZE,
            "length" => LENGTH,
            "dot" => DOT,
            "cross" => CROSS,
            "distance" => {
                let diff = self.b.op(l, SUB, args)?;
                return self.b.op(l, LENGTH, vec![diff]);
            }
            "select" => SELECT,
            _ => return Err(l.err(format!("unsupported call {:?}", tok.text))),
        };
        self.b.op(l, op, args)
    }
}
