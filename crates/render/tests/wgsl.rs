use naga::valid::{Capabilities, ValidationFlags, Validator};
#[path = "../src/shader_source.rs"]
mod shader_source;
/// Lines where `&&` stands beside `||`, or a single `&`, `|` or `^` beside a comparison
/// or one of those, without brackets. Browsers refuse such a shader, naga takes it.
fn mixed_operators(code: &str) -> Vec<usize> {
    const TYPES: [&str; 8] = ["array", "atomic", "bitcast", "mat", "ptr", "texture", "var", "vec"];
    // What stood at each level of brackets so far: `&&`, `||`, a comparison, a single one.
    let (mut found, mut levels) = (vec![], vec![[false; 4]]);
    let mut templates = 0;
    for (at, line) in code.lines().enumerate() {
        let line = line.split("//").next().unwrap();
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let (c, next) = (bytes[i], bytes.get(i + 1).copied().unwrap_or(b' '));
            let before = line[..i].trim_end();
            let word = before.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap();
            let kind = match c {
                b'<' if TYPES.iter().any(|t| word.starts_with(t)) => {
                    templates += 1;
                    None
                }
                b'>' if templates > 0 => {
                    templates -= 1;
                    None
                }
                b'&' if next == c => Some(0),
                b'|' if next == c => Some(1),
                b'<' | b'>' if before.ends_with('-') => None,
                b'<' | b'>' => Some(2),
                b'=' | b'!' if next == b'=' => Some(2),
                // Neither an address nor an assignment such as `a|=b`.
                b'&' | b'|' | b'^' if next != b'=' && before.ends_with(|c: char| c.is_alphanumeric() || ")]_".contains(c)) => Some(3),
                b'(' | b'[' => {
                    levels.push([false; 4]);
                    None
                }
                b')' | b']' => {
                    levels.pop();
                    None
                }
                b',' | b';' | b'{' | b'}' => {
                    *levels.last_mut().unwrap() = [false; 4];
                    None
                }
                _ => None,
            };
            if let Some(kind) = kind {
                let seen = levels.last_mut().unwrap();
                seen[kind] = true;
                let [and, or, compared, bits] = *seen;
                if (and && or || bits && (and || or || compared)) && found.last() != Some(&(at + 1)) {
                    found.push(at + 1);
                }
                i += usize::from(next == c || next == b'=');
            }
            i += 1;
        }
    }
    found
}
#[test]
fn validate_shaders() {
    assert_eq!(mixed_operators("if a||(b&&c){d=e&&f;}\nif a||b&&c{}\nf(a&&b,c||d);"), [2]);
    let bits = "f((a>b)&(c<d));\nf(a>b&c<d);\nif a&1u==0u{}\na|=1u<<b;let p=&q[i<<1u];\nvar<private> x:array<vec2<u32>,4>;x=y&z;";
    assert_eq!(mixed_operators(bits), [2, 3]);
    for file in std::fs::read_dir("src/shaders").unwrap() {
        let path = file.unwrap().path();
        let lines = mixed_operators(&std::fs::read_to_string(&path).unwrap());
        assert!(lines.is_empty(), "{}: brackets missing on lines {lines:?}", path.display());
    }
    let shader = |name: &str| std::fs::read_to_string(format!("src/shaders/{name}.wgsl")).unwrap();
    for file in [
        "visibility",
        "refinement",
        "vis_raster",
        "probes",
        "main",
        "screen",
        "survey",
    ] {
        let src = match file {
            "screen" => shader_source::image_formation(),
            _ => shader(file),
        };
        let code = shader_source::link(&src, matches!(file, "main" | "probes"));
        let module = naga::front::wgsl::parse_str(&code)
            .unwrap_or_else(|e| panic!("{file}\n{}", e.emit_to_string(&code)));
        let mut validator = Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES);
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{file}\n{}\n{e:?}", e.emit_to_string(&code)));
        println!(
            "{} entry points valid for {file}",
            module.entry_points.len()
        );
        if file == "screen" {
            let code_f16 = shader_source::link_with_f16(&src, false, true);
            let module_f16 = naga::front::wgsl::parse_str(&code_f16)
                .unwrap_or_else(|e| panic!("{file} (f16)\n{}", e.emit_to_string(&code_f16)));
            let mut validator_f16 =
                Validator::new(ValidationFlags::all(), Capabilities::SHADER_FLOAT16);
            validator_f16
                .validate(&module_f16)
                .unwrap_or_else(|e| panic!("{file} (f16)\n{}\n{e:?}", e.emit_to_string(&code_f16)));
            println!(
                "{} entry points valid for {file} (f16)",
                module_f16.entry_points.len()
            );
        }
    }
    // Depth copies between local shadow tiles stand alone, unlinked.
    let code = shader("local_blit");
    let module = naga::front::wgsl::parse_str(&code).unwrap_or_else(|e| panic!("local_blit\n{}", e.emit_to_string(&code)));
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .unwrap_or_else(|e| panic!("local_blit\n{}\n{e:?}", e.emit_to_string(&code)));
    // Compiled on its own, without the shared prelude.
    for standalone in ["relocate"] {
        let code = shader(standalone);
        let module = naga::front::wgsl::parse_str(&code).unwrap_or_else(|e| panic!("{standalone}\n{}", e.emit_to_string(&code)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{standalone}\n{}\n{e:?}", e.emit_to_string(&code)));
    }
}
