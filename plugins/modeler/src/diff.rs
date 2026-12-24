//! Three-way text merge after Khanna, Kunal and Pierce, "A Formal
//! Investigation of Diff3" (2007): pieces that all three texts share hold the
//! rest in place, and a stretch between them is taken from the side that
//! changed it.

pub enum Hunk {
    Same(String),
    Clash { base: String, ours: String, theirs: String },
}

/// For each item of `a`, the item of `b` it is matched with. A longest common
/// subsequence.
fn matches(a: &[&str], b: &[&str]) -> Vec<Option<usize>> {
    let mut out = vec![None; a.len()];
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    (0..head).for_each(|i| out[i] = Some(i));
    (0..tail).for_each(|i| out[a.len() - 1 - i] = Some(b.len() - 1 - i));
    let (x, y) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    // Rewritten beyond recognition. Comparing would cost more than it tells.
    if x.len().saturating_mul(y.len()) > 24_000_000 {
        return out;
    }
    let wide = y.len() + 1;
    let mut best = vec![0u16; (x.len() + 1) * wide];
    for i in (0..x.len()).rev() {
        for j in (0..y.len()).rev() {
            best[i * wide + j] =
                if x[i] == y[j] { best[(i + 1) * wide + j + 1].saturating_add(1) } else { best[(i + 1) * wide + j].max(best[i * wide + j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i] == y[j] {
            out[head + i] = Some(head + j);
            (i, j) = (i + 1, j + 1);
        } else if best[(i + 1) * wide + j] >= best[i * wide + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}
fn three(base: &[&str], ours: &[&str], theirs: &[&str]) -> Vec<Hunk> {
    let (left, right) = (matches(base, ours), matches(base, theirs));
    let mut out: Vec<Hunk> = vec![];
    let same = |out: &mut Vec<Hunk>, text: &[&str]| match out.last_mut() {
        Some(Hunk::Same(s)) => text.iter().for_each(|t| s.push_str(t)),
        _ => out.push(Hunk::Same(text.concat())),
    };
    let (mut b, mut o, mut t) = (0, 0, 0);
    loop {
        if b < base.len() && left[b] == Some(o) && right[b] == Some(t) {
            same(&mut out, &base[b..=b]);
            (b, o, t) = (b + 1, o + 1, t + 1);
            continue;
        }
        let (eb, eo, et) = (b..base.len()).find_map(|k| Some((k, left[k]?, right[k]?))).unwrap_or((base.len(), ours.len(), theirs.len()));
        let (x, y, z) = (&base[b..eb], &ours[o..eo], &theirs[t..et]);
        if x == y {
            same(&mut out, z);
        } else if x == z || y == z {
            same(&mut out, y);
        } else {
            out.push(Hunk::Clash { base: x.concat(), ours: y.concat(), theirs: z.concat() });
        }
        (b, o, t) = (eb, eo, et);
        if b == base.len() && o == ours.len() && t == theirs.len() {
            return out;
        }
    }
}
pub fn lines(base: &str, ours: &str, theirs: &str) -> Vec<Hunk> {
    let split = |s| str::split_inclusive(s, '\n').collect::<Vec<_>>();
    three(&split(base), &split(ours), &split(theirs))
}
/// The same by words, for lines that both sides touched. Whole lines that
/// both put in one place go in after each other. None when they changed the
/// same words.
pub fn words(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let hunks = three(&split_words(base), &split_words(ours), &split_words(theirs));
    let join = |h: Hunk| match h {
        Hunk::Same(text) => Some(text),
        Hunk::Clash { base, ours, theirs } => (base.is_empty() && ours.ends_with('\n') && theirs.ends_with('\n')).then(|| ours + &theirs),
    };
    hunks.into_iter().map(join).collect()
}
fn split_words(s: &str) -> Vec<&str> {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.');
    let mut out = vec![];
    let mut from = 0;
    let mut last: Option<char> = None;
    for (i, c) in s.char_indices() {
        if last.is_some_and(|l| !(word(l) && word(c))) {
            out.push(&s[from..i]);
            from = i;
        }
        last = Some(c);
    }
    if from < s.len() {
        out.push(&s[from..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(base: &str, ours: &str, theirs: &str) -> Option<String> {
        lines(base, ours, theirs).iter().map(|h| if let Hunk::Same(s) = h { Some(s.as_str()) } else { None }).collect()
    }
    #[test]
    fn changes_apart_are_joined_and_changes_together_are_not() {
        let base = "a\nb\nc\nd\n";
        assert_eq!(merged(base, "a\nB\nc\nd\n", "a\nb\nc\nd\ne\n").unwrap(), "a\nB\nc\nd\ne\n");
        assert_eq!(merged(base, "b\nc\nd\n", "a\nb\nc\nD\n").unwrap(), "b\nc\nD\n");
        assert_eq!(merged(base, "a\nX\nc\nd\n", "a\nX\nc\nd\n").unwrap(), "a\nX\nc\nd\n");
        assert!(merged(base, "a\nX\nc\nd\n", "a\nY\nc\nd\n").is_none());
        assert!(merged(base, "a\nb\nc\nd\nours\n", "a\nb\nc\nd\ntheirs\n").is_none());
        assert_eq!(merged("", "", "").unwrap(), "");
    }
    #[test]
    fn one_line_can_hold_two_changes() {
        assert_eq!(words("box(0.1, 0.2, 0.3)\n", "box(0.15, 0.2, 0.3)\n", "box(0.1, 0.2, 0.35)\n").unwrap(), "box(0.15, 0.2, 0.35)\n");
        assert!(words("box(0.1)", "box(0.2)", "box(0.3)").is_none());
        assert_eq!(words("f(1, 2)\n", "a()\nf(3, 2)\n", "b()\nf(1, 4)\n").unwrap(), "a()\nb()\nf(3, 4)\n");
        assert_eq!(words("p({ a: 1 })", "p({ a: 1, b: 2 })", "q({ a: 1 })").unwrap(), "q({ a: 1, b: 2 })");
    }
}
