# Windows and Linux: what was built and what to check

Everything this week ran only on a Mac (Apple M3 Max, Metal) and in Chromium's WebGPU on that Mac. This page records what was done for Windows and Linux from that Mac, and what a person must check on a real machine.

**"Compiles" and "ran" are different claims.** "Type-checks" means the Rust compiler accepted the code for the target. "Built and linked" means it also produced an executable with every symbol resolved. Neither starts a window, a GPU driver, an audio device or a controller. The cross-built binaries have not run, and nothing has run on Linux. An MSVC build has run on one Windows PC, described next.

## Results from a Windows PC

Windows 11, Core i9-13950HX, RTX 4090 Laptop GPU, Rust 1.99.1 with MSVC 14.44, on 2026-12-21. The engine, the web player and the desktop player were built there with `scripts/build.sh` and `scripts/native.sh`.

| Check | Result |
| --- | --- |
| Workspace Rust tests | Passed. |
| `tests/e2e/reference.py`, `agent.py --socket --browser`, `sdk.py --native`, Echo with `--browser` | Passed. |
| `tests/e2e/desktop_player.py --browser` | Passed: export, parity with the headless runner and Chrome, window, scripted keyboard, mouse and controller, saves, icons, sound. |
| `tests/e2e/live-play-edit.test.mjs` | **One of two tests fails.** The first switch to a debug view compiles the lighting shader again inside one frame, and the page draws nothing for longer than an observation waits. `pe play --edit` passes. |
| Backend chosen | Vulkan, with BC7, half precision and hardware ray queries in use. |
| Direct3D 12 with `dxcompiler.dll` beside the player | Rendered correctly, with half precision and ray queries. |
| Direct3D 12 without it | **Failed.** FXC refuses the probe shader: `error X3500: array reference cannot be used as an l-value` in `update_probes`. The menu had not opened after 85 seconds. |
| Frame rate in a small scene | 60 frames per second on a 60 Hz display, with about 4.5 ms of GPU time. |

**First start.** The NVIDIA driver compiles the shaders the first time each executable runs. The seven lighting pipelines took 32 of 36 seconds when built one after another. Building those seven at the same time brought the first start from about 40 seconds to about 20. The player now compiles all its startup pipelines together on every system, which has not been timed on Windows yet. Windows can mark the window as not responding until it is done. Later starts took about a second. Chrome compiles the same shaders with its own compiler, and took about a minute the first time.

**Stack.** Windows gives a program's main thread 1 MiB of stack, where a Mac gives 8 MiB. The player overflowed it before opening its menu. MSVC builds of the engine and player now ask for 8 MiB. The stack size of the binaries cross-built with Zig has not been checked.

**Background work.** A Windows child process inherits its parent's output pipe. A program that captured the output of `build.create` therefore waited until the build ended. The engine now keeps its output from its workers, and `crates/engine/tests/background_job.rs` checks it. Live sessions (`pe play`, `runtime.open`) gave Chrome 30 seconds to show the first frame, which the shader compile above exceeds. They now allow 150. With other builds running on the PC, one cold start passed that too.

Not checked: HDR, a physical controller, exclusive fullscreen, AMD and Intel GPUs, film, and `pe fork`.

## Results from the Mac

Built with Rust 1.99.1 and Zig 0.17.1 through `scripts/cross_build.py` ([cross-building](cross-build.md)), at commit 2c82705 with this week's merged work.

| Target | Engine CLI | Desktop player |
| --- | --- | --- |
| Windows x64, `x86_64-pc-windows-gnu` | Built and linked. PE32+, 67,396,096 bytes. Not run. | Built and linked. PE32+, 29,910,016 bytes, high-entropy ASLR, dynamic base and NX. It imports only system DLLs: the `api-ms-win-crt` set, kernel32, user32, gdi32, dwmapi, ole32, combase, oleaut32, shell32, setupapi, uxtheme, imm32, ntdll and bcryptprimitives. Not run. |
| Linux x64, `x86_64-unknown-linux-musl` | Built and linked. Static ELF, 66,074,864 bytes. Not run. | Type-checks, with the ALSA and udev library lookups stubbed. Not linked: the player loads the system's ALSA, udev, X11 and Wayland libraries, which a static musl build cannot take. Build it on Linux against glibc. |

Two link fixes made the Windows player link. rustc passes a DLL's export list as `-Wl,<file>.def`, and the `windows` and `winapi` crates name their import libraries with `-l`. The Zig wrapper now passes both as files. No Rust code needed changing for either target.

**Shader translation.** wgpu translates WGSL at run time: to HLSL on Direct3D 12 and to SPIR-V on Vulkan. `crates/player/tests/backend_translation.rs` runs that translation on any host. It covers every module the renderer builds, the half-precision and ray-query forms, and Standard's forward pass with detail layers and virtual tiles. It writes HLSL at shader models 5.1 (FXC) and 6.0 (DXC) and SPIR-V 1.0, after resolving `override` constants as wgpu does. All 320 translations succeeded. The drivers' own compilers, FXC, DXC and the Vulkan driver, did not run.

**Validation.** The native device requests only timestamp queries, half precision, one block-compression format and ray queries, with wgpu's default limits. wgpu checks every other resource against the WebGPU core rules on every backend. So formats, bindings and limits that pass on Metal also pass validation on Direct3D 12 and Vulkan. A driver can still behave differently.

## How the player chooses on Windows and Linux

Read from the code. On Windows the backend, block compression and ray queries matched it:

* **Backend.** The player enables Vulkan, Metal and Direct3D 12, with no OpenGL. wgpu lists Vulkan adapters first, and its sort by device type keeps that order. With both drivers installed, Windows gets Vulkan. Direct3D 12 is used only without a Vulkan driver or with `WGPU_BACKEND=dx12`, which the native player reads. Linux without a Vulkan driver has no adapter, and the player cannot start.
* **Direct3D 12 shaders.** wgpu looks for `dxcompiler.dll` and uses FXC without it. The export does not ship the DLL. FXC cannot compile the probe shader (see the results above), so Direct3D 12 needs the DLL.
* **SDR surface.** `Bgra8Unorm`, or `Rgba8Unorm`, as on the Mac. The present pass encodes sRGB itself.
* **HDR surface.** Direct3D 12 and most Vulkan drivers offer `Rgba16Float` only in linear extended sRGB (scRGB). There the player writes linear values. On Windows it scales them by the desktop's SDR white level over 80 nits, because scRGB 1.0 is 80 nits there. The report gives `colorSpace: "extended-srgb-linear"` and the scale as `surfaceWhite`. On this Mac the same path ran with `PSYCHOENGINE_HDR_ENCODING=linear` ([HDR output](hdr-output.md)).
* **Display range and headroom.** wgpu reads them from DXGI on Windows, on both backends. On Linux it reports neither. So `auto` gives SDR there, and `hdr` assumes a headroom of 3.
* **Ray queries.** They are requested where the adapter offers wgpu's experimental feature. On Vulkan that needs `VK_KHR_ray_query` and acceleration structures. On Direct3D 12 it needs shader model 6.5, so DXC. If device creation, the probe pipeline or an acceleration-structure build fails with them requested, the renderer falls back to the software walk and says why in `device.rayQueryPath`. `PSYCHOENGINE_RAY_QUERY=off` selects the walk from the start.
* **Block compression.** BC7 where the device offers BC, which every desktop GPU does. Otherwise ASTC 4×4, then ETC2, then RGBA8. The tile cache and arrays take whichever was chosen. Tiles are 136 texels, a multiple of the 4-texel block. The BC7 cache is 42 × 42 slots, 5,712 texels on a side, inside the default 8,192 limit.
* **Shadow atlases** use only WebGPU core formats, the same on every backend.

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
9. `--output hdr` with Windows HDR off. Record what the picture does. Windows composites scRGB to an SDR display, and nothing here was tested.
10. Force Direct3D 12 with `WGPU_BACKEND=dx12`, without `dxcompiler.dll` beside the player and then with it. Time the start-up to the first frame. Check `f16Enabled` and `rayQueries` in each case.
11. The controller rumble, the audio device and the icons in [the desktop player](native-player.md).

### Linux

12. On X11 and on Wayland, start the player and check the window, keyboard, mouse, sound through ALSA and controller hot-plugging through udev.
13. `--output auto` gives `sdr` with the reason `the display's range is unknown`. That is expected.
14. On a compositor with HDR enabled (KDE Plasma 6 or GNOME with HDR on), `--output hdr`. Record whether the surface offers `extended-srgb-linear` and how the picture looks. The headroom is assumed to be 3.
15. On a GPU without BC, such as Arm Mali or Raspberry Pi: `textureCompression` and the virtual-texture `format` give `astc-4x4-unorm` or `etc2-rgba8unorm`. Tiles stream, and the decode time per tile is recorded.
