//! Finds places in the recipe's text. The interpreter reports a chain of calls
//! at the point where the chain starts, so `.bevel()` ten lines down has to be
//! found by reading the chain.
use std::ops::Range;

pub struct Source {
    text: String,
    /// Byte offset of each line.
    starts: Vec<usize>,
}
/// A call the prelude is answering.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Site {
    /// Where its chain starts, counted from one.
    pub line: u32,
    /// In UTF-16 units, as the interpreter counts.
    pub column: u32,
    /// How many method calls came before it in the chain. Below zero for a
    /// plain function.
    pub link: i64,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq)]
struct Link {
    name: String,
    method: bool,
    /// From the name to the closing bracket.
    range: Range<usize>,
}
/// How a word to replace is written in the recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Word,
    /// An option name, before `:` or as a short form.
    Option,
    /// Text inside quotes.
    Quoted,
    /// Exactly as given, such as a number or a quoted number.
    Raw,
}

impl Source {
    pub fn new(text: &str) -> Self {
        let starts = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
        Self { text: text.into(), starts }
    }
    fn offset(&self, line: u32, column: u32) -> usize {
        let Some(&start) = self.starts.get(line.saturating_sub(1) as usize) else { return self.text.len() };
        let mut units = 1;
        for (i, c) in self.text[start..].char_indices() {
            if units >= column || c == '\n' {
                return start + i;
            }
            units += c.len_utf16() as u32;
        }
        self.text.len()
    }
    pub fn line_at(&self, offset: usize) -> u32 {
        self.starts.partition_point(|&s| s <= offset) as u32
    }
    pub fn line(&self, line: u32) -> &str {
        let Some(&start) = self.starts.get(line.saturating_sub(1) as usize) else { return "" };
        self.text[start..].lines().next().unwrap_or_default()
    }
    /// The line of the call itself rather than of its chain.
    pub fn lines(&self) -> u32 {
        self.starts.len() as u32
    }
    pub fn line_of(&self, site: &Site) -> u32 {
        self.link(site).map_or(site.line, |l| self.line_at(l.range.start))
    }
    fn link(&self, site: &Site) -> Option<Link> {
        let links = self.chain(self.offset(site.line, site.column));
        let methods: Vec<&Link> = links.iter().filter(|l| l.method).collect();
        if site.link < 0 {
            return links.iter().find(|l| l.name == site.name).or(links.first()).cloned();
        }
        // A loop runs the same chain again, so the count wraps around.
        let nth = methods.get(site.link as usize % methods.len().max(1)).filter(|l| l.name == site.name);
        nth.or(methods.iter().find(|l| l.name == site.name)).map(|l| (*l).clone())
    }
    /// Every call in the chain that starts at `at`, outside any brackets.
    fn chain(&self, at: usize) -> Vec<Link> {
        let b = self.text.as_bytes();
        let (mut i, mut out) = (at, vec![]);
        let (mut name, mut method) = (None::<Range<usize>>, false);
        while i < b.len() {
            i = self.skip_space(i);
            match b.get(i) {
                Some(b'(') => {
                    let end = self.close(i);
                    if let Some(n) = name.take() {
                        out.push(Link { name: self.text[n.clone()].into(), method, range: n.start..end });
                    }
                    i = end;
                }
                Some(b'[') => (i, name) = (self.close(i), None),
                Some(b'.') => (i, method) = (i + 1, true),
                Some(b'?') if b.get(i + 1) == Some(&b'.') => (i, method) = (i + 2, true),
                Some(b'"' | b'\'' | b'`') if i == at => i = self.skip_quote(i),
                Some(c) if is_word(*c) && (i == at || method_follows(b, i)) => {
                    let end = i + b[i..].iter().take_while(|c| is_word(**c)).count();
                    name = Some(i..end);
                    i = end;
                }
                _ => break,
            }
        }
        out
    }
    fn skip_space(&self, mut i: usize) -> usize {
        let b = self.text.as_bytes();
        loop {
            match (b.get(i), b.get(i + 1)) {
                (Some(c), _) if c.is_ascii_whitespace() => i += 1,
                (Some(b'/'), Some(b'/')) => i += self.text[i..].find('\n').unwrap_or(self.text.len() - i),
                (Some(b'/'), Some(b'*')) => i += self.text[i..].find("*/").map_or(self.text.len() - i, |n| n + 2),
                _ => return i,
            }
        }
    }
    fn skip_quote(&self, at: usize) -> usize {
        let b = self.text.as_bytes();
        let mut i = at + 1;
        while i < b.len() && b[i] != b[at] {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        (i + 1).min(b.len())
    }
    /// The text between the quotes that open at `at`. None when no quote opens
    /// there or it is never closed.
    fn quoted(&self, at: usize) -> Option<&str> {
        let b = self.text.as_bytes();
        let quote = b.get(at).filter(|c| matches!(c, b'"' | b'\'' | b'`'))?;
        let mut i = at + 1;
        while b.get(i)? != quote {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        self.text.get(at + 1..i)
    }
    /// The offset after the bracket that closes the one at `at`.
    fn close(&self, at: usize) -> usize {
        let b = self.text.as_bytes();
        let (mut i, mut depth) = (at, 0);
        while i < b.len() {
            match b[i] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return i + 1;
                    }
                }
                b'"' | b'\'' | b'`' => {
                    i = self.skip_quote(i);
                    continue;
                }
                b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => {
                    i = self.skip_space(i);
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        b.len()
    }
    /// The innermost bracket that is never closed, with its line.
    pub fn unclosed(&self) -> Option<(u32, char)> {
        let b = self.text.as_bytes();
        let (mut i, mut open) = (0, vec![]);
        while i < b.len() {
            match b[i] {
                b'(' | b'[' | b'{' => open.push(i),
                b')' | b']' | b'}' => drop(open.pop()),
                b'"' | b'\'' | b'`' => {
                    i = self.skip_quote(i);
                    continue;
                }
                b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => {
                    i = self.skip_space(i);
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
        open.last().map(|&i| (self.line_at(i), b[i] as char))
    }
    /// The same program with `name(line)` at the start of every block that
    /// follows `)` or `=>`, on the same lines.
    pub fn traced(&self, name: &str) -> String {
        let b = self.text.as_bytes();
        let (mut out, mut i, mut from) = (String::new(), 0, 0);
        while i < b.len() {
            match b[i] {
                b'"' | b'\'' | b'`' => i = self.skip_quote(i),
                b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => i = self.skip_space(i),
                b'{' => {
                    let before = self.text[..i].trim_end();
                    i += 1;
                    if before.ends_with(')') || before.ends_with("=>") {
                        out += &self.text[from..i];
                        out += &format!("{name}({});", self.line_at(i - 1));
                        from = i;
                    }
                }
                _ => i += 1,
            }
        }
        out + &self.text[from.min(b.len())..]
    }
    /// Calls of one function by name: whether it has text as its first
    /// argument, that text, and the line. Comments and text are skipped.
    pub fn calls(&self, name: &str) -> Vec<(bool, String, u32)> {
        self.words(name, false).into_iter().map(|(r, t)| (t.is_some(), t.unwrap_or_default(), self.line_at(r.start))).collect()
    }
    /// Every top-level `entry("name", ...)` with the line break after it.
    pub fn entries(&self) -> Vec<(Range<usize>, String)> {
        let b = self.text.as_bytes();
        let found = self.words("entry", true).into_iter().filter_map(|(r, t)| Some((r, t?)));
        found.map(|(r, t)| {
            let more = b[r.end..].iter().take_while(|c| matches!(c, b' ' | b';')).count();
            let end = r.end + more + usize::from(b.get(r.end + more) == Some(&b'\n'));
            (r.start..end, t)
        }).collect()
    }
    /// Calls of `name` with the quoted first argument. The range starts at the
    /// name. With `top` it ends after the closing bracket, which is slow to find
    /// for calls inside calls, and otherwise after the name.
    fn words(&self, name: &str, top: bool) -> Vec<(Range<usize>, Option<String>)> {
        let b = self.text.as_bytes();
        let (mut i, mut depth, mut out) = (0, 0i32, vec![]);
        while i < b.len() {
            match b[i] {
                b'"' | b'\'' | b'`' => i = self.skip_quote(i),
                b'/' if matches!(b.get(i + 1), Some(b'/' | b'*')) => i = self.skip_space(i),
                c if is_word(c) => {
                    let end = i + b[i..].iter().take_while(|c| is_word(**c)).count();
                    let open = self.skip_space(end);
                    let ours = &self.text[i..end] == name && b.get(open) == Some(&b'(') && !method_follows(b, i);
                    if ours && (!top || depth == 0) {
                        let word = self.quoted(self.skip_space(open + 1)).map(str::to_owned);
                        let close = if top { self.close(open) } else { end };
                        out.push((i..close, word));
                        i = close;
                        continue;
                    }
                    i = end;
                }
                c => {
                    depth += i32::from(matches!(c, b'(' | b'[' | b'{')) - i32::from(matches!(c, b')' | b']' | b'}'));
                    i += 1;
                }
            }
        }
        out
    }
    /// Names the recipe declares itself.
    pub fn declared(&self) -> Vec<&str> {
        let mut out = vec![];
        let mut words = self.text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).filter(|w| !w.is_empty());
        while let Some(w) = words.next() {
            if matches!(w, "const" | "let" | "var" | "function") {
                out.extend(words.next());
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
    /// Write the line with one word corrected. Gives up when the word is
    /// missing or appears more than once, since a wrong correction is worse
    /// than none.
    pub fn correct(&self, site: &Site, wrong: &str, right: &str, style: Style) -> Option<(u32, String)> {
        let range = match self.link(site) {
            Some(l) => l.range,
            None => {
                let start = self.offset(site.line, site.column);
                start..start + self.text[start..].find('\n').unwrap_or(self.text.len() - start)
            }
        };
        self.correct_in(range, wrong, right, style)
    }
    /// [`Source::correct`] anywhere on one line.
    pub fn correct_line(&self, line: u32, wrong: &str, right: &str, style: Style) -> Option<(u32, String)> {
        let start = *self.starts.get(line.saturating_sub(1) as usize)?;
        self.correct_in(start..start + self.line(line).len(), wrong, right, style)
    }
    fn correct_in(&self, range: Range<usize>, wrong: &str, right: &str, style: Style) -> Option<(u32, String)> {
        if wrong.is_empty() {
            return None;
        }
        let b = self.text.as_bytes();
        let fits = |i: usize, w: &str| {
            let end = i + w.len();
            let (first, last) = (w.as_bytes()[0], w.as_bytes()[w.len() - 1]);
            let clear = (i == 0 || !is_word(first) || !is_word(b[i - 1])) && (end >= b.len() || !is_word(last) || !is_word(b[end]));
            clear && match style {
                Style::Word | Style::Raw => true,
                Style::Option => {
                    let next = self.skip_space(if matches!(b.get(end), Some(b'"' | b'\'')) { end + 1 } else { end });
                    matches!(b.get(next), Some(b':' | b',' | b'}'))
                }
                Style::Quoted => i > 0 && matches!(b[i - 1], b'"' | b'\'' | b'`') && b.get(end) == Some(&b[i - 1]),
            }
        };
        let single = wrong.replace('"', "'");
        let mut found = vec![];
        for w in [wrong, single.as_str()] {
            found.extend(self.text[range.clone()].match_indices(w).map(|(i, _)| i + range.start).filter(|&i| fits(i, w)));
        }
        found.sort_unstable();
        found.dedup();
        let &[at] = found.as_slice() else { return None };
        let line = self.line_at(at);
        let start = self.starts[line as usize - 1];
        let old = self.line(line);
        // A line break is not part of any line, so nothing on one is a word.
        let new = format!("{}{right}{}", old.get(..at - start)?, old.get(at - start + wrong.len()..).unwrap_or_default());
        Some((line, new.trim().to_owned())).filter(|(_, s)| s.len() <= 200)
    }
}
fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 128
}
/// Whether the word at `i` comes after a dot, so it continues the chain.
fn method_follows(b: &[u8], i: usize) -> bool {
    b[..i].iter().rev().find(|c| !c.is_ascii_whitespace()) == Some(&b'.')
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Everything that reads a recipe's text, at every place in it.
    fn read(text: &str) {
        let s = Source::new(text);
        for name in ["use", "entry", "é"] {
            s.calls(name);
        }
        let _ = (s.entries(), s.declared(), s.unclosed(), s.traced("__block"));
        for line in 0..s.starts.len() as u32 + 2 {
            for column in [0, 1, 2, 5, 9, 40, u32::MAX] {
                for link in [-1, 0, 7, i64::MAX] {
                    let at = Site { line, column, link, name: "cut".into() };
                    s.line_of(&at);
                    for style in [Style::Word, Style::Option, Style::Quoted, Style::Raw] {
                        for wrong in ["é", "x", "\n", "\r", "\r\n", "(", "\""] {
                            s.correct(&at, wrong, "y", style);
                            s.correct_line(line, wrong, "y", style);
                        }
                    }
                }
            }
        }
        super::super::library::uses(text);
        let kept = super::super::library::trim(text, &Default::default());
        super::super::library::join(&kept, text);
        super::super::library::join(text, &kept);
    }
    #[test]
    fn text_that_breaks_off_anywhere_can_be_read() {
        for text in ["use(", "use(\"", "use(\"é", "use('é\\", "entry(`é${", "f({ \"\n\": 1\r\n})", "é.cut(/*", "\\\"é", "use(\"a\\é\")"] {
            read(text);
        }
        let text = "use(\"é@1\");\r\nentry('é\\'', { a: `x` }, () => { é /* ü */ .cut(\"x\")?.é[0] }) // é\nentry(\"b\")";
        let marks: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        for (n, &a) in marks.iter().enumerate() {
            read(&text[a..]);
            read(&text[..a]);
            for &b in marks[n..].iter().skip(1).take(6) {
                read(&format!("{}{}", &text[..a], &text[b..]));
            }
        }
    }
    #[test]
    fn only_a_closed_quote_names_a_library() {
        let names = |t: &str| -> Vec<String> { super::super::library::uses(t).into_iter().map(|u| u.0).collect() };
        assert_eq!(names("use(\"stock@1\")"), ["stock@1"]);
        assert_eq!(names("use(\"stock@1"), Vec::<String>::new());
        assert_eq!(names("use(\"\")"), [""]);
    }
    const TEXT: &str = "const a =\n  box(1, (2), \")\")\n  // .cut( in a comment\n  .cut(b.cut(c), 'x')\n  .bevel(\"all\", 1)\n  .cut({ radios: 2 })\nfoo()\n";
    fn site(link: i64, name: &str) -> Site {
        Site { line: 2, column: 3, link, name: name.into() }
    }
    #[test]
    fn links_of_a_chain_have_their_own_lines() {
        let s = Source::new(TEXT);
        assert_eq!(s.line_of(&site(-1, "box")), 2);
        assert_eq!(s.line_of(&site(0, "cut")), 4);
        assert_eq!(s.line_of(&site(1, "bevel")), 5);
        assert_eq!(s.line_of(&site(2, "cut")), 6);
        // A second run of the same chain in a loop.
        assert_eq!(s.line_of(&site(5, "cut")), 6);
        assert_eq!(s.chain(s.offset(2, 3)).len(), 4, "stops before foo()");
    }
    #[test]
    fn corrections_need_exactly_one_match() {
        let s = Source::new(TEXT);
        assert_eq!(s.correct(&site(2, "cut"), "radios", "radius", Style::Option), Some((6, ".cut({ radius: 2 })".into())));
        assert_eq!(s.correct(&site(0, "cut"), "x", "y", Style::Quoted), Some((4, ".cut(b.cut(c), 'y')".into())));
        assert_eq!(s.correct(&site(0, "cut"), "radios", "radius", Style::Option), None);
        assert_eq!(Source::new("f(1, 1)").correct_line(1, "1", "2", Style::Raw), None);
        assert_eq!(Source::new("f('1')").correct_line(1, "\"1\"", "1", Style::Raw), Some((1, "f(1)".into())));
    }
    #[test]
    fn finds_the_bracket_left_open() {
        assert_eq!(Source::new("a(1)\nb([1,\n2)\n").unclosed(), Some((2, '(')));
        assert_eq!(Source::new("a(1, \"(\") // (\n").unclosed(), None);
    }
}
