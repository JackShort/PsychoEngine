# Windows and Linux: what was built and what to check

Everything this week ran only on a Mac (Apple M3 Max, Metal) and in Chromium's WebGPU on that Mac. This page records what was done for Windows and Linux from that Mac, and what a person must check on a real machine.

**"Compiles" and "ran" are different claims.** "Type-checks" means the Rust compiler accepted the code for the target. "Built and linked" means it also produced an executable with every symbol resolved. Neither starts a window, a GPU driver, an audio device or a controller. The cross-built binaries have not run, and nothing has run on Linux. An MSVC build has run on one Windows PC, described next.

## Results from a Windows PC

Windows 11, Core i9-13950HX, RTX 4090 Laptop GPU, Rust 1.99.1 with MSVC 14.44, on 2026-12-21 and 22. The engine, the web player and the desktop player were built there with `scripts/build.sh` and `scripts/native.sh`.

| Check | Result |
| --- | --- |
| Workspace Rust tests, the clippy step of `scripts/check.sh`, the Node and Python unit suites | Passed. |
| `verify/`: format, clippy and its property and model tests | Passed. |
| Every script in `tests/manifest.json` | Passed, except those [listed below](#not-run-on-windows). |
| `tests/e2e/desktop_player.py --browser` | Passed: export, parity with the headless runner and Chrome, window, scripted keyboard, mouse and controller, saves, icons, sound. |
| `tests/e2e/live-play-edit.test.mjs` | Passed. It had failed while a debug view still compiled its shaders inside one frame. They now compile off the frame. |
| Preview worker | Its tests now run on named pipes too: access for the current user only, cancelling, closing and the idle limit. They showed that a client that left at once, as a session does when it ends, locked every later one out for up to three minutes. Two captures at the same moment could also start a second worker. A capture that came while an idle worker was giving back its scene got no answer. All are fixed. |
| Killed export | An export was killed while it cooked, with a second one cooking beside it. The next export removed the folder that the killed one had left in the temp folder and kept the other. |
| Window modes | Windowed, borderless and exclusive fullscreen, 540p, 720p and native output, TSR, FXAA and no anti-aliasing, and a changed key all took effect, and all came back on the next start. |
| Clipboard | Its unit tests pass. The player calls Windows itself and starts no helper program, so there is none to stop. |
| Sound | A streamed FLAC track and a streamed ADPCM bed played together on the sound device. The dumped mix holds both tones. |
| `pe fork` | The whole cycle works: an edited renderer was built, compared, pinned, run and rolled back. A fork had left out the engine's icon, so `build` had failed on every system. |
| Plugins | First-party plugins (`plugins/*`) are compiled Rust workspace crates tested via `cargo test --workspace` (see [PLUGINS.md](../PLUGINS.md)). |
| Backend chosen | Vulkan, with BC7, half precision and hardware ray queries in use. |
| `tests/e2e/desktop_backends.py` | Passed: an export plays on Direct3D 12 and on Vulkan with nothing added by hand, each gives way to the other when it fails, and the player stops with every reason when none is left. Each launch is scripted. |
| Direct3D 12 with the `dxcompiler.dll` of the export | Rendered correctly, with half precision and ray queries. |
| Direct3D 12 without it | A 3D game goes to Vulkan at once and says why. |
| Frame rate in a small scene | 60 frames per second on a 60 Hz display, with about 4.5 ms of GPU time. |

**First start.** The NVIDIA driver compiles the shaders the first time each executable runs. The seven lighting pipelines took 32 of 36 seconds when built one after another. Building those seven at the same time brought the first start from about 40 seconds to about 20. The player now compiles all its startup pipelines together on every system. The window shows the game's loading screen meanwhile. The first frame now waits only for the pipelines the opening world draws with, and the others compile behind the game: Echo's took 11 to 16 seconds. Later starts took under 3. Chrome compiles the same shaders with its own compiler. Echo's first load fell from about 55 seconds to about 13. [Shader compilation at startup](profiling.md#shader-compilation-at-startup) has the parts.

**Vulkan and Direct3D 12.** The same small battle game on both, at 1920 × 1080 with the scale fixed, on 2026-12-22. Launches alternated between the two while other builds ran on the PC, so the times are upper bounds.

| | Vulkan | Direct3D 12 |
| --- | --- | --- |
| First launch, to the first frame | 16 to 20 s | 25 to 34 s |
| Later launches | 1.3 to 2.9 s | 1.9 to 3.0 s |
| Startup pipelines in a later launch | 0.2 to 0.4 s | 0.5 to 0.8 s |
| GPU time of a frame, last series of three | 3.6 to 5.2 ms | 3.3 ms |

The card changes its clock with the load, so GPU times differ between launches more than between backends. In one early series Direct3D 12 took 11 to 19 ms, nearly all of it more in the forward pass. It did not happen again in more than a dozen further launches, and the cause is not known. Direct3D 12 starts slower the first time because DXC compiles each shader before the driver does. Before the player [kept DXC's output](native-player.md#direct3d-12-and-its-shader-compiler), every launch paid for that, about 28 seconds. These times are with DXC 1.6 from the Windows SDK. A newer release has not been tried.

**Stack.** Windows gives a program's main thread 1 MiB of stack, where a Mac gives 8 MiB. The player overflowed it before opening its menu. Every Windows build of the engine and player now asks for 8 MiB, and the build scripts refuse a finished file with less ([cross-building](cross-build.md)). The player cross-built with Zig asks for 8 MiB too, read from its header.

**Background work.** A Windows child process inherits its parent's output pipe. A program that captured the output of `build.create` therefore waited until the build ended. The engine now keeps its output from its workers, and `crates/pe/tests/background_job.rs` checks it. Live sessions (`pe play`, `runtime.open`) gave Chrome 30 seconds to show the first frame, which the shader compile above exceeds. They now allow 150. With other builds running on the PC, one cold start passed that too.

**Laptop and display.** A menu on a 60 Hz display uses 0.14 of a core, and used 0.7 to 1.9 before the player slept between frames. A minimized game pauses and uses 0.02. Leaving exclusive fullscreen for another window minimizes the game, and returning restores it. A display scale of 125% is honored. The player recovers from a graphics device that is lost, twice in a row, and reopens a sound device that is lost. Both losses were made inside the player, by a step of its test script.

**Display off.** Windows then composes the desktop only about 33 times a second. A Vulkan window follows it and shows 31 ms per frame, while Direct3D 12 keeps its own rate, 8.3 ms in the same scene. So check that the display is on before reading frame intervals.

**Small files.** Windows scans each new file, so writing one costs several times what it does on a Mac. A streamed world of 4,096 cells exports 8,300 files. The build, the export and its checks share them among eight threads. That took the build of such a world from 124 to 50 s, with every file the same.

### Not run on Windows

* `browser.mjs`, the banner stage of `clustered_geometry.py`, the crowd plugin's banner check and the cloth plugin's ensemble check play games whose assets are private, such as Four Banners.
* `distribution.py` needs published release archives.
* The `tear/` workspace needs its Git dependency, two crates and npm packages that are not in the main lock files.
* One GPU and one display were present. So the choice of the discrete GPU on a hybrid laptop, and moving between displays of different scales, were not tried. Nor were real sleep and resume, unplugged sound devices, HDR output, a physical controller, and AMD and Intel GPUs.

**Changed since.** On 2026-12-22 the player became a windowed program on Windows, for MSVC and cross-built players alike: it opens no console, writes to the terminal that started it, and shows a failure to start in a message box. The export now writes the game's icon and name into the `.exe`. All of this has now run on Windows, as the next part says.

### Exported games

`tests/e2e/desktop_windows.py` ran on 2026-12-22 on the same PC, Windows 11 Home 10.0.26300 with an RTX 4090 Laptop GPU and driver 621.47. The games were exported and their player was built on this PC. `--target windows-x64` and the default gave the same program. `lantern-road`, an example that has since been removed, stands for one of them below. The test now exports `tests/fixtures/bell-yard`, a small game whose files are all in the repository.

| Check | Result |
| --- | --- |
| Console window | None opened, from Explorer or from any shell. |
| Text and exit codes | `--version` and an error reached cmd, PowerShell 7.5, Windows PowerShell and Git Bash, on a console, captured and in a file. |
| Missing `content` | The message box named both folders, also when Explorer started the game. A `--script` or `--route` run and a run without a screen ended with exit code 1 and no box. |
| Icon | All nine sizes from 16 to 256 pixels, for the seal and for `--icon`. The window has it too. |
| Details | The name, also `Nächtliche Straße 灯`, the version and the file name. Task Manager reads the same field. |
| First start, no shaders cached | 15 to 19 s on Vulkan and 19 to 37 s on Direct3D 12, with builds running beside it. The window answered within 2.8 s. Held to two processor cores it took 29 s and 44 s, and answered within 3.3 s. Windows calls a window unresponsive after 5 s. One start is an exception, described below. |
| Loading screen | Up within 4 s and until the scene, in a game that has one. |
| Game without a loading screen | Never a white window. Black at first, then the icon, the name and the filling line, from 0.7 s after the window first answered until the scene. |
| Without `dxcompiler.dll` | The game went from Direct3D 12 to Vulkan and said why. |
| Route `walk` of `lantern-road` | `pass`, with the digest of `dev.route`. |
| Names and paths | A project called `aux`, a folder with spaces, `&` and non-ASCII letters, a program path of 248 characters with content at 268, and an export to a path of 397. |
| Export while the old game runs | Refused in the same folder and made in another. The game went on. |
| Refusals, by `tests/e2e/windows_export.py` | Wrong bytes, version and platform, and a missing receipt. |

Since then the graphics device opens on a thread of its own. The longest time that the window of `bell-yard` did not answer, on 2026-12-22 on the same PC, with shaders cached unless noted:

| Start | Before | Since |
| --- | --- | --- |
| Vulkan | 2.2 to 3.3 s | 0.2 s |
| Vulkan, with every core kept busy | 7.8 s | 1.2 s |
| Direct3D 12 | 1.5 s without cached shaders | 0.2 s |
| A game without a third dimension, on Vulkan | 1.4 s | 0.2 s |
| Vulkan fails and Direct3D 12 takes over | 2.6 s, then 1.2 s | 0.1 s, then 0.6 s |
| Direct3D 12 fails and Vulkan takes over | 1.8 s, then 1.4 s | 0.5 s, then 0.9 s, with builds running beside it |

Most of it was the driver: 0.1 to 0.7 s for the instance, 0.7 to 2.0 s for the adapter and 0.2 to 0.5 s for the device. What is left on the window's thread is reading the game's files, 0.2 s for the swapchain on Vulkan, and the first frames of the scene.

One Direct3D 12 start of `lantern-road` took 82 s and did not answer for 15.9 s, while other programs kept the processor and the graphics card busy. The test then asked Windows only after the window had answered, so it missed whether Windows called it unresponsive. It now asks during the silence, and fails if so. Fourteen more starts did not repeat it, and the cause is not known.

The run found these faults, which are fixed:

- A player built on Windows needed `vcruntime140.dll`, which Windows does not include. A PC without the Visual C++ package could not have started the game. The runtime is now inside the program.
- `game.exe --version > out.txt` in cmd wrote to the console and left the file empty.
- In Git Bash on a Windows console, error messages were lost.
- Without a screen, the message box waited for a click that nobody could give.
- The message box showed folders as `\\?\C:\...`.
- `scripts/native.sh` could not replace a player or a shader compiler that was in use.
- A game's icon with clear edges had a dark line along them. This was the same on a Mac.

A game built on a Mac has still not started on Windows. Only a copy of one can show that Windows loads the program that Zig linked, that it plays on both backends, how long its Direct3D 12 starts take without the player's shader cache, and that its digests equal the Mac's.

## Windows games exported from a Mac

`pe export --target windows-x64` packs a game with a player cross-built on the Mac ([how](native-player.md#export-for-windows-from-a-mac)). **None of these has started on Windows.** This Mac has no Wine, so nothing below ran the program. [Games exported on a PC](#exported-games) have.

| Read on the Mac on 2026-12-22, by `tests/e2e/windows_export.py` | Result |
| --- | --- |
| Program | x64 PE32+, windowed subsystem, 8 MiB stack, high-entropy ASLR, dynamic base and NX |
| Imports | System DLLs only: the `api-ms-win-crt` set, which Windows 10 and 11 include, and the same DLLs as [the earlier build](#results-from-the-mac) plus `api-ms-win-core-synch` |
| Sections | Adjacent and in order, as the loader requires. The player's own are unchanged by the export. |
| Icon and version details | Read back through the resource tree: nine sizes from 16 to 256 pixels, the game's name and the engine's version |
| Content | Byte-identical to the Mac export of the same build. Every file matches its manifest. |
| Two exports of one build | The same bytes |
| Two player builds, the second after deleting its compiled files | The same bytes, in the same folder on the same Mac |

These checks do not prove that Windows accepts the program, that Explorer draws the icon, or that a frame appears.

## Results from the Mac

Built with Rust 1.99.1 and Zig 0.17.1 through `scripts/cross_build.py` ([cross-building](cross-build.md)), at commit 2c82705 with this week's merged work.

| Target | Engine CLI | Desktop player |
| --- | --- | --- |
| Windows x64, `x86_64-pc-windows-gnu` | Built and linked. PE32+, 67,396,096 bytes. Not run. | Built and linked. PE32+, 29,910,016 bytes, high-entropy ASLR, dynamic base and NX. It imports only system DLLs: the `api-ms-win-crt` set, kernel32, user32, gdi32, dwmapi, ole32, combase, oleaut32, shell32, setupapi, uxtheme, imm32, ntdll and bcryptprimitives. Not run. |
| Linux x64, `x86_64-unknown-linux-musl` | Built and linked. Static ELF, 66,074,864 bytes. Not run. | Type-checks, with the ALSA and udev library lookups stubbed. Not linked: the player loads the system's ALSA, udev, X11 and Wayland libraries, which a static musl build cannot take. Build it on Linux against glibc. |

Two link fixes made the Windows player link. rustc passes a DLL's export list as `-Wl,<file>.def`, and the `windows` and `winapi` crates name their import libraries with `-l`. The Zig wrapper now passes both as files. No Rust code needed changing for either target.

**Shader translation.** wgpu translates WGSL at run time: to HLSL on Direct3D 12 and to SPIR-V on Vulkan. `crates/render/tests/backend_translation.rs` runs that translation on any host. It covers every module the renderer builds, the half-precision and ray-query forms, and Standard's forward pass with detail layers and virtual tiles. It writes HLSL at shader models 5.1 (FXC) and 6.0 (DXC) and SPIR-V 1.0, after resolving `override` constants as wgpu does. All 320 translations succeeded. The drivers' own compilers, FXC, DXC and the Vulkan driver, did not run.

**Validation.** The native device requests only timestamp queries, half precision, one block-compression format and ray queries, with wgpu's default limits. wgpu checks every other resource against the WebGPU core rules on every backend. So formats, bindings and limits that pass on Metal also pass validation on Direct3D 12 and Vulkan. A driver can still behave differently.

## How the player chooses on Windows and Linux

Read from the code. On Windows the backend, block compression and ray queries matched it:

* **Backend.** The player enables Vulkan, Metal and Direct3D 12, with no OpenGL. wgpu lists Vulkan adapters first, and its sort by device type keeps that order. With both drivers installed, Windows gets Vulkan. Direct3D 12 is used without a Vulkan driver, when Vulkan fails, or with `WGPU_BACKEND=dx12`. If the first backend cannot open its device or compile the shaders, the player [tries the other](native-player.md#graphics-backends). Linux without a Vulkan driver has no adapter, and the player cannot start.
* **Direct3D 12 shaders.** They need Microsoft's DXC, which [the export carries](native-player.md#direct3d-12-and-its-shader-compiler). FXC, the compiler in Windows, does not work for a 3D game. In a test of 72 shader entry points on this PC, FXC rejected three composition shaders (`contact_half`, `compose_lit` and `compose`) and had not finished the four surface shaders after 100 seconds each. The probe shader `update_probes` had not finished either, once its rejected statement was rewritten. So the player does not try FXC there.
* **SDR surface.** `Bgra8Unorm`, or `Rgba8Unorm`, as on the Mac. The present pass encodes sRGB itself.
* **HDR surface.** Direct3D 12 and most Vulkan drivers offer `Rgba16Float` only in linear extended sRGB (scRGB). There the player writes linear values. On Windows it scales them by the desktop's SDR white level over 80 nits, because scRGB 1.0 is 80 nits there. The report gives `colorSpace: "extended-srgb-linear"` and the scale as `surfaceWhite`. On this Mac the same path ran with `PSYCHOENGINE_HDR_ENCODING=linear` ([HDR output](hdr-output.md)).
* **Display range and headroom.** wgpu reads them from DXGI on Windows, on both backends. On Linux it reports neither. So `auto` gives SDR there, and `hdr` assumes a headroom of 3.
* **Ray queries.** They are requested where the adapter offers wgpu's experimental feature, except [on a Mac](mesh-tracing.md#ray-queries-on-a-mac). On Vulkan that needs `VK_KHR_ray_query` and acceleration structures. On Direct3D 12 it needs shader model 6.5, so DXC. If device creation, the probe pipeline or an acceleration-structure build fails with them requested, the renderer falls back to the software walk and says why in `device.rayQueryPath`. `PSYCHOENGINE_RAY_QUERY=off` selects the walk from the start.
* **Block compression.** BC7 where the device offers BC, which every desktop GPU does. Otherwise ASTC 4×4, then ETC2, then RGBA8. The tile cache and arrays take whichever was chosen. Tiles are 136 texels, a multiple of the 4-texel block. The BC7 cache is 42 × 42 slots, 5,712 texels on a side, inside the default 8,192 limit.
* **Shadow atlases** use only WebGPU core formats, the same on every backend.

## NVIDIA event 153 on the Windows PC

On this PC a GPU test sometimes fails for no reason of its own: its picture reads back black, or a buffer is lost (`BufferAsyncError`). At the same second Windows logs event 153 of `nvlddmkm`, "Error occurred on GPUID: 100".

* **Seen.** Seven errors on 2026-12-22, and each matched one failed GPU test of the `player` suite. The driver was 621.47 on an RTX 4090 Laptop GPU with Windows 11 build 26300. Four more that day were not matched to a test. Older entries go back to 22 December 2025, before this work.
* **When.** Every time, a game player ran on Vulkan next to a `player` test suite. It also happened with builds of `main`. No player reported a lost device. Eleven suites without errors either ran alone or overlapped a Vulkan player only in part. Suites next to Direct3D 12 players had none, but those were fewer runs, so that is a hint and not proof.
* **Not the cause.** No single test, no resize of a memory pool and no camera movement is needed. One failing test draws only 240 × 96 pixels.
* **Not known.** Whether the driver or our use of Vulkan is at fault. Vulkan's validation layers are not installed on this PC, so nothing has checked that use. wgpu's own validation reports nothing.

When a GPU test fails at random, compare its time with the log:

```powershell
Get-WinEvent -FilterHashtable @{LogName='System'; ProviderName='nvlddmkm'} -MaxEvents 10 | Format-List TimeCreated, Id, Message
```

If an entry has the same second, run the test again without a player beside it before looking for a bug. To find the cause, run a suite next to a Vulkan player with the Vulkan SDK's validation layers, or with another driver version.

## A game exported on a Mac

About ten minutes on a Windows 10 or 11 PC. `tests/e2e/desktop_windows.py` does steps 1 to 8 by itself, except playing: [run it with `WINDOWS_GAME`](native-player.md#checking-parity) on the copied folder. On the Mac:

```sh
./scripts/native.sh && ./scripts/native.sh --target windows-x64
./pe export tests/fixtures/bell-yard --target windows-x64 --output dist/windows
```

Copy `tests/fixtures/bell-yard/dist/windows` to the PC, to a folder such as `C:\Games\bell-yard`.

1. In Explorer, `bell-yard.exe` has the PsychoEngine seal as its icon, at small and large sizes. Properties, Details gives the name Bell Yard.
2. Double-click it. A SmartScreen warning is expected, because the file is unsigned. A game window opens and **no console window** does. The first start can take 20 to 40 seconds. Until the scene appears, the window is black, never white, and after about two seconds shows the game's icon, its name and a line that fills. Windows should not call the window unresponsive.
3. Play with the keyboard. Check the picture and the sound, then close the window. Start it again: it opens in about a second.
4. In Task Manager the process is called Bell Yard.
5. In Command Prompt, in that folder: `start /wait bell-yard.exe --version` prints the engine version in the same window. `bell-yard.exe --version > out.txt` writes it to the file and not to the window.
6. Rename `content` to `content2` and double-click the program. A message box says "No game content found" and lists the folders it looked in. Rename it back.
7. In PowerShell, start it on Direct3D 12: `$env:WGPU_BACKEND="dx12"; .\bell-yard.exe`. Without `dxcompiler.dll` it should go to Vulkan and still play. With the DLL in the export (see [Direct3D 12](native-player.md#direct3d-12-and-its-shader-compiler)) it should play on Direct3D 12.
8. Copy a route from `tests/fixtures/bell-yard/routes` beside the program and run `start /wait bell-yard.exe --route ring.json --report report.json`, with that file's name. In `report.json`, `verdict` is `pass` and `digest` equals `status.digest` from `./pe dev.route tests/fixtures/bell-yard --route ring` on the Mac. This shows that the cross-built simulation is exact.
9. Export a game with its own icon (`--icon assets/icon.png`) and check the icon in Explorer and the taskbar.

Record the result here with the Windows version and GPU.

## Custom materials: WebGPU smoke check and Windows D3D12 DXIL benchmark

Custom opaque and masked Masters (`Program::Plain`, including first-person viewmodels) render through the decoupled thin G-buffer (`custom_gbuf.wgsl`) + unified `custom_resolve` lighting pass ([Custom programmable materials](custom-materials.md#pipeline-architecture-thin-g-buffer--compile-telemetry)). First-person viewmodels reuse `Targets.custom_gbuf` after `Pass::Compose` (0 extra VRAM, `forwardPipelines == 0` for `Program::Plain` viewmodels), while `Translucent`, `Deep`/`Living`, and terrain ground custom masters stay on lazy forward pipelines.

### Mac-side checks (Chromium WebGPU & `windows-x64` cross-check)

- **Browser WebGPU E2E smoke test (`wasm32`):** `tests/fixtures/custom-materials.psy` + `tests/e2e/custom-materials.mjs` verify deferred opaque, masked cutout, animated WPO (`vertex`), true `unlit`, and translucent custom materials across both `standard` and `compact` profiles in Chromium WebGPU:

  ```sh
  python3 scripts/author.py tests/fixtures/custom-materials.psy --out target/custom-materials --browser
  node tests/e2e/custom-materials.mjs target/custom-materials
  ```

  On a Mac this exercises Chromium's WebGPU/Metal backend, on Windows WebGPU/D3D12. On Windows the second command looks for Playwright's own browser. `CHROMIUM` points it at another one, such as the `chrome.exe` in the engine's browser cache.

  It passed on Windows on 2026-12-22, in a hidden Chromium 151 on the PC below, at commit `29ed45e7`. Both profiles draw four deferred Masters and one translucent one with 13 pipelines and no page error. The page reports only `BrowserWebGpu`, so that it was Direct3D 12 follows from Chromium's default and was not read back. Some of the readings:

  | Reading | `standard` | `compact` |
  | --- | --- | --- |
  | Masked panel, distance between solid and cut-out colour (over 0.4) | 1.70 | 1.66 |
  | Displaced panel, change of its upper band in 0.5 s | 0.91 | 0.89 |
  | Bump map, spread of the normals (over 0.015) | 0.71 | 0.71 |

- **Windows compile verification of `dxil_cache.rs` from macOS:** Type-checks the `desktop` player and Windows-only `crates/render/src/dxil_cache.rs` against `x86_64-pc-windows-gnu` without linking or running on Windows:

  ```sh
  python3 -B scripts/cross_build.py --target windows-x64 --package desktop \
    --output target/windows-x64/psychoengine-player.exe --check --bootstrap
  ```

  As above, a passing `--check` proves only that `dxil_cache.rs` compiles for Windows; it does **not** run DXC or Direct3D 12 on macOS.

### Windows Direct3D 12 DXIL cold-vs-warm benchmark

Ran on 2026-12-22 at commit `29ed45e7` on Windows 11 Home 10.0.26300 with an RTX 4090 Laptop GPU, driver 621.47 and `dxcompiler.dll` 1.6.2112.16. The test program was unoptimized. Other builds kept the processor 77 to 100% busy most of the time, so the cold times scatter. In milliseconds:

| Compiled Masters (pipelines) | Cache off | Empty folder | Same folder, new process |
| --- | --- | --- | --- |
| 1 (1) | 1986, 1242 | 740, 1250 | 215, 222 |
| 5 (13) | 15810, 13773 | 8181, 13434 | 1660, 1806 |
| 10 (30) | 15635, 16973 | 10132, 14738 | 2944, 2874 |
| 10: per Master | 1564, 1697 | 1013, 1474 | 294, 287 |
| 10: per pipeline | 521, 566 | 338, 491 | 98, 96 |
| One edited Master of 10 (5) | 1046, 1506 | 800, 1213 | 215, 218 |

The first number of each pair comes from one program file for all three runs. In the second round each cold run had a new file name, because the graphics driver keeps results of its own by program. Materials that are unchanged in the same process took 1 to 5 ms in every run.

The counters of another pair of runs: with an empty folder 0 hits, 151 misses and 87 s of DXC time over all threads. With the filled folder 144 hits, 0 misses and 0.6 s of reading. `unsignedSkipped` was 0 in both. The counters of an exported game were not read.

To repeat it, use a PC with the MSVC toolchain and `dxcompiler.dll` (version 1.6+, plus `dxil.dll` for versions before 1.8.2505) on `PATH` or beside the test program. `scripts/native.sh` puts both into `target/native`. Do not set `WGPU_DX12_COMPILER`, which bypasses `dxil_cache.rs`.

`crates/desktop/build.rs` exports `DxcCreateInstance` for MSVC builds of the desktop player, so that `dxil_cache.rs` intercepts wgpu's DXC calls. The test program of `render` needs the same linker option. Pass it with `cargo rustc`, which gives it to that program alone. In `RUSTFLAGS` it also reaches the build scripts, which then fail to link with `LNK2001: unresolved external symbol DxcCreateInstance`.

```powershell
cargo rustc --locked -p render --lib --profile test -- -C link-arg=/EXPORT:DxcCreateInstance
$test = (Get-ChildItem target/debug/deps/render-*.exe | Sort-Object LastWriteTime)[-1].FullName
$env:PATH = "$PWD\target\native;$env:PATH"
$env:WGPU_BACKEND = "dx12"
$env:RUST_MIN_STACK = "8388608" # As in .cargo/config.toml, which only cargo reads.

# 1. Without the cache.
$env:PSYCHOENGINE_SHADER_CACHE = "off"
& $test measure_per_master_pipeline_compile_time --nocapture

# 2. Into an empty folder. Leave %LOCALAPPDATA%\PsychoEngine\shader-cache alone: it belongs to the games on this PC.
$env:PSYCHOENGINE_SHADER_CACHE = "$PWD\target\shader-cache-trial"
& $test measure_per_master_pipeline_compile_time --nocapture

# 3. Again, in a new process that finds the shaders there.
& $test measure_per_master_pipeline_compile_time --nocapture
```

Record the Windows version, GPU, DXC version, the `Cold` lines and the last line, which has the cache's counters. `unsignedSkipped` must be 0, and the third run must have hits and no misses.

## Checks for a person with the machine

Each check names what to look at. "Report" means `metrics.graphics` in a desktop `inspect`, or `renderer.report()`.

### Both platforms

1. Build the player on the machine: `scripts/native.sh` on Linux, with the ALSA and udev development packages installed. On Windows, use the linked `x86_64-pc-windows-gnu` build from the Mac or an MSVC build. Export a game with `export.native` and start it.
2. `metrics.graphics.device`: `backend`, `name`, `bc7Enabled`, `f16Enabled`, `rayQueries` and `textureCompression`. Note which backend was chosen.
3. Run the desktop parity check (`route.play --runner desktop`, in [checking parity](native-player.md#checking-parity)) and `tests/e2e/virtual_texturing.py --desktop` with the machine's player. Compare their figures with the Mac figures in [the desktop player](native-player.md) and [virtual texturing](virtual-texturing.md).
4. Start with `PSYCHOENGINE_RAY_QUERY=off`, then without it, on a GPU that offers ray queries. Compare `metrics.graphics.meshTracing` and the frame time. Read `device.rayQueryPath` for the path in use, its state and the reason. If ray queries could not be used, the player should still start and report the walk.
5. Watch stderr for wgpu validation errors. The player prints uncaptured device errors there.

### Windows

6. With Windows HDR off: `--output auto` gives `sdr` and the reason `the display reports a standard range`.
7. With Windows HDR on: `--output auto` gives `hdr`, `colorSpace` `extended-srgb-linear`, and `surfaceWhite` equal to the SDR content brightness setting in nits over 80. Put the game's menu beside a Notepad window. Its white must match Notepad's white, not be brighter or dimmer. Move the SDR content brightness slider: within half a second `surfaceWhite` follows and the menu still matches.
8. `headroom` against the display's peak over its SDR white. A highlight test, such as the output-switch fixture's white boxes, should brighten above the menu's white without clipping early.
9. `--output hdr` with Windows HDR off. On the PC above Vulkan offered no extended format, so the player stayed in SDR and gave that as the reason. On Direct3D 12, which may offer scRGB there, record what the picture does.
10. Run `tests/e2e/desktop_backends.py`, on an AMD and an Intel GPU too. It plays an export on Direct3D 12 and Vulkan, and without `dxcompiler.dll`. Its report has the start-up times, `rayQueries` and half precision for each. Then start an export by double-click with `PSYCHOENGINE_BACKEND_FAIL=vulkan,dx12` set for the user. A message box must give the reasons.
11. The controller rumble, the audio device and the icons in [the desktop player](native-player.md).

### Linux

12. On X11 and on Wayland, start the player and check the window, keyboard, mouse, sound through ALSA and controller hot-plugging through udev.
13. `--output auto` gives `sdr` with the reason `the display's range is unknown`. That is expected.
14. On a compositor with HDR enabled (KDE Plasma 6 or GNOME with HDR on), `--output hdr`. Record whether the surface offers `extended-srgb-linear` and how the picture looks. The headroom is assumed to be 3.
15. On a GPU without BC, such as Arm Mali or Raspberry Pi: `textureCompression` and the virtual-texture `format` give `astc-4x4-unorm` or `etc2-rgba8unorm`. Tiles stream, and the decode time per tile is recorded.
