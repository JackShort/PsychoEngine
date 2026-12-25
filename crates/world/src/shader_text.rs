//! Shaders without their comments, for the players that ship.

/// Whether `t` goes on with `word` at `i`.
const fn goes_on(t: &[u8], i: usize, word: &[u8]) -> bool {
    let mut k = 0;
    while k < word.len() {
        if i + k >= t.len() || t[i + k] != word[k] {
            return false;
        }
        k += 1;
    }
    true
}
/// A shader without its line comments and the spaces before them, and how long it then is.
/// Every line keeps its number, for the messages of a compiler. The other kind of comment
/// marks a place where the renderer puts code. Two line comments mean something as well:
/// `// oe:` repeats lines, and `// pe-authoring-only:` names a tool that no game ships with.
pub const fn bare<const N: usize>(text: &str) -> ([u8; N], usize) {
    let t = text.as_bytes();
    let (mut out, mut n, mut i, mut deep) = ([0; N], 0, 0, 0);
    while i < t.len() {
        let (opens, closes) = (goes_on(t, i, b"/*"), deep > 0 && goes_on(t, i, b"*/"));
        if opens || closes {
            deep = if opens { deep + 1 } else { deep - 1 };
            out[n] = t[i];
            n += 1;
            i += 1;
        } else if deep == 0 && goes_on(t, i, b"//") && !goes_on(t, i, b"// oe:") && !goes_on(t, i, b"// pe-authoring-only:") {
            while n > 0 && out[n - 1] == b' ' {
                n -= 1;
            }
            while i < t.len() && t[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        out[n] = t[i];
        n += 1;
        i += 1;
    }
    (out, n)
}
#[doc(hidden)]
pub const fn cut<const N: usize>(text: &[u8]) -> [u8; N] {
    let (mut out, mut i) = ([0; N], 0);
    while i < N {
        out[i] = text[i];
        i += 1;
    }
    out
}
#[doc(hidden)]
pub const fn read(text: &[u8]) -> &str {
    match std::str::from_utf8(text) {
        Ok(text) => text,
        Err(_) => panic!("a shader is no longer text without its comments"),
    }
}
/// The text of a shader file, as `include_str!` gives it, or of several, each on lines of its
/// own. A release build leaves the comments out, which are a sixth of all shaders in the
/// download of a game.
#[cfg(debug_assertions)]
#[macro_export]
macro_rules! wgsl {
    ($file:literal $(, $more:literal)* $(,)?) => {
        concat!(include_str!($file) $(, "\n", include_str!($more))*)
    };
}
#[cfg(not(debug_assertions))]
#[macro_export]
macro_rules! wgsl {
    ($file:literal $(, $more:literal)* $(,)?) => {{
        const WHOLE: &str = concat!(include_str!($file) $(, "\n", include_str!($more))*);
        #[allow(long_running_const_eval)]
        const ALL: ([u8; WHOLE.len()], usize) = $crate::shader_text::bare(WHOLE);
        #[allow(long_running_const_eval)]
        const CUT: [u8; ALL.1] = $crate::shader_text::cut(&ALL.0);
        #[allow(long_running_const_eval)]
        const TEXT: &str = $crate::shader_text::read(&CUT);
        TEXT
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shader_goes_without_its_comments() {
        let bare = |text| {
            let (out, n) = bare::<200>(text);
            read(&out[..n]).to_owned()
        };
        assert_eq!(bare("// Größe\nlet a=1.;  // one\n   // two // three\n\nlet b=a/2.;"), "\nlet a=1.;\n\n\nlet b=a/2.;");
        // Marks for the renderer stay, also right before a product.
        assert_eq!(bare("let c=a/*OE_SHARE*/*b; // c\n/*OE_A // not a comment */ // d"), "let c=a/*OE_SHARE*/*b;\n/*OE_A // not a comment */");
        assert_eq!(bare("// oe:repeat 4 i\nx+=1.; // x\n// oe:end\n// pe-authoring-only: kiln"), "// oe:repeat 4 i\nx+=1.;\n// oe:end\n// pe-authoring-only: kiln");
    }
}
