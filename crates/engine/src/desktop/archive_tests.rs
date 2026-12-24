use super::*;
use crate::desktop::{
    Os,
    tests::{X64, folder, program},
};

/// Text that compresses, longer than a block.
fn story(n: usize) -> Vec<u8> {
    let mut seed = 7u32;
    let words = ["lantern ", "road ", "bridge ", "rain ", "0.125, ", "{\"id\":", "\n"];
    let mut out = vec![];
    while out.len() < n {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        out.extend_from_slice(words[(seed >> 24) as usize % words.len()].as_bytes());
    }
    out
}
/// An export for a platform, with a name beyond ASCII.
fn game(root: &Path, os: Os, app: bool) -> PathBuf {
    let dir = root.join("dist").join(format!("{os:?}{app}"));
    let inside = if app { dir.join("quarry.app/Contents") } else { dir.clone() };
    let content = if app { inside.join("Resources/content") } else { dir.join("content") };
    let world = json!({"game":{"name":"Quarry","release":{"version":"1.2.0-beta.1"}},"scene":{"entities":[]}}).to_string();
    let (story, stream) = (story(BLOCK + 4321), vec![7u8; 300]);
    let mut files = serde_json::Map::new();
    for (name, bytes) in [("world.json", world.as_bytes()), ("orders.psbc", b"psbc"), ("scenery/Brücke.mesh", &story), ("audio/a.ogg", &stream), ("empty.bin", b"")] {
        write_at(&content.join(name), bytes);
        files.insert(name.into(), json!({"sha256":crate::pack::sha(bytes),"bytes":bytes.len()}));
    }
    // Stored as Brotli only.
    write_at(&content.join("scenery/far.mesh.br"), &stream);
    files.insert("scenery/far.mesh".into(), json!({"sha256":"of the unpacked file","bytes":9,"brotli":{"only":1,"sha256":crate::pack::sha(&stream),"bytes":stream.len()}}));
    write_at(&content.join("manifest.json"), json!({"kind":"local-native","project":"quarry","files":files}).to_string().as_bytes());
    write_at(&dir.join("THIRD-PARTY-NOTICES.txt"), b"notices");
    let mut mac = vec![0; 64];
    mac[..16].copy_from_slice(&[0xfeed_facfu32, 0x0100_000c, 0, 2].map(u32::to_le_bytes).concat());
    match os {
        Os::Windows => write_at(&dir.join("quarry.exe"), &program(X64, 2, false)),
        _ if app => write_at(&inside.join("MacOS/quarry"), &mac),
        _ => write_at(&dir.join("quarry"), &mac),
    }
    dir
}
fn write_at(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
fn names(zip: &Path) -> Vec<(String, u32)> {
    let mut zip = ZipArchive::new(File::open(zip).unwrap()).unwrap();
    (0..zip.len()).map(|i| zip.by_index(i).map(|f| (f.name().into(), f.unix_mode().unwrap() & 0o777)).unwrap()).collect()
}
#[test]
fn a_shader_compiler_that_nobody_cleared_is_named_again() {
    let root = folder();
    let dir = game(&root.0, Os::Windows, false);
    write_at(&dir.join("dxcompiler.dll"), &program(X64, 2, true));
    let out = write(&dir, None).unwrap();
    assert_eq!(out["warnings"], json!([NOT_CLEARED]));
}
#[test]
fn an_exported_game_becomes_the_same_zip_every_time() {
    let root = folder();
    let dir = game(&root.0, Os::Windows, false);
    let out = write(&dir, None).unwrap();
    let to = root.0.join("dist").join("quarry-1.2.0-beta.1-windows-x64.zip");
    assert_eq!(out["path"], json!(crate::project::canonical(&to).unwrap()));
    assert_eq!((&out["target"], &out["version"], &out["signed"], &out["files"]), (&json!("windows-x64"), &json!("1.2.0-beta.1"), &json!(false), &json!(9)));
    let first = fs::read(&to).unwrap();
    assert_eq!((out["bytes"].as_u64().unwrap(), out["sha256"].as_str().unwrap()), (first.len() as u64, &*crate::pack::sha(&first)));
    let order = ["THIRD-PARTY-NOTICES.txt", "content/audio/a.ogg", "content/empty.bin", "content/manifest.json", "content/orders.psbc", "content/scenery/Brücke.mesh", "content/scenery/far.mesh.br", "content/world.json", "quarry.exe"];
    assert_eq!(names(&to).into_iter().map(|(n, _)| n).collect::<Vec<_>>(), order.map(|n| format!("quarry/{n}")));

    // A copy has other dates and may have been made in another order.
    let again = root.0.join("again");
    for name in order.iter().rev() {
        write_at(&again.join(name), &fs::read(dir.join(name)).unwrap());
    }
    // A system's own files stay out.
    write_at(&again.join("content/Thumbs.db"), b"x");
    write_at(&again.join("._quarry.exe"), b"x");
    let second = write(&again, Some(&root.0.join("other/B.ZIP"))).unwrap();
    assert_eq!(fs::read(root.0.join("other/B.ZIP")).unwrap(), first);
    assert_eq!(second["skipped"], json!(["._quarry.exe", "content/Thumbs.db"]));
    assert!(out.get("warnings").is_none() && second.get("warnings").is_none());
    // The same on every system and processor. It may change with the zip or zlib-rs crate.
    assert_eq!(out["sha256"], "a8ef9b34b5da0b3a3a4d8b88781024a3648aa353364efd24e175a5832e0b0c2b");
}
#[test]
fn programs_for_a_mac_can_be_started_after_unpacking() {
    let root = folder();
    for (app, program) in [(false, "quarry/quarry"), (true, "quarry/quarry.app/Contents/MacOS/quarry")] {
        let out = write(&game(&root.0, Os::Macos, app), None).unwrap();
        assert_eq!((&out["target"], out.get("signed")), (&json!("macos-arm64"), None));
        for (name, mode) in names(Path::new(out["path"].as_str().unwrap())) {
            assert_eq!(mode, if name == program { 0o755 } else { 0o644 }, "{name}");
        }
    }
}
#[test]
fn a_zip_stays_until_a_whole_one_takes_its_place() {
    let root = folder();
    let dir = game(&root.0, Os::Windows, false);
    let to = root.0.join("quarry.zip");
    fs::write(&to, "the last release").unwrap();
    let refused = |why: &str| {
        let said = format!("{:#}", write(&dir, Some(&to)).unwrap_err());
        assert!(said.contains(why), "{said}");
        assert_eq!(fs::read(&to).unwrap(), b"the last release");
        let left: Vec<_> = fs::read_dir(&root.0).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
    };
    let change = |name: &str, bytes: Option<&[u8]>, why: &str| {
        let (path, old) = (dir.join(name), fs::read(dir.join(name)).ok());
        match bytes {
            Some(bytes) => write_at(&path, bytes),
            None => fs::remove_file(&path).unwrap(),
        }
        refused(why);
        match old {
            Some(old) => fs::write(&path, old).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
    };
    change("content/scenery/Brücke.mesh", Some(b"another bridge"), "content/scenery/Brücke.mesh differs from the exported game");
    change("content/scenery/far.mesh.br", None, "content/scenery/far.mesh.br is missing");
    change("content/notes.txt", Some(b"mine"), "content/notes.txt is not part of the game");
    change("quarry.exe", None, "the program of quarry is missing");
    change("quarry.exe", Some(b"MZ"), "quarry.exe is not a program");
    change("content/manifest.json", None, "holds no exported desktop game");
    change("con.txt", Some(b"x"), "Windows cannot hold");
    write(&dir, Some(&to)).unwrap();
    assert_eq!(names(&to).len(), 9);

    for (to, why) in [(dir.join("a.zip"), "cannot lie in the folder"), (root.0.join("a.7z"), "does not end in .zip")] {
        assert!(format!("{:#}", write(&dir, Some(&to)).unwrap_err()).contains(why));
    }
    assert!(!dir.join("a.zip").exists());
}
#[test]
fn a_damaged_zip_is_noticed() {
    let root = folder();
    let game = Game::open(&game(&root.0, Os::Windows, false)).unwrap();
    let (out, sums) = pack(std::io::Cursor::new(vec![]), &game, LARGE).unwrap();
    let whole = out.into_inner();
    check(std::io::Cursor::new(&whole), &game, &sums).unwrap();
    for at in [whole.len() / 3, whole.len() / 2, 60] {
        let mut bad = whole.clone();
        bad[at] ^= 0x10;
        assert!(check(std::io::Cursor::new(bad), &game, &sums).is_err(), "byte {at}");
    }
    assert!(check(std::io::Cursor::new(&whole[..whole.len() - 9]), &game, &sums).is_err());
    let mut other = sums.clone();
    other[2].1 = crate::pack::sha(b"x");
    assert!(check(std::io::Cursor::new(&whole), &game, &other).unwrap_err().to_string().contains("empty.bin has other bytes"));
}
/// Files of over 4 GB take the same way, from a lower limit.
#[test]
fn large_files_use_the_fields_for_them() {
    let root = folder();
    let game = Game::open(&game(&root.0, Os::Windows, false)).unwrap();
    let (out, sums) = pack(std::io::Cursor::new(vec![]), &game, 1).unwrap();
    let whole = out.into_inner();
    check(std::io::Cursor::new(&whole), &game, &sums).unwrap();
    // Header 1 in the extra fields, with two sizes of 8 bytes.
    let field = |bytes: u64| [&[1, 0, 16, 0][..], &bytes.to_le_bytes()].concat();
    let has = |field: &[u8]| whole.windows(field.len()).filter(|w| *w == field).count();
    assert!(has(&field(sums[5].0)) >= 1 && has(&field(300)) >= 2);
}
