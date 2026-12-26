use super::{windows::*, *};
use std::cell::Cell;

pub(super) struct Folder(pub PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub(super) fn folder() -> Folder {
    thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });
    let n = NEXT.replace(NEXT.get() + 1);
    let path = std::env::temp_dir().join(format!("engine-desktop-{}-{:?}-{n}", std::process::id(), std::thread::current().id()));
    fs::create_dir_all(&path).unwrap();
    Folder(path)
}
/// A small Windows program: one section, room for more, no resources.
pub(super) fn program(machine: u16, subsystem: u16, dll: bool) -> Vec<u8> {
    let mut out = vec![0u8; 0x600];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"MZ");
    put(60, &0x80u32.to_le_bytes());
    put(0x80, b"PE\0\0");
    put(0x84, &machine.to_le_bytes());
    put(0x86, &1u16.to_le_bytes());
    put(0x94, &240u16.to_le_bytes());
    put(0x96, &(if dll { 0x2022u16 } else { 0x22 }).to_le_bytes());
    let optional = 0x98;
    put(optional, &0x20bu16.to_le_bytes());
    for (at, value) in [(32, 0x1000u32), (36, 0x200), (56, 0x2000), (60, 0x400), (64, 7), (108, 16)] {
        put(optional + at, &value.to_le_bytes());
    }
    put(optional + 68, &subsystem.to_le_bytes());
    let table = optional + 240;
    put(table, b".text");
    for (at, value) in [(8, 0x123u32), (12, 0x1000), (16, 0x200), (20, 0x400), (36, 0x6000_0020)] {
        put(table + at, &value.to_le_bytes());
    }
    put(0x400, b"code");
    out
}
/// One that runs the scripts of this engine.
fn fitting(subsystem: u16) -> Vec<u8> {
    [program(X64, subsystem, false).as_slice(), world::SCRIPT_MARK.as_bytes()].concat()
}
pub(super) const X64: u16 = 0x8664;
const WIN: Target = Target { os: Os::Windows, arm: false };

fn install(root: &Path, target: Target, bytes: &[u8]) -> PathBuf {
    let at = target.folder(root);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join(target.player()), bytes).unwrap();
    fs::write(at.join(pack::NATIVE_NOTICES), "notices").unwrap();
    receipt(&at, &json!({"schema":1,"target":target.to_string(),"version":VERSION,"sha256":pack::sha(bytes),"noticesSha256":pack::sha(b"notices")}));
    at
}
fn receipt(at: &Path, value: &Value) {
    fs::write(at.join("psychoengine-player.json"), value.to_string()).unwrap();
}
fn icon() -> image::RgbaImage {
    image::RgbaImage::from_fn(300, 300, |x, y| image::Rgba([x as u8, y as u8, 9, if x < 150 { 0 } else { 255 }]))
}

#[test]
fn targets_have_one_name_and_the_older_spelling_still_works() {
    assert_eq!(Target::parse(None).unwrap(), None);
    assert_eq!(Target::parse(Some("native")).unwrap(), None);
    for (text, name) in [("windows-x64", "windows-x64"), ("windows-x86_64", "windows-x64"), ("macos-aarch64", "macos-arm64"), ("linux-arm64", "linux-arm64")] {
        assert_eq!(Target::parse(Some(text)).unwrap().unwrap().to_string(), name);
    }
    for text in ["windows", "win-x64", "windows-x86", "", "web"] {
        assert!(Target::parse(Some(text)).unwrap_err().to_string().contains("windows-x64"), "{text}");
    }
    assert_eq!(WIN.executable("lantern-road"), "lantern-road.exe");
    assert_eq!(WIN.executable("aux"), "aux-game.exe");
    assert_eq!(WIN.executable("Com1.demo"), "Com1-game.demo.exe");
    assert_eq!(Target { os: Os::Macos, arm: true }.executable("aux"), "aux");
}
#[test]
fn a_player_is_known_by_its_header() {
    assert_eq!(identify(&program(X64, 2, false)), Some((WIN, false)));
    assert_eq!(identify(&program(X64, 2, true)), Some((WIN, true)));
    assert_eq!(identify(&program(0xaa64, 2, false)), Some((Target { os: Os::Windows, arm: true }, false)));
    assert_eq!(identify(&program(0x14c, 2, false)), None);
    assert_eq!(identify(&std::fs::read(std::env::current_exe().unwrap()).unwrap()), Some((Target::host(), false)));
    // Truncated and foreign files are refused, never read past their end.
    let whole = program(X64, 2, false);
    for end in 0..0x100 {
        identify(&whole[..end]);
    }
    let mut far = whole.clone();
    far[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(identify(&far), None);
    assert_eq!(identify(b"#!/bin/sh\necho psychoengine-player.exe"), None);
}
#[test]
fn only_a_matching_verified_player_is_packed() {
    let dir = folder();
    let root = &dir.0;
    let bytes = fitting(2);
    // An installation without scripts, then a checkout.
    let refused = |named: Option<PathBuf>| format!("{:#}", find_in(root, named, Some(WIN)).unwrap_err());
    assert!(refused(None).contains("no windows-x64 player") && refused(None).contains(VERSION));
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/native.sh"), "").unwrap();
    if Target::host().os == Os::Macos {
        assert!(refused(None).contains("./scripts/native.sh --target windows-x64)"), "{}", refused(None));
    }
    // One command that cmd, both PowerShells and Git Bash take as it is.
    if Target::host().os == Os::Windows {
        let script = root.join("scripts/native_player.py").display().to_string().replace('\\', "/");
        assert_eq!(Target::host().build(root), format!("Build it with: python -X utf8 -B \"{script}\""));
    }
    let linux = Target { os: Os::Linux, arm: !Target::host().arm };
    assert!(linux.build(root).contains(&format!("on a {linux} machine")));

    let at = install(root, WIN, &bytes);
    let player = find_in(root, None, Some(WIN)).unwrap();
    assert_eq!((player.target, &player.bytes, player.notices.as_slice()), (WIN, &bytes, b"notices".as_slice()));
    assert_eq!(player.warnings.len(), 1, "{:?}", player.warnings);
    let good: Value = serde_json::from_slice(&fs::read(at.join("psychoengine-player.json")).unwrap()).unwrap();
    for (key, value, reason) in [("target", "macos-arm64", "is not for a windows-x64"), ("version", "0.0.1", "from PsychoEngine 0.0.1"), ("sha256", "00", "differs from its build receipt"), ("noticesSha256", "00", "belongs to another build")] {
        let mut bad = good.clone();
        bad[key] = json!(value);
        receipt(&at, &bad);
        assert!(refused(None).contains(reason), "{}", refused(None));
    }
    fs::remove_file(at.join("psychoengine-player.json")).unwrap();
    assert!(refused(None).contains("no build receipt"));
    // The name says Windows on x64. The header decides.
    install(root, WIN, &program(0xaa64, 2, false));
    assert!(refused(None).contains("is a windows-arm64 program, not windows-x64"));
    install(root, WIN, &program(X64, 2, true));
    assert!(refused(None).contains("is not a windows-x64 program"));
    install(root, WIN, &fitting(3));
    assert!(refused(None).contains("console window"));

    // One that runs the modules of another version of the script engine, and one without any mark.
    let at = bytes.windows(world::SCRIPT_MARK.len()).position(|w| w == world::SCRIPT_MARK.as_bytes()).unwrap();
    for (change, says) in [(world::SCRIPT_MARK.len() - 1, "different versions"), (0, "before players named the scripts")] {
        let mut other = bytes.clone();
        other[at + change] ^= 1;
        install(root, WIN, &other);
        assert!(refused(None).contains(says) && refused(None).contains("scripts/build.sh"), "{}", refused(None));
    }

    // A named player answers for the platform it runs on, and only that one.
    install(root, WIN, &bytes);
    let named = root.join("mine");
    fs::rename(WIN.folder(root), &named).unwrap();
    let named = named.join(WIN.player());
    assert_eq!(find_in(root, Some(named.clone()), None).unwrap().target, WIN);
    assert_eq!(find_in(root, Some(named.clone()), Some(WIN)).unwrap().target, WIN);
    let other = find_in(root, Some(named), Some(linux)).unwrap_err().to_string();
    assert!(other.contains("ENGINE_NATIVE_PLAYER is a windows-x64 program"), "{other}");
}
#[test]
fn the_shader_compiler_travels_with_the_player() {
    let dir = folder();
    let bytes = fitting(2);
    let at = install(&dir.0, WIN, &bytes);
    fs::write(at.join("dxcompiler.dll"), program(0xaa64, 2, true)).unwrap();
    let find = || find_in(&dir.0, None, Some(WIN));
    assert!(find().unwrap_err().to_string().contains("not a windows-x64 library"));
    fs::remove_file(at.join("dxcompiler.dll")).unwrap();
    let warnings = find().unwrap().warnings;
    assert!(warnings.len() == 1 && warnings[0].contains("needs a Vulkan driver"), "{warnings:?}");
    // A copy that nobody reviewed ships with a warning.
    let library = program(X64, 2, true);
    fs::write(at.join("dxcompiler.dll"), &library).unwrap();
    let player = find().unwrap();
    assert!(player.warnings.len() == 1 && player.warnings[0].contains("not cleared"), "{:?}", player.warnings);
    assert_eq!(describe(&player.extras), json!({"dxcompiler.dll": pack::sha(&library)}));
}
#[test]
fn a_changed_source_is_reported() {
    let dir = folder();
    let at = install(&dir.0, WIN, &fitting(2));
    let stale = || find_in(&dir.0, None, Some(WIN)).unwrap().warnings.iter().any(|w| w.contains("source last changed"));
    assert!(!stale(), "an installation has no source to compare");
    fs::create_dir_all(dir.0.join("crates/desktop/src")).unwrap();
    fs::write(dir.0.join("crates/desktop/src/main.rs"), "one").unwrap();
    fs::write(dir.0.join("Cargo.lock"), "lock").unwrap();
    assert!(stale());
    let mut value: Value = serde_json::from_slice(&fs::read(at.join("psychoengine-player.json")).unwrap()).unwrap();
    value["sourceSha256"] = json!(source_digest(&dir.0).unwrap().unwrap());
    receipt(&at, &value);
    fs::create_dir_all(dir.0.join("crates/desktop/tests")).unwrap();
    fs::write(dir.0.join("crates/desktop/tests/more.rs"), "ignored").unwrap();
    assert!(!stale());
    fs::write(dir.0.join("crates/desktop/src/main.rs"), "two").unwrap();
    assert!(stale());

    // A preview that fails in such a player says so.
    let native = Target::host().folder(&dir.0);
    fs::create_dir_all(&native).unwrap();
    receipt(&native, &value);
    for player in [native.join("player"), native.join("authoring/player")] {
        assert!(outdated_in(&dir.0, &player).unwrap().contains(" in a PsychoEngine "));
    }
    assert_eq!(outdated_in(&dir.0, &dir.0.join("target/release/player")), None);
    value["sourceSha256"] = json!(source_digest(&dir.0).unwrap().unwrap());
    receipt(&native, &value);
    assert_eq!(outdated_in(&dir.0, &native.join("player")), None);
}
/// The player script writes this digest. Its own test pins the same value.
#[test]
fn the_source_digest_matches_the_build_script() {
    let dir = folder();
    for (name, text) in [("Cargo.lock", "lock\n"), ("crates/desktop/src/main.rs", "fn main() {}\n"), ("crates/render/src/a.wgsl", "a"), ("crates/render/src-b/a", "b"), ("crates/render/tests/t.rs", "no"), ("crates/render/.hidden", "no"), ("plugins/cloth/src/lib.rs", "c"), ("plugins/cloth/tests/t.rs", "no")] {
        let path = dir.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    assert_eq!(source_digest(&dir.0).unwrap().unwrap(), "d8ebb3530ecf3a8aeae00705e834a21d2dbdc4387876dd76c3ae88fb15d4fc7f");
}
#[test]
fn a_branded_program_keeps_its_code_and_gains_an_icon_and_a_version() {
    let plain = program(X64, 2, false);
    let image = icon();
    let brand = |name| branded(&plain, &Brand { name, executable: "road.exe", version: "1.2.3-rc.4", company: None, copyright: None, icon: &image }).unwrap();
    let out = brand("Lantern Road — 灯");
    assert_eq!(out, brand("Lantern Road — 灯"), "the same input gives the same bytes");
    assert_eq!(identify(&out), Some((WIN, false)));
    assert_eq!(subsystem(&out), Some(WINDOWED));
    assert_eq!(out[0x400..0x600], plain[0x400..0x600]);
    let optional = 0x98;
    let at = |k| u32_at(&out, k).unwrap();
    assert_eq!(u16_at(&out, 0x86), Some(2));
    let row = optional + 240 + 40;
    assert_eq!(&out[row..row + 8], b".rsrc\0\0\0");
    let (size, address, stored, from) = (at(row + 8), at(row + 12), at(row + 16), at(row + 20));
    assert_eq!((address, from), (0x2000, 0x600));
    assert_eq!(out.len() as u32, from + stored);
    assert_eq!((at(optional + 112 + 16), at(optional + 116 + 16)), (address, size));
    assert_eq!(at(optional + 56), (address + size).next_multiple_of(0x1000));
    assert_eq!(at(optional + 64), 0);

    // The file pads a section past the end of its page. Its address follows the size in memory.
    let mut padded = plain.clone();
    padded[optional + 240 + 8..][..4].copy_from_slice(&0xf80u32.to_le_bytes());
    padded[optional + 240 + 16..][..4].copy_from_slice(&0x1200u32.to_le_bytes());
    padded.resize(0x1600, 0);
    let next = branded(&padded, &Brand { name: "a", executable: "a.exe", version: "1", company: None, copyright: None, icon: &image }).unwrap();
    assert_eq!(u32_at(&next, row + 12), Some(0x2000));

    // Read it back as Windows does. Branding again replaces, and keeps the rest.
    let find = |data: &[u8], kind: u32, name: u32| resource(data, kind, name);
    let group = find(&out, 14, 1).unwrap();
    assert_eq!(group[..6], [0, 0, 1, 0, 9, 0]);
    for i in 0..9 {
        let row = &group[6 + 14 * i..20 + 14 * i];
        let image = find(&out, 3, u16_at(row, 12).unwrap() as u32).unwrap();
        assert_eq!(image.len() as u32, u32_at(row, 8).unwrap());
        assert_eq!(image.starts_with(b"\x89PNG"), i == 8);
    }
    // The left half is clear, in the alpha channel and in the mask.
    let small = find(&out, 3, 1).unwrap();
    assert_eq!((small.len(), small[40 + 3], small[40 + 15 * 4 + 3]), (40 + 16 * 16 * 4 + 16 * 4, 0, 255));
    assert_eq!(small[40 + 16 * 16 * 4..][..4], [0xff, 0, 0, 0]);
    let info = find(&out, 16, 1).unwrap();
    assert_eq!(u16_at(&info, 0).unwrap() as usize, info.len());
    assert_eq!((u32_at(&info, 40), u32_at(&info, 48), u32_at(&info, 52)), (Some(0xfeef_04bd), Some(0x1_0002), Some(0x3_0000)));
    let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>();
    for text in ["Lantern Road — 灯", "road.exe", "1.2.3-rc.4", "040904B0"] {
        let text = wide(text);
        assert!(info.windows(text.len()).any(|w| w == text));
    }
    let again = branded(&out, &Brand { name: "Other", executable: "o.exe", version: "1", company: Some("Two Lamps & Co."), copyright: Some("© 2026 Two Lamps"), icon: &image }).unwrap();
    let said = find(&again, 16, 1).unwrap();
    for (text, new) in [("CompanyName", true), ("Two Lamps & Co.", true), ("LegalCopyright", true), ("© 2026 Two Lamps", true), ("FileDescription", false)] {
        let text = wide(text);
        assert!(said.windows(text.len()).any(|w| w == text));
        // Nothing stands for a detail the game does not give.
        assert_ne!(info.windows(text.len()).any(|w| w == text), new);
    }
    assert_eq!(find(&again, 14, 1).unwrap(), group);
    assert_eq!((&again[row..row + 8], &again[row + 40..row + 48]), (&b".oldrsrc"[..], &b".rsrc\0\0\0"[..]));
    // Every program asks for the same heap. A manifest that the player brings stays as it is.
    let manifest = find(&out, 24, 1).unwrap();
    let heap = b">SegmentHeap<";
    assert!(manifest.starts_with(b"<?xml") && manifest.windows(heap.len()).any(|w| w == heap));
    assert_eq!(find(&again, 24, 1).unwrap(), manifest);
    let mut other = out.clone();
    let at = out.windows(heap.len()).position(|w| w == heap).unwrap();
    other[at + 1..at + 8].copy_from_slice(b"Another");
    let kept = find(&branded(&other, &Brand { name: "a", executable: "a.exe", version: "1", company: None, copyright: None, icon: &image }).unwrap(), 24, 1).unwrap();
    assert!(kept.len() == manifest.len() && kept.windows(13).any(|w| w == b">AnotherHeap<"));
    assert_ne!(find(&again, 16, 1).unwrap(), info);
}
#[test]
fn a_clear_margin_does_not_darken_the_edge_of_an_icon() {
    // White above, and below it the black that a clear pixel usually holds.
    let half = image::RgbaImage::from_fn(96, 96, |_, y| image::Rgba(if y < 45 { [255; 4] } else { [0; 4] }));
    for side in [16, 40, 256] {
        let small = pack::scaled(&half, side);
        assert!(small.pixels().any(|p| p[3] > 0 && p[3] < 255), "{side}");
        assert!(small.pixels().all(|p| p[3] < 8 || p[0] > 250), "{side}");
        assert_eq!((small.get_pixel(0, 0)[3], small.get_pixel(0, side - 1)[3]), (255, 0));
    }
}
#[test]
fn a_program_that_cannot_take_resources_is_refused() {
    let image = icon();
    let brand = Brand { name: "a", executable: "a.exe", version: "1", company: None, copyright: None, icon: &image };
    let mut signed = program(X64, 2, false);
    signed[0x98 + 112 + 32] = 1;
    assert!(branded(&signed, &brand).unwrap_err().to_string().contains("signed"));
    let mut full = program(X64, 2, false);
    full[0x98 + 240 + 40] = 1;
    assert!(branded(&full, &brand).unwrap_err().to_string().contains("no room"));
    assert!(branded(&program(X64, 2, false)[..0x100], &brand).is_err());
}
/// The loader's walk: type, name, then the first language.
fn resource(data: &[u8], kind: u32, name: u32) -> Option<Vec<u8>> {
    let optional = u32_at(data, 60)? as usize + 24;
    let table = optional + u16_at(data, optional - 4)? as usize;
    let map = |address: u32| {
        (0..u16_at(data, optional - 18)? as usize).find_map(|i| {
            let at = table + 40 * i;
            let inside = address.checked_sub(u32_at(data, at + 12)?).filter(|o| *o < u32_at(data, at + 8).unwrap())?;
            Some((u32_at(data, at + 20)? + inside) as usize)
        })
    };
    let base = map(u32_at(data, optional + 112 + 16)?)?;
    let step = |at: usize, id: Option<u32>| {
        let count = u16_at(data, at + 12)? as usize + u16_at(data, at + 14)? as usize;
        (0..count).find(|i| id.is_none_or(|id| u32_at(data, at + 16 + 8 * i) == Some(id))).and_then(|i| u32_at(data, at + 20 + 8 * i))
    };
    let folder = |to: u32| base + (to & 0x7fff_ffff) as usize;
    let language = step(folder(step(folder(step(base, Some(kind))?), Some(name))?), None)?;
    let entry = base + language as usize;
    let from = map(u32_at(data, entry)?)?;
    Some(data[from..from + u32_at(data, entry + 4)? as usize].to_vec())
}
#[test]
fn windows_file_names_are_checked_before_a_game_ships() {
    let check = |names: &[&str]| check_names(names.iter().copied()).map_err(|e| e.to_string());
    check(&["world.json", "scenery/hall.mesh", "audio/console.wav", "levels/com/a", "a/.b"]).unwrap();
    for (names, reason) in [
        (&["audio/con.wav"][..], "device name"),
        (&["levels/LPT1/a.mesh"], "device name"),
        (&["audio/end."], "dot or space"),
        (&["audio/a:b.wav"], "not allowed"),
        (&["audio/Bell.wav", "audio/bell.wav"], "apart"),
    ] {
        assert!(check(names).unwrap_err().contains(reason), "{names:?}");
    }
    assert!(check(&[&"a".repeat(181)]).unwrap_err().contains("180"));
}

#[test]
fn local_player_discovery_honors_override_and_fallback_order() {
    let dir = folder();
    let root = &dir.0;
    let host = Target::host();
    let bin = host.player();

    let override_file = root.join("custom-player");
    let native_env = root.join("env-native-player");
    let native_dir_bin = host.folder(root).join(bin);
    let exe_dir = root.join("bin");
    let exe_path = exe_dir.join("pe");
    let beside_pe = exe_dir.join(bin);
    let release_bin = root.join("target/release").join(bin);
    let debug_bin = root.join("target/debug").join(bin);

    // Nothing present -> actionable error.
    let err = local_in(root, Some(&exe_path), None, None).unwrap_err().to_string();
    assert!(err.contains("missing native player"), "{err}");

    // Nonexistent PSYCHOENGINE_PLAYER_BIN falls through to discovery.
    fs::create_dir_all(debug_bin.parent().unwrap()).unwrap();
    fs::write(&debug_bin, b"debug").unwrap();
    assert_eq!(
        local_in(root, Some(&exe_path), Some(root.join("missing")), None).unwrap(),
        debug_bin
    );

    // target/release beats target/debug.
    fs::create_dir_all(release_bin.parent().unwrap()).unwrap();
    fs::write(&release_bin, b"release").unwrap();
    assert_eq!(local_in(root, Some(&exe_path), None, None).unwrap(), release_bin);

    // Beside pe beats target/{release,debug}.
    fs::create_dir_all(&exe_dir).unwrap();
    fs::write(&beside_pe, b"beside").unwrap();
    assert_eq!(local_in(root, Some(&exe_path), None, None).unwrap(), beside_pe);

    // target/native beats beside pe.
    fs::create_dir_all(native_dir_bin.parent().unwrap()).unwrap();
    fs::write(&native_dir_bin, b"native").unwrap();
    assert_eq!(local_in(root, Some(&exe_path), None, None).unwrap(), native_dir_bin);

    // ENGINE_NATIVE_PLAYER beats target/native.
    fs::write(&native_env, b"env").unwrap();
    assert_eq!(
        local_in(root, Some(&exe_path), None, Some(native_env.clone())).unwrap(),
        native_env
    );

    // The authoring player beats ENGINE_NATIVE_PLAYER, which names one to ship.
    let authoring = root.join("target/native/authoring").join(native_dir_bin.file_name().unwrap());
    fs::create_dir_all(authoring.parent().unwrap()).unwrap();
    fs::write(&authoring, b"authoring").unwrap();
    assert_eq!(local_in(root, Some(&exe_path), None, Some(native_env.clone())).unwrap(), authoring);

    // PSYCHOENGINE_PLAYER_BIN (when existing file) takes highest precedence.
    fs::write(&override_file, b"override").unwrap();
    assert_eq!(
        local_in(root, Some(&exe_path), Some(override_file.clone()), Some(native_env)).unwrap(),
        override_file
    );
}

#[test]
fn only_an_authoring_player_has_its_tools_and_no_game_ships_with_it() {
    // The text to search for is still in the shader.
    assert!(Authoring::of(include_bytes!("../../../render/src/shaders/path_trace.wgsl")).tracer);
    let root = folder();
    let mut bytes = fitting(windows::WINDOWED);
    let at = install(&root.0, WIN, &bytes);
    assert!(find_in(&root.0, None, Some(WIN)).is_ok());
    let player = at.join(WIN.player());
    let refused = tracer_in(&root.0, Ok(player.clone())).unwrap_err().to_string();
    assert!(refused.contains("has no path tracer") && refused.contains("scripts/native"), "{refused}");

    let refused = tool_in(&root.0, Ok(player.clone()), "kiln").unwrap_err().to_string();
    assert!(refused.contains("kiln runs in the authoring player") && refused.contains("scripts/native"), "{refused}");

    let plain = bytes.clone();
    bytes.extend_from_slice(b"// pe-authoring-only: kiln\nfn main() {}");
    install(&root.0, WIN, &bytes);
    assert_eq!(tool_in(&root.0, Ok(player.clone()), "kiln").unwrap(), (player.clone(), pack::sha(&bytes)));
    assert!(tool_in(&root.0, Ok(player.clone()), "kil").is_err());
    let refused = find_in(&root.0, None, Some(WIN)).unwrap_err().to_string();
    assert!(refused.contains("the authoring tool kiln"), "{refused}");

    bytes = plain;
    bytes.extend_from_slice(TRACER);
    install(&root.0, WIN, &bytes);
    assert_eq!(tracer_in(&root.0, Ok(player.clone())).unwrap(), (player, pack::sha(&bytes)));
    let refused = find_in(&root.0, None, Some(WIN)).unwrap_err().to_string();
    assert!(refused.contains("authoring player"), "{refused}");
    // One of another version traces no game, and its tools still start.
    let old = [program(X64, windows::WINDOWED, false).as_slice(), TRACER, b"// pe-authoring-only: kiln\n"].concat();
    let player = install(&root.0, WIN, &old).join(WIN.player());
    let refused = tracer_in(&root.0, Ok(player.clone())).unwrap_err().to_string();
    assert!(refused.contains("before players named the scripts") && refused.contains("scripts/build.sh"), "{refused}");
    assert!(tool_in(&root.0, Ok(player), "kiln").is_ok());

    let empty = folder();
    let missing = tracer_in(&empty.0, local_in(&empty.0, None, None, None)).unwrap_err();
    assert!(format!("{missing:#}").contains("never in the browser: missing native player"), "{missing:#}");
}

#[test]
fn an_export_says_when_windows_will_not_start_it() {
    let warnings = |target: &str, length: usize, before: Value| {
        let mut export = json!({"target": target, "executable": "ü".repeat(length), "warnings": before});
        check_place(&mut export);
        export["warnings"].as_array().map_or(0, Vec::len)
    };
    assert_eq!(warnings("windows-x64", 259, Value::Null), 0);
    assert_eq!(warnings("windows-x64", 260, Value::Null), 1);
    assert_eq!(warnings("windows-x64", 260, json!(["another"])), 2);
    assert_eq!(warnings("linux-x64", 300, Value::Null), 0);
}
