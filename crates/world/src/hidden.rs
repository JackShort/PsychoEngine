//! Text for others to read, without the names of people and folders in it.
use std::path::PathBuf;

/// What a report must not repeat: where the player keeps files, and who they are.
pub struct Hidden {
    /// Folders and what stands for each. The longest is first.
    pub folders: Vec<(String, &'static str)>,
    pub names: Vec<(String, &'static str)>,
}
impl Hidden {
    pub const NOTHING: Self = Self { folders: vec![], names: vec![] };
    /// `own` are folders of the game, with what stands for each.
    pub fn new(own: &[(PathBuf, &'static str)]) -> Self {
        let var = |name: &str| std::env::var(name).ok();
        let around = [("LOCALAPPDATA", "<local data>"), ("APPDATA", "<user data>"), ("TEMP", "<temporary files>"), ("TMPDIR", "<temporary files>"), ("USERPROFILE", "<user folder>"), ("HOME", "<user folder>")];
        let mut folders: Vec<_> = own.iter().map(|(p, label)| (p.to_string_lossy().into_owned(), *label)).chain(around.iter().filter_map(|(name, label)| Some((var(name)?, *label)))).collect();
        for (folder, _) in &mut folders {
            *folder = folder.trim_start_matches(r"\\?\").trim_end_matches(['/', '\\']).to_string();
        }
        // The root of a drive says nothing about the player.
        folders.retain(|(folder, _)| folder.len() > 3);
        folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
        let names = [("USERNAME", "<user>"), ("USER", "<user>"), ("COMPUTERNAME", "<computer>")];
        let names = names.iter().filter_map(|(name, label)| Some((var(name)?, *label))).filter(|(name, _)| name.chars().count() > 1).collect();
        Self { folders, names }
    }
    /// The text without the player's name and with only the last part of each path.
    pub fn clean(&self, text: &str) -> String {
        let separator = |c: char| c == '/' || c == '\\';
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while let Some(c) = text[at..].chars().next() {
            let rest = &text[at..];
            let apart = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            if apart(out.chars().next_back()) {
                let known = |list: &[(String, &'static str)]| list.iter().find_map(|(what, label)| Some((starts(rest, what).filter(|n| apart(rest[*n..].chars().next()))?, *label)));
                if let Some((n, label)) = known(&self.folders).or_else(|| known(&self.names)) {
                    out.push_str(label);
                    at += n;
                    continue;
                }
                if let Some(root) = root(rest, out.chars().next_back()) {
                    // A path can hold spaces, so it goes on to a character it
                    // cannot hold or to the next path.
                    let mut before = c;
                    let end = rest[root..].char_indices().find(|(i, c)| {
                        let next = before == ' ' && self::root(&rest[root + i..], None).is_some();
                        before = *c;
                        next || "\"<>|*?:•".contains(*c) || c.is_control()
                    });
                    let path = &rest[..end.map_or(rest.len(), |(i, _)| root + i)];
                    if let Some((last, c)) = path.char_indices().rfind(|(_, c)| separator(*c)) {
                        out.push_str("<folder>");
                        out.push(c);
                        at += last + 1;
                        continue;
                    }
                }
            }
            out.push(c);
            at += c.len_utf8();
        }
        out
    }
}
/// Whether `text` begins with `what`, in any case and with any separators.
/// Returns the bytes it takes. Debug output doubles backslashes.
fn starts(text: &str, what: &str) -> Option<usize> {
    let separator = |c: char| c == '/' || c == '\\';
    let mut from = text.char_indices().peekable();
    for c in what.chars() {
        let (_, found) = from.next()?;
        if separator(c) {
            if !separator(found) {
                return None;
            }
            from.next_if(|(_, c)| *c == '\\');
        } else if found != c && !found.to_lowercase().eq(c.to_lowercase()) {
            return None;
        }
    }
    Some(from.peek().map_or(text.len(), |(i, _)| *i))
}
/// The length of a path's beginning: a drive, a server or a home folder.
fn root(text: &str, before: Option<char>) -> Option<usize> {
    let b = text.as_bytes();
    let separator = |b: Option<&u8>| matches!(b, Some(b'/' | b'\\'));
    if b.first()?.is_ascii_alphabetic() && b.get(1) == Some(&b':') && separator(b.get(2)) {
        return Some(2);
    }
    let server = text.starts_with(r"\\") && b.get(2).is_some_and(|b| b.is_ascii_alphanumeric());
    // Not the rest of a path whose folder is replaced already.
    if server && before != Some('>') {
        return Some(2);
    }
    ["/Users/", "/home/", "/root/", "/Volumes/", "/media/", "/mnt/"].iter().any(|home| text.starts_with(home)).then_some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_names_stay_out() {
        let hidden = Hidden {
            folders: [(r"C:\Users\Bo Li\AppData\Roaming\game", "<game data>"), (r"C:\Users\Bo Li", "<user folder>")].map(|(p, l)| (p.to_string(), l)).to_vec(),
            names: vec![("Bo Li".into(), "<user>"), ("PC-7".into(), "<computer>")],
        };
        for (text, want) in [
            ("nothing to hide: a/b.rs:12:3", "nothing to hide: a/b.rs:12:3"),
            (r"read C:\Users\Bo Li\AppData\Roaming\game\storage\a.json (os error 2)", r"read <game data>\storage\a.json (os error 2)"),
            (r#"read "c:/users/bo li\\x.json""#, r#"read "<user folder>\\x.json""#),
            (r"D:\Private Games\Echo\x.mesh: missing", r"<folder>\x.mesh: missing"),
            (r"D:\Games (new)\a b.txt and E:\c\d.txt", r"<folder>\a b.txt and <folder>\d.txt"),
            (r"\\?\D:\deep\er\x", r"\\?\<folder>\x"),
            (r"from \\server\share\x.bin", r"from <folder>\x.bin"),
            ("/home/bo/games/x.pak, https://example.com/a", "<folder>/x.pak, https://example.com/a"),
            ("saved by bo li on pc-7", "saved by <user> on <computer>"),
            ("Bo Lisa stays", "Bo Lisa stays"),
            (r"C:\Users\Bo Li2\x", r"<folder>\x"),
            ("Zoë • 日本 C:", "Zoë • 日本 C:"),
        ] {
            assert_eq!(hidden.clean(text), want, "{text}");
        }
    }
}
