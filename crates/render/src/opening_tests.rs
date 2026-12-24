//! What follows when a graphics backend fails while a game opens, and whether
//! the window answers meanwhile, on this computer's graphics card and without a
//! window that anybody sees.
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
    card_turn::take_for(&mut command);
    // `scripts/with-env` adds the folder with the compiler for other tests.
    if let Some(path) = std::env::var_os("PATH") {
        let rest = std::env::split_paths(&path).filter(|dir| !dir.join(DXC[0]).is_file());
        command.env("PATH", std::env::join_paths(rest).unwrap());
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
fn a_pipeline_that_fails_while_the_game_runs_brings_the_other_backend() {
    run("late", true, &[]);
}
#[test]
fn a_device_lost_while_shaders_compile_and_failed_contents_give_way() {
    run("in turn", true, &[]);
}
#[test]
fn a_window_answers_while_its_device_opens() {
    run("window on Vulkan", true, &[("WGPU_BACKEND", "vulkan")]);
    run("window on Dx12", true, &[("WGPU_BACKEND", "dx12")]);
    run("window without a third dimension", false, &[("WGPU_BACKEND", "dx12")]);
}
#[test]
fn a_window_keeps_its_loading_screen_while_the_next_backend_opens() {
    run("window, Dx12 after Vulkan", true, &[("PSYCHOENGINE_BACKEND_FAIL", "vulkan")]);
    run("minimized, Dx12 after Vulkan", true, &[("PSYCHOENGINE_BACKEND_FAIL", "vulkan")]);
    run("window on another desktop, Dx12 after Vulkan", true, &[("PSYCHOENGINE_BACKEND_FAIL", "vulkan")]);
    run("window, Vulkan after Dx12", true, &[("WGPU_BACKEND", "dx12"), ("PSYCHOENGINE_BACKEND_FAIL", "dx12")]);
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
        Ok("late") => late(),
        Ok("window on Vulkan") => opens_in_a_window(window::Hidden::new(), &["Vulkan"], true),
        Ok("window on Dx12") => opens_in_a_window(window::Hidden::new(), &["Dx12"], true),
        Ok("window, Dx12 after Vulkan") => opens_in_a_window(window::Hidden::new(), &["Vulkan", "Dx12"], true),
        Ok("minimized, Dx12 after Vulkan") => opens_in_a_window(window::Hidden::new(), &["Vulkan", "Dx12"], false),
        Ok("window on another desktop, Dx12 after Vulkan") => opens_in_a_window(window::Hidden::elsewhere(), &["Vulkan", "Dx12"], true),
        Ok("window, Vulkan after Dx12") => opens_in_a_window(window::Hidden::new(), &["Dx12", "Vulkan"], true),
        Ok("window without a third dimension") => {
            let window = window::Hidden::new();
            let connecting = planar::PlanarRenderer::open_beside(window.clone(), false, SIZE[0], SIZE[1]).unwrap();
            window.answers_until(|| connecting.ready());
            let renderer = connecting.adopt(200, 150).unwrap();
            assert_eq!([renderer.config.width, renderer.config.height], [200, 150]);
        }
        Ok(other) => panic!("no case {other}"),
    }
}

fn begin((game, manifest, base): &(Game, String, Vec<u8>)) -> Opening {
    let level = Level { base: base.clone(), coarse: None };
    Renderer::begin_headless(game, manifest, false, 128, 96, 1., false, None, Some(r#"{"tier":"auto"}"#.into()), None, level).unwrap()
}

fn opened(scene: &(Game, String, Vec<u8>)) -> Renderer {
    loop {
        let mut opening = begin(scene);
        let mut frames = 0;
        while !opening.ready() {
            frames += opening.draw(&scene.0, None).unwrap() as u32;
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(frames > 0, "nothing was drawn while the shaders compiled");
        if let Some(renderer) = opening.finish(&scene.0).unwrap() {
            break renderer;
        }
    }
}

/// A frame needs a pipeline that the game opened without, and the backend
/// cannot create it. The next one plays on, until a group that compiles behind
/// the game fails there. Once none is left, the message has every reason.
fn late() {
    let scene = test_scene();
    for backend in ["Vulkan", "Dx12"] {
        let mut renderer = opened(&scene);
        let device = serde_json::from_str::<Value>(&renderer.report()).unwrap()["device"].take();
        assert_eq!(device["backend"], backend, "{device}");
        assert!(renderer.draw(&scene.0, VIEW).unwrap());
        let reason = if backend == "Vulkan" {
            // A program without the entry points the pipelines name.
            renderer.program.surface.lighting = crate::pipeline_batch::module(&renderer.device, "empty", "const NOTHING=0u;".into());
            renderer.program.surface.kinds = Default::default();
            renderer.draw(&scene.0, VIEW).unwrap_err()
        } else {
            // The first tiles, and a material that does not compile.
            let layers = [art::material::Layer { slot: 0, id: "stone".into(), virtual_edge: Some(4096), ..Default::default() }];
            renderer.steady.materials = crate::materials::Materials::new(&renderer.device, &layers, false, &renderer.render_budgets).unwrap();
            renderer.rebind_kinds();
            renderer.exact = false;
            renderer.program.graph.spec = Some(
                serde_json::from_value(json!({
                    "version": 1, "budget": {"width": 512, "height": 512, "bytes": 16777216, "operationsPerPixel": 256},
                    "materials": [{"id": "broken", "terrain": true, "source": "let broken:u32=1.5;"}]
                }))
                .unwrap(),
            );
            let begun = Instant::now();
            loop {
                assert!(begun.elapsed().as_secs() < 240, "the failure went unnoticed");
                match renderer.draw(&scene.0, VIEW) {
                    Ok(_) => std::thread::sleep(Duration::from_millis(5)),
                    Err(reason) => break reason,
                }
            }
        };
        assert!(reason.starts_with(crate::GAVE_OUT) && !reason.contains("device_lost"), "{reason}");
    }
    let failed = crate::backend::failures();
    let names: Vec<_> = failed.as_array().unwrap().iter().map(|f| f["backend"].as_str().unwrap()).collect();
    assert_eq!(names, ["Vulkan", "Direct3D 12"], "{failed}");
}

/// Open as the desktop player does, with a frame of the loading screen now and
/// then. The game must end on `backend`, after `failed` did for `reason`.
fn plays(backend: &str, failed: &str, reason: &str) {
    let scene = test_scene();
    let mut renderer = opened(&scene);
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
    let adapter = |opening: &Opening| opening.screen.plan.context.device.adapter_info();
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
    vulkan.screen.plan.context.device.destroy();
    let _ = vulkan.screen.plan.context.device.poll(w::PollType::Poll);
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

const SIZE: [u32; 2] = [320, 240];

/// Open as the player does in a window, on each of `backends` in turn. All but
/// the last one fail. A window that is not `seen` draws nothing meanwhile.
fn opens_in_a_window(window: Arc<window::Hidden>, backends: &[&str], seen: bool) {
    let (game, manifest, base) = &test_scene();
    let begin = |before, last| {
        let brand = crate::Brand { icon: (2, 2, vec![200; 16]), name: "Bell Yard".into() };
        let level = Level { base: base.clone(), coarse: None };
        let options = Some(r#"{"tier":"auto"}"#.into());
        Renderer::begin_beside(window.clone(), game, manifest, false, SIZE[0], SIZE[1], 1., None, options, crate::Loading::Picture(brand, None), level, before, last).unwrap()
    };
    let mut before: Option<Box<Screen>> = None;
    for (turn, backend) in backends.iter().enumerate() {
        let since = before.as_ref().map(|screen| screen.since);
        let begun = Instant::now();
        let mut connecting = begin(before.take(), None);
        // The longest that the window's thread was kept meanwhile, and what it drew.
        let (mut kept, mut drawn, mut dark) = (begun.elapsed(), 0, window::display_is_off());
        window.answers_until(|| {
            let from = Instant::now();
            // Nothing takes the frames of a display that is off. A frame can then
            // wait up to a second for an image, and nobody sees the window.
            let off = window::display_is_off();
            dark |= off;
            drawn += (seen && !off && connecting.draw(game, None)) as u32;
            kept = kept.max(from.elapsed());
            connecting.ready()
        });
        let opened = begun.elapsed();
        if dark {
            eprintln!("{backend}: opened without the last backend's loading screen, since the display is off");
        } else {
            assert_eq!(drawn > 0, seen && turn > 0, "{drawn} frames of the last backend's loading screen");
        }
        let from = Instant::now();
        // The window can change its size while the device opens.
        let mut opening = connecting.adopt(300, 200, 1., None).unwrap();
        eprintln!("{backend}: opened in {opened:?}, with the window's thread kept for {kept:?} at most and {drawn} frames, taken over in {:?}", from.elapsed());
        // A frame of the loading screen keeps it for up to 60 ms, however long
        // the device takes.
        assert!(kept < (opened / 2).max(Duration::from_millis(100)), "{backend}: {kept:?} of {opened:?} on the window's thread");
        let context = &opening.screen.plan.context;
        assert_eq!(format!("{:?}", context.device.adapter_info().backend), *backend);
        assert_eq!([context.config.width, context.config.height], [300, 200]);
        assert_eq!(opening.screen.since, since.unwrap_or(opening.device_ready), "the picture began again");
        drawn = 0;
        while !opening.ready() {
            window.pump();
            drawn += (seen && opening.draw(game, None).unwrap()) as u32;
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(drawn > 0, seen, "{backend}: {drawn} frames while the shaders compiled");
        match opening.conclude(game).unwrap() {
            Ok(mut renderer) => {
                assert_eq!(turn + 1, backends.len());
                assert!(renderer.draw(game, VIEW).unwrap());
                // Another quality tier takes the window over, while the driver
                // still compiles for this one.
                let slow = Duration::from_secs(2);
                renderer.later = Some(later::Later::slow(&renderer.program, move || std::thread::sleep(slow)));
                let from = Instant::now();
                let last = renderer.leave();
                drop(renderer);
                let connecting = begin(None, Some(last));
                let kept = from.elapsed();
                window.answers_until(|| connecting.ready());
                eprintln!("{backend}: another renderer kept the window's thread for {kept:?} and opened in {:?}", from.elapsed());
                assert!(kept < slow / 2, "{backend}: the window's thread waited {kept:?} for the last renderer");
                assert!(from.elapsed() >= slow * 9 / 10, "{backend}: two renderers at once");
                let opening = connecting.adopt(300, 200, 1., None).unwrap();
                assert!(opening.finish(game).unwrap().unwrap().draw(game, VIEW).unwrap());
            }
            Err(screen) => before = Some(screen.expect("the screen was lost with the backend")),
        }
    }
    assert!(before.is_none(), "no backend was left");
}

/// A native window that nobody ever sees.
mod window {
    use super::*;
    use std::{ffi::c_void, sync::atomic::AtomicU32, thread::ThreadId};
    use w::rwh::*;
    use windows::{
        core::w,
        Win32::{
            Foundation::{HANDLE, HWND, LPARAM, WPARAM},
            Graphics::Dwm::{DWMWA_CLOAK, DWMWA_CLOAKED, DwmGetWindowAttribute, DwmSetWindowAttribute},
            System::{
                LibraryLoader::GetModuleHandleW,
                Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING, PowerSettingRegisterNotification},
            },
            UI::WindowsAndMessaging::*,
        },
    };

    pub struct Hidden {
        window: isize,
        thread: ThreadId,
    }
    impl HasWindowHandle for Hidden {
        /// winit does not give it out on another thread either.
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            if std::thread::current().id() != self.thread {
                return Err(HandleError::Unavailable);
            }
            let mut handle = Win32WindowHandle::new(self.window.try_into().unwrap());
            handle.hinstance = (unsafe { GetModuleHandleW(None) }.unwrap().0 as isize).try_into().ok();
            Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
        }
    }
    impl HasDisplayHandle for Hidden {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Ok(DisplayHandle::windows())
        }
    }
    /// Whether Windows has turned the display off, as it does after a while.
    pub fn display_is_off() -> bool {
        const DISPLAY: windows_core::GUID = windows_core::GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
        const UNKNOWN: u32 = u32::MAX;
        static STATE: AtomicU32 = AtomicU32::new(UNKNOWN);
        static ASKED: std::sync::Once = std::sync::Once::new();
        unsafe extern "system" fn changed(_: *const c_void, _: u32, setting: *const c_void) -> u32 {
            // Safety: Windows passes this structure for a setting that it reports.
            if let Some(setting) = unsafe { setting.cast::<POWERBROADCAST_SETTING>().as_ref() } {
                STATE.store(setting.Data[0].into(), Ordering::Release);
            }
            0
        }
        // Windows reports the state now and then each change, until the test ends.
        ASKED.call_once(|| {
            let mut to = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(changed), Context: std::ptr::null_mut() };
            let mut handle = std::ptr::null_mut();
            let asked = unsafe { PowerSettingRegisterNotification(&DISPLAY, DEVICE_NOTIFY_CALLBACK, HANDLE((&raw mut to).cast()), &mut handle) };
            assert_eq!(asked.0, 0, "the state of the display is unknown");
            let from = Instant::now();
            while STATE.load(Ordering::Acquire) == UNKNOWN && from.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(1));
            }
            eprintln!("the display is {}", ["off", "on", "dimmed"].get(STATE.load(Ordering::Acquire) as usize).unwrap_or(&"in an unknown state"));
        });
        STATE.load(Ordering::Acquire) == 0
    }
    impl Hidden {
        pub fn new() -> Arc<Self> {
            let [width, height] = SIZE.map(|v| v as i32);
            let window = unsafe { CreateWindowExW(Default::default(), w!("STATIC"), w!("opening test"), WS_POPUP, 0, 0, width, height, None, None, None, None) }.unwrap();
            Arc::new(Self { window: window.0 as isize, thread: std::thread::current().id() })
        }
        /// One that is open but cloaked, as Windows does with those of another
        /// virtual desktop. Nobody sees it, and it doesn't take the focus.
        pub fn elsewhere() -> Arc<Self> {
            let made = Self::new();
            let window = HWND(made.window as _);
            let (yes, mut cloaked) = (windows_core::BOOL::from(true), 0u32);
            unsafe {
                DwmSetWindowAttribute(window, DWMWA_CLOAK, (&raw const yes).cast(), 4).unwrap();
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4).unwrap();
                assert!(cloaked != 0 && IsWindowVisible(window).as_bool());
            }
            made
        }
        pub fn pump(&self) {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
        }
        /// Run the window until `done`, while another thread asks it for a sign
        /// of life as Windows does.
        pub fn answers_until(&self, mut done: impl FnMut() -> bool) {
            let (window, over) = (self.window, Arc::new(AtomicBool::new(false)));
            let stop = over.clone();
            let asks = std::thread::spawn(move || {
                let mut answers = 0;
                while !stop.load(Ordering::Acquire) {
                    let answer = unsafe { SendMessageTimeoutW(HWND(window as _), WM_NULL, WPARAM(0), LPARAM(0), SMTO_NORMAL, 1000, None) };
                    answers += (answer.0 != 0) as u32;
                    std::thread::sleep(Duration::from_millis(5));
                }
                answers
            });
            let begun = Instant::now();
            let (mut from, mut longest) = (begun, Duration::ZERO);
            while !done() {
                self.pump();
                longest = longest.max(from.elapsed());
                from = Instant::now();
                std::thread::sleep(Duration::from_millis(2));
            }
            let whole = begun.elapsed();
            over.store(true, Ordering::Release);
            // Its last question may still wait for an answer.
            while !asks.is_finished() {
                self.pump();
            }
            let answers = asks.join().unwrap();
            // A question takes up to 30 ms, so an opening that is over in a moment
            // leaves time for few. Nobody notices that a window was busy so briefly.
            assert!(answers > 3 || whole < Duration::from_millis(200), "the window answered {answers} times in {whole:?} and was once busy for {longest:?}");
        }
    }
}
