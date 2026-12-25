//! Screen derivatives for the materials of a project, in a shader that has
//! no screen.
//!
//! The raster shades four pixels side by side and takes `dpdx` from the
//! difference between two of them. The path tracer does the same at a hit: a
//! material that asks for a derivative runs three times, one pixel beside the
//! hit along x, one along y, and at the hit. The first two runs write down
//! what each derivative was asked of, in order, and the last takes the
//! differences. As in the raster, a derivative of a derivative is not to be
//! had: it is zero.
use std::collections::{BTreeMap, BTreeSet};

const ASKS: [&str; 9] = ["dpdx", "dpdy", "fwidth", "dpdxFine", "dpdyFine", "fwidthFine", "dpdxCoarse", "dpdyCoarse", "fwidthCoarse"];
/// The hooks that the material system calls, each once for its material.
const HOOKS: [&str; 3] = ["oe_custom_surface_", "oe_custom_mask_", "custom_surface_"];

const TAPE: &str = "
var<private> pt_axis:u32;     // 0 the hit itself, 1 and 2 one pixel beside it
var<private> pt_asked:vec2u;  // derivatives so far, along x and along y
var<private> pt_tape:array<vec4f,64>;
fn pt_slope(k:u32,v:vec4f)->vec4f{
    if pt_axis!=0u&&pt_axis!=k+1u{return vec4f(0.);}
    let i=pt_asked[k];
    if k==0u{pt_asked.x=i+1u;}else{pt_asked.y=i+1u;}
    if i>=32u{return vec4f(0.);}
    if pt_axis==0u{return pt_tape[k*32u+i]-v;}
    pt_tape[k*32u+i]=v;
    return vec4f(0.);
}
";

fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
/// Where `name(` starts as a whole word at or after `from`.
fn call(code: &str, name: &str, mut from: usize) -> Option<usize> {
    while let Some(at) = code[from..].find(name).map(|i| i + from) {
        let end = at + name.len();
        if (at == 0 || !word(code.as_bytes()[at - 1])) && code.as_bytes().get(end) == Some(&b'(') {
            return Some(at);
        }
        from = end;
    }
    None
}
/// The position after the bracket that closes the one at `open`.
fn close(code: &str, open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in code.as_bytes().iter().enumerate().skip(open) {
        match c {
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}
/// Code with its comments turned to spaces, so that positions stay.
fn plain(code: &str) -> String {
    let mut out = code.as_bytes().to_vec();
    let mut i = 0;
    while i + 1 < out.len() {
        let end = match &out[i..i + 2] {
            b"//" => out[i..].iter().position(|&c| c == b'\n').map_or(out.len(), |n| i + n),
            b"/*" => code[i..].find("*/").map_or(out.len(), |n| i + n + 2),
            _ => {
                i += 1;
                continue;
            }
        };
        out[i..end].iter_mut().filter(|c| **c != b'\n').for_each(|c| *c = b' ');
        i = end;
    }
    String::from_utf8(out).unwrap_or_else(|_| code.to_owned())
}
fn split(list: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (vec![], 0, 0);
    for (i, c) in list.bytes().enumerate() {
        match c {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b')' | b']' | b'}' | b'>' => depth -= 1,
            b',' if depth == 0 => {
                out.push(&list[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&list[from..]);
    out.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect()
}
/// `name: Type` pairs of a parameter list or a struct, without attributes.
fn fields(list: &str) -> BTreeMap<String, String> {
    split(list)
        .into_iter()
        .filter_map(|f| {
            let (name, ty) = f.split_once(':')?;
            Some((name.rsplit([' ', ')']).next()?.trim().to_owned(), kind(ty)))
        })
        .collect()
}
/// One spelling for each float type.
fn kind(ty: &str) -> String {
    let ty: String = ty.split_whitespace().collect();
    match ty.strip_prefix("vec").and_then(|t| t.strip_suffix("<f32>")) {
        Some(n) => format!("vec{n}f"),
        None => ty,
    }
}

struct Function {
    /// Of the whole text and of the body between its braces.
    all: std::ops::Range<usize>,
    body: std::ops::Range<usize>,
    takes: BTreeMap<String, String>,
    names: Vec<String>,
    gives: String,
}
struct Program<'a> {
    code: &'a str,
    functions: BTreeMap<String, Function>,
    structs: BTreeMap<String, BTreeMap<String, String>>,
}
impl<'a> Program<'a> {
    fn read(code: &'a str) -> Self {
        let (mut functions, mut structs) = (BTreeMap::new(), BTreeMap::new());
        let mut at = 0;
        // Declarations sit at the outermost level: skip over every body.
        while at < code.len() {
            let rest = &code[at..];
            let starts = at == 0 || !word(code.as_bytes()[at - 1]);
            if starts && rest.starts_with("fn ") {
                if let Some((name, f)) = Self::function(code, at) {
                    at = f.all.end;
                    functions.insert(name, f);
                    continue;
                }
            } else if starts && rest.starts_with("struct ") {
                if let Some(open) = rest.find('{').map(|i| at + i)
                    && let Some(end) = close(code, open)
                {
                    structs.insert(code[at + 7..open].trim().to_owned(), fields(&code[open + 1..end - 1]));
                    at = end;
                    continue;
                }
            }
            at += rest.chars().next().map_or(1, char::len_utf8);
        }
        Self { code, functions, structs }
    }
    fn function(code: &str, at: usize) -> Option<(String, Function)> {
        let open = at + code[at..].find('(')?;
        let shut = close(code, open)?;
        let brace = shut + code[shut..].find('{')?;
        let end = close(code, brace)?;
        let list = &code[open + 1..shut - 1];
        let names = split(list).iter().filter_map(|f| Some(f.split_once(':')?.0.rsplit([' ', ')']).next()?.trim().to_owned())).collect();
        let gives = code[shut..brace].split_once("->").map_or(String::new(), |(_, t)| kind(t));
        Some((code[at + 3..open].trim().to_owned(), Function { all: at..end, body: brace + 1..end - 1, takes: fields(list), names, gives }))
    }
    fn calls(&self, name: &str) -> Vec<&str> {
        let body = &self.code[self.functions[name].body.clone()];
        self.functions.keys().map(String::as_str).filter(|n| call(body, n, 0).is_some()).collect()
    }
    /// The type of an expression at `at` in a function, or None.
    fn typed(&self, f: &Function, at: usize, text: &str, deep: u32) -> Option<String> {
        if deep > 24 {
            return None;
        }
        let mut p = Reader { program: self, f, at, text: text.as_bytes(), i: 0, deep };
        let ty = p.sum()?;
        p.space();
        (p.i == p.text.len()).then_some(ty)
    }
    fn named(&self, f: &Function, at: usize, name: &str, deep: u32) -> Option<String> {
        let before = &self.code[f.body.start..at];
        let mut found = None;
        for word_ in ["let", "var"] {
            let mut from = 0;
            while let Some(i) = before[from..].find(word_).map(|i| i + from) {
                from = i + 3;
                if i > 0 && word(before.as_bytes()[i - 1]) {
                    continue;
                }
                let rest = before[from..].trim_start();
                let Some(tail) = rest.strip_prefix(name).filter(|t| !t.bytes().next().is_some_and(word)) else { continue };
                if found.is_none_or(|(n, _)| n < i) {
                    found = Some((i, tail));
                }
            }
        }
        let Some((i, tail)) = found else { return f.takes.get(name).cloned() };
        let end = tail.find(';')?;
        let (left, right) = tail[..end].split_once('=').unwrap_or((&tail[..end], ""));
        match left.trim().strip_prefix(':') {
            Some(ty) => Some(kind(ty)),
            None => self.typed(f, f.body.start + i, right.trim(), deep + 1),
        }
    }
}

/// Just enough of WGSL's expressions to tell a number from a vector.
struct Reader<'a, 'b> {
    program: &'a Program<'b>,
    f: &'a Function,
    at: usize,
    text: &'a [u8],
    i: usize,
    deep: u32,
}
impl Reader<'_, '_> {
    fn space(&mut self) {
        while self.text.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
    }
    fn next(&mut self) -> Option<u8> {
        self.space();
        self.text.get(self.i).copied()
    }
    fn sum(&mut self) -> Option<String> {
        let mut ty = self.one()?;
        while let Some(c) = self.next() {
            if !b"+-*/%".contains(&c) {
                break;
            }
            self.i += 1;
            let other = self.one()?;
            if ty != other {
                ty = match (ty.as_str(), other.as_str()) {
                    ("f32", v) if v.starts_with("vec") => other,
                    (v, "f32") if v.starts_with("vec") => ty,
                    _ => return None,
                };
            }
        }
        Some(ty)
    }
    fn one(&mut self) -> Option<String> {
        let c = self.next()?;
        if c == b'-' {
            self.i += 1;
            return self.one();
        }
        let start = self.i;
        let mut ty = if c == b'(' {
            let text = std::str::from_utf8(self.text).ok()?;
            self.i = close(text, start)?;
            self.part(start + 1, self.i - 1)?
        } else if c.is_ascii_digit() || c == b'.' {
            while let Some(&c) = self.text.get(self.i) {
                let sign = b"+-".contains(&c) && b"eE".contains(&self.text[self.i - 1]);
                if !(c.is_ascii_alphanumeric() || c == b'.' || sign) || self.i == start && sign {
                    break;
                }
                self.i += 1;
            }
            // A whole number becomes a float beside one.
            "f32".to_owned()
        } else {
            while self.text.get(self.i).copied().is_some_and(word) {
                self.i += 1;
            }
            let text = std::str::from_utf8(self.text).ok()?;
            let mut name = text[start..self.i].to_owned();
            if name.is_empty() {
                return None;
            }
            if text[self.i..].starts_with("<f32>") {
                name = kind(&format!("{name}<f32>"));
                self.i += 5;
            }
            if self.next() == Some(b'(') {
                let open = self.i;
                self.i = close(text, open)?;
                self.called(&name, split(&text[open + 1..self.i - 1]))?
            } else {
                self.program.named(self.f, self.at, &name, self.deep)?
            }
        };
        while let Some(c) = self.text.get(self.i).copied() {
            if c == b'[' {
                let text = std::str::from_utf8(self.text).ok()?;
                self.i = close(text, self.i)?;
                ty = ty.starts_with("vec").then(|| "f32".to_owned())?;
            } else if c == b'.' {
                let start = self.i + 1;
                self.i = start;
                while self.text.get(self.i).copied().is_some_and(word) {
                    self.i += 1;
                }
                let name = std::str::from_utf8(&self.text[start..self.i]).ok()?;
                ty = if ty.starts_with("vec") {
                    if name.len() == 1 { "f32".to_owned() } else { format!("vec{}f", name.len()) }
                } else {
                    self.program.structs.get(&ty)?.get(name)?.clone()
                };
            } else {
                break;
            }
        }
        Some(ty)
    }
    fn part(&self, from: usize, to: usize) -> Option<String> {
        self.program.typed(self.f, self.at, std::str::from_utf8(&self.text[from..to]).ok()?, self.deep + 1)
    }
    fn called(&self, name: &str, args: Vec<&str>) -> Option<String> {
        if let Some(f) = self.program.functions.get(name) {
            return Some(f.gives.clone());
        }
        match name {
            "f32" | "length" | "distance" | "dot" => Some("f32".into()),
            "vec2f" | "vec3f" | "vec4f" => Some(name.into()),
            "cross" => Some("vec3f".into()),
            "abs" | "acos" | "asin" | "atan" | "atan2" | "ceil" | "clamp" | "cos" | "exp" | "exp2" | "floor" | "fma" | "fract" | "inverseSqrt"
            | "log" | "log2" | "max" | "min" | "mix" | "normalize" | "pow" | "reflect" | "round" | "saturate" | "select" | "sign" | "sin"
            | "smoothstep" | "sqrt" | "step" | "tan" | "tanh" | "trunc" | "sat" => {
                self.program.typed(self.f, self.at, args.first()?, self.deep + 1)
            }
            _ if ASKS.contains(&name) => self.program.typed(self.f, self.at, args.first()?, self.deep + 1),
            _ => None,
        }
    }
}

/// One function's text with every derivative taken from the tape, and
/// whether all of their types were found.
fn rewrite(program: &Program<'_>, f: &Function, range: std::ops::Range<usize>, sure: &mut bool) -> String {
    let mut out = String::new();
    let mut at = range.start;
    while at < range.end {
        let text = &program.code[..range.end];
        let Some((start, name)) = ASKS.iter().filter_map(|n| Some((call(text, n, at)?, *n))).min() else { break };
        let open = start + name.len();
        let Some(end) = close(text, open) else { break };
        let ty = program.typed(f, start, &program.code[open + 1..end - 1], 0);
        let inner = rewrite(program, f, open + 1..end - 1, sure);
        out.push_str(&program.code[at..start]);
        let shape = match ty.as_deref() {
            Some("f32") => Some((",0.,0.,0.", "x")),
            Some("vec2f") => Some((",0.,0.", "xy")),
            Some("vec3f") => Some((",0.", "xyz")),
            Some("vec4f") => Some(("", "xyzw")),
            _ => None,
        };
        out.push_str(&match shape {
            Some((rest, lanes)) => {
                let one = |k: u32| format!("pt_slope({k}u,vec4f({inner}{rest})).{lanes}");
                match &name[..4] {
                    "dpdx" => one(0),
                    "dpdy" => one(1),
                    _ => format!("(abs({})+abs({}))", one(0), one(1)),
                }
            }
            None => {
                *sure = false;
                format!("(({inner})*0.)")
            }
        });
        at = end;
    }
    out.push_str(&program.code[at..range.end]);
    out
}

/// Give the project's materials in `code` their screen derivatives. Returns
/// the new text and the hooks in which one had to be left at zero.
pub(super) fn give(code: &str) -> (String, Vec<String>) {
    let bare = plain(code);
    let program = Program::read(&bare);
    let hooks: Vec<&str> = program
        .functions
        .keys()
        .map(String::as_str)
        .filter(|n| HOOKS.iter().any(|h| n.strip_prefix(h).is_some_and(|t| !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit()))))
        .collect();
    let asks = |name: &str| {
        let body = &bare[program.functions[name].body.clone()];
        ASKS.iter().any(|a| call(body, a, 0).is_some())
    };
    let (mut texts, mut unsure, mut runs) = (BTreeMap::new(), vec![], String::new());
    let mut wrapped = vec![];
    for hook in hooks {
        let mut reached = BTreeSet::from([hook]);
        let mut open = vec![hook];
        while let Some(name) = open.pop() {
            open.extend(program.calls(name).into_iter().filter(|n| reached.insert(n)));
        }
        let mut sure = true;
        let mut any = false;
        for name in reached.into_iter().filter(|n| asks(n)) {
            any = true;
            let (_, _, known) = texts.entry(name).or_insert_with(|| {
                let f = &program.functions[name];
                let mut known = true;
                let text = rewrite(&program, f, f.all.clone(), &mut known);
                (f.all.clone(), text, known)
            });
            sure &= *known;
        }
        if !any {
            continue;
        }
        if !sure {
            unsure.push(hook.to_owned());
        }
        let f = &program.functions[hook];
        let Some(first) = f.names.first() else { continue };
        let known = program.structs.get(&f.takes[first]);
        let list = f.names.iter().map(|n| format!("{n}:{}", f.takes[n])).collect::<Vec<_>>().join(",");
        let rest: String = f.names[1..].iter().map(|n| format!(",{n}")).collect();
        let beside = |k: usize| {
            let mut out = String::new();
            for (field, step) in [("position", ["pt_step_x.xyz", "pt_step_y.xyz"]), ("uv", ["pt_step_uv.xy", "pt_step_uv.zw"])] {
                if known.is_some_and(|s| s.contains_key(field)) {
                    out += &format!("q.{field}+={};", step[k]);
                }
            }
            out
        };
        runs += &format!(
            // One call in a loop, because the compiler copies the material to each call.
            "fn pt_run_{hook}({list})->{gives}{{\nvar out:{gives};\nfor(var k=1u;k<4u;k++){{\nvar q={first};\nif k==1u{{{}}}else if k==2u{{{}}}\npt_axis=k%3u;pt_asked=vec2u(0u);out={hook}(q{rest});\n}}\nreturn out;\n}}\n",
            beside(0),
            beside(1),
            gives = f.gives
        );
        wrapped.push(hook);
    }
    if texts.is_empty() {
        return (code.to_owned(), unsure);
    }
    let mut out = String::new();
    let mut at = 0;
    let mut parts: Vec<_> = texts.into_values().collect();
    parts.sort_by_key(|(range, ..)| range.start);
    for (range, text, _) in parts {
        out.push_str(&code[at..range.start]);
        out.push_str(&text);
        at = range.end;
    }
    out.push_str(&code[at..]);
    for hook in wrapped {
        let mut from = 0;
        while let Some(i) = call(&out, hook, from) {
            from = i + hook.len();
            if !out[..i].ends_with("fn ") {
                out.insert_str(i, "pt_run_");
                from += 7;
            }
        }
    }
    (out + TAPE + &runs, unsure)
}

#[cfg(test)]
#[path = "slopes_tests.rs"]
mod tests;
