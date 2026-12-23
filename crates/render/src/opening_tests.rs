//! What follows when a graphics backend fails while a game opens, on this
//! computer's graphics card and without a window.
//!
//! A program remembers the backends that failed, so each case runs in a
//! process of its own: this test program again, beside the shader compiler of
//! Direct3D 12 or without it.
use super::{headless_tests::test_scene, *};
use std::{path::Path, process::Command, time::Instant};

const CASE: &str = "PSYCHOENGINE_OPENING_CASE";
const DXC: [&str; 2] = ["dxcompiler.dll", "dxil.dll"];
const VIEW: &str = r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#;

/// Run one case. Without `compiler`, Direct3D 12 has none. Returns whether it
/// could run: `scripts/native.sh` puts the compiler into `target/native`.
fn run(case: &str, compiler: bool, env: &[(&str, &str)]) -> bool {
    // One at a time. Each keeps every core busy with its shaders.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native");
    if compiler && !from.join(DXC[0]).is_file() {
        eprintln!("{case} did not run: scripts/native.sh has not put {} into target/native", DXC[0]);
        return false;
    }
    let folder = std::env::temp_dir().join(format!("psychoengine-opening-{}-{case}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (this, program) = (std::env::current_exe().unwrap(), folder.join("opening.exe"));
    std::fs::hard_link(&this, &program).or_else(|_| std::fs::copy(&this, &program).map(drop)).unwrap();
    for name in DXC.iter().filter(|name| compiler && from.join(name).is_file()) {
        std::fs::copy(from.join(name), folder.join(name)).unwrap();
    }
    let mut command = Command::new(&program);
    for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("WGPU_") || name.starts_with("PSYCHOENGINE_")) {
        command.env_remove(name);
    }
    let test = format!("{}::the_case", module_path!().split_once("::").unwrap().1);
    let done = command
        .args([&test, "--exact", "--nocapture"])
        .current_dir(&folder)
        .env(CASE, case)
        .env("PSYCHOENGINE_SHADER_CACHE", folder.join("shaders"))
        .envs(env.iter().copied())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    let said = [done.stdout, done.stderr].map(|text| String::from_utf8_lossy(&text).into_owned()).join("\n");
    assert!(done.status.success() && said.contains("1 passed"), "{case}: {}\n{said}", done.status);
    true
}

#[test]
fn each_backend_takes_over_when_the_others_shaders_fail() {
    run("dx12 after Vulkan", true, &[("PSYCHOENGINE_BACKEND_FAIL", "vulkan")]);
    run("vulkan after Dx12", true, &[("WGPU_BACKEND", "dx12"), ("PSYCHOENGINE_BACKEND_FAIL", "dx12")]);
}
#[test]
fn vulkan_takes_over_when_direct3d_12_has_no_shader_compiler() {
    run("vulkan without a compiler", false, &[("WGPU_BACKEND", "dx12")]);
}
#[test]
fn a_device_lost_while_shaders_compile_and_failed_contents_give_way() {
    run("in turn", true, &[]);
}

/// Not a test of its own: `run` starts it in another process.
#[test]
fn the_case() {
    match std::env::var(CASE).as_deref() {
        Err(_) => {}
        Ok("dx12 after Vulkan") => plays("Dx12", "Vulkan", "broken on purpose"),
        Ok("vulkan after Dx12") => plays("Vulkan", "Direct3D 12", "broken on purpose"),
        Ok("vulkan without a compiler") => plays("Vulkan", "Direct3D 12", "dxcompiler.dll is not beside the player"),
        Ok("in turn") => in_turn(),
        Ok(other) => panic!("no case {other}"),
    }
}

fn begin((game, manifest, base): &(Game, String, Vec<u8>)) -> Opening {
    let level = Level { base: base.clone(), coarse: None };
    Renderer::begin_headless(game, manifest, false, 128, 96, 1., false, None, Some(r#"{"tier":"auto"}"#.into()), None, level).unwrap()
}

/// Open as the desktop player does, with a frame of the loading screen now and
/// then. The game must end on `backend`, after `failed` did for `reason`.
fn plays(backend: &str, failed: &str, reason: &str) {
    let scene = test_scene();
    let mut renderer = loop {
        let mut opening = begin(&scene);
        let mut frames = 0;
        while !opening.ready() {
            frames += opening.draw(&scene.0, None).unwrap() as u32;
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(frames > 0, "nothing was drawn while the shaders compiled");
        if let Some(renderer) = opening.finish(&scene.0).unwrap() {
            break renderer;
        }
    };
    let device = serde_json::from_str::<Value>(&renderer.report()).unwrap()["device"].take();
    assert_eq!(device["backend"], backend);
    assert_eq!(device["failedBackends"].as_array().unwrap().len(), 1, "{device}");
    assert_eq!(device["failedBackends"][0]["backend"], failed);
    assert!(device["failedBackends"][0]["reason"].as_str().unwrap().contains(reason), "{device}");
    renderer.request_capture();
    assert!(renderer.draw(&scene.0, VIEW).unwrap());
    let image = renderer.take_capture().unwrap().unwrap();
    assert!(image.rgba.chunks_exact(4).any(|p| p[..3] != image.rgba[..3]), "an empty picture");

    // Lost while it plays. What fails after that must not hide the reason: the
    // player opens the game again only after a lost device.
    renderer.device.destroy();
    let _ = renderer.device.poll(w::PollType::Poll);
    let dead = upload(&renderer.device, "after the loss", w::BufferUsages::UNIFORM, &[0u32; 4]);
    let _ = renderer.device.create_bind_group(&w::BindGroupDescriptor {
        label: None,
        layout: &renderer.device.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: None, entries: &[] }),
        entries: &[w::BindGroupEntry { binding: 0, resource: dead.as_entire_binding() }],
    });
    let reason = renderer.draw(&scene.0, VIEW).unwrap_err();
    assert!(reason.contains("device_lost"), "{reason}");
}

/// Vulkan loses its device, Direct3D 12 cannot create the level's contents,
/// and Windows' own software renderer is next. There the level itself is bad,
/// which no other backend would change.
fn in_turn() {
    let scene = test_scene();
    let adapter = |opening: &Opening| opening.plan.context.device.adapter_info();
    let fails = |backend| Job::start("contents", move || Err(Failure { reason: "no contents".into(), backend })).unwrap();
    let ends = |opening: Opening| {
        // The compiles still running are left behind.
        let begun = Instant::now();
        while !opening.ready() {
            assert!(begun.elapsed().as_secs() < 10, "the failure went unnoticed");
            std::thread::sleep(Duration::from_millis(2));
        }
        opening.finish(&scene.0).map(|renderer| renderer.is_some())
    };

    let mut vulkan = begin(&scene);
    assert_eq!(adapter(&vulkan).backend, w::Backend::Vulkan);
    // After a minute the window's title says what the game waits for.
    assert!(!vulkan.slow());
    vulkan.device_ready -= SLOW;
    assert!(vulkan.slow());
    assert!(!vulkan.programs.thread.is_finished(), "the shaders were ready before the device was lost");
    vulkan.plan.context.device.destroy();
    let _ = vulkan.plan.context.device.poll(w::PollType::Poll);
    // In a shipped player a panic on any thread ends the program.
    let contents = std::mem::replace(&mut vulkan.contents, fails(true));
    assert!(contents.thread.join().is_ok(), "creating the contents on a lost device panicked");
    assert_eq!(ends(vulkan), Ok(false));

    let mut dx12 = begin(&scene);
    assert_eq!(adapter(&dx12).backend, w::Backend::Dx12);
    dx12.contents = fails(true);
    let (card, tier) = (adapter(&dx12).name, dx12.tier_name());
    assert_eq!(ends(dx12), Ok(false));

    let mut software = begin(&scene);
    assert_eq!(adapter(&software).device_type, w::DeviceType::Cpu);
    assert_ne!(adapter(&software).name, card);
    eprintln!("{card} plays as {tier}, {} as {}", adapter(&software).name, software.tier_name());
    software.contents = fails(false);
    assert_eq!(ends(software), Err("no contents".into()));

    let failed = crate::backend::failures();
    let failed: Vec<_> = failed.as_array().unwrap().iter().map(|f| [&f["backend"], &f["reason"]].map(|v| v.as_str().unwrap())).collect();
    assert_eq!(failed.iter().map(|f| f[0]).collect::<Vec<_>>(), ["Vulkan", "Direct3D 12"]);
    assert!(failed[0][1].starts_with("device_lost") && failed[1][1] == "no contents", "{failed:?}");
}
