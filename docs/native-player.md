# Run a game as a desktop program

A native export is a folder with one executable and the game's cooked files. It opens its own window, draws through Metal, Vulkan or Direct3D 12, reads the keyboard, mouse and a controller, plays sound through the system's output device and keeps saves in the user's data folder. No browser, server or network is involved.

The simulation is the same Venom code the browser player and the headless runner use, on the same sealed build. A recorded route produces the same digest in all three. [Checking parity](#checking-parity) shows how to prove that for your own game.

## Build and export

Build the desktop player once for the platform you are on. The first build compiles the windowing, sound and controller libraries and takes a few minutes.

```sh
./scripts/with-env ./scripts/native.sh
```

This writes `target/native/psychoengine-player`, with `NATIVE-THIRD-PARTY-NOTICES.txt` and a receipt beside it. It also writes the authoring player, `target/native/authoring/psychoengine-player`, which draws the engine's previews and [path-traced pictures](path-tracer.md) and simulates [smoke and fire](fluid-studio.md). That one never ships: `export.native` refuses it. Add `--game-only` to skip that second build. `scripts/build.sh` does not call this script, so the web toolchain is unaffected. After a change to a shader or a rule, run both: [the engine refuses a player from other sources](#a-player-from-other-sources). A Mac can also build the player for Windows. See [Export for Windows from a Mac](#export-for-windows-from-a-mac).

A game with a plugin of its own needs a player that links it. `pe build --custom PROJECT --target desktop --add-plugin PACKAGE=PATH --release --compile --output DIR` makes one (see [PLUGINS.md](../PLUGINS.md#choosing-plugins-for-a-custom-player-pe-build---custom)).

For a project on disk, export in one step:

```sh
./pe export ./game --target native --output dist/native
./game/dist/native/<project-id>
```

Give the program the game's own icon, version and company in [`game.release`](#icon-version-and-company). `--icon assets/other.png` takes another icon for one export, and `--app` on macOS wraps the program in an [application bundle](#application-bundle).

In an agent session, build as for the web and call `export.native` with an unused path beneath `dist/`, and optionally the build ID, `target`, `icon`, `app` and `zip`, the path of an archive of the folder. Without a build ID it takes the newest build of the revision. A build made with another version of the engine doesn't play: with its ID the export is refused, and without one the export makes a new build first. It returns the folder, the executable, the platform and a digest of the content manifest. A repeated call with the same request key returns the first receipt.

| Field | Meaning |
| --- | --- |
| `path` | The exported folder. |
| `executable` | The program to run, named after the project ID. |
| `target` | Operating system and architecture of the packed player, such as `macos-arm64` or `windows-x64`. |
| `manifestSha256` | SHA-256 of `content/manifest.json`. |
| `playerSha256` | SHA-256 of the executable in the export. |
| `version` | The game's own version, when `game.release` has one. |
| `icon` | `game` when the export carries the game's icon, `default` for the PsychoEngine seal. |
| `app` | The application bundle, with `app`. The executable is then inside it. |
| `rebuilt` | Which build the export replaced and with which, when the newest one was made with another version of the engine. |
| `shaderCompiler` | On Windows, the [shader compiler](#direct3d-12-and-its-shader-compiler) files in the export, by name, with their SHA-256. |
| `warnings` | Things to know before shipping: a player older than its source, a shader compiler that is missing or may not be given to others, or a small icon. |

## Export for Windows from a Mac

Build the Windows player once, on a Windows PC and from the same sources. The compiler makes programs for Windows with Microsoft's libraries only, so a Mac cannot build it.

```sh
./scripts/native.sh
```

Copy the PC's `target/native/` folder to `target/native/windows-x64/` on the Mac. The copy is complete with the player, the notices, the receipt and the [shader compiler for Direct3D 12](#direct3d-12-and-its-shader-compiler).

Then name the platform when you export:

```sh
./pe export ./game --target windows-x64 --output dist/windows
```

In a session, pass `target` to `export.native`:

```json
{"build": "BUILD", "path": "dist/windows", "target": "windows-x64", "requestKey": "windows"}
```

Copy the whole folder to a Windows 10 or 11 PC and open the `.exe`. Its `content/` is byte for byte the content of the Mac export of the same build.

`target` is `native` (the default, this machine) or one of `macos-arm64`, `macos-x64`, `windows-x64`, `windows-arm64`, `linux-x64` and `linux-arm64`. The engine packs any of them once it has that player:

| Player | How to get it |
| --- | --- |
| This machine | `scripts/native.sh` writes it to `target/native/`. |
| Any other | Run `scripts/native.sh` on such a machine, then copy its `target/native/` folder to `target/native/<target>/` here. The copy is complete with the player, the notices and the receipt. |

`ENGINE_NATIVE_PLAYER=/path/to/psychoengine-player` names a player kept elsewhere, with its notices and receipt beside it. It is used for the platform it runs on, and is the default when no `target` is given.

### What is checked before a player ships

The export refuses a player, and gives the command that builds a good one, unless all of these hold:

- Its own header says it runs on the target. File names are not trusted.
- Its receipt, `psychoengine-player.json`, names the target and this engine's version.
- The player and its notices have the SHA-256 in the receipt.
- On Windows, it is a windowed program, so no console opens beside the game.

The export refuses a player that can't run the scripts this engine compiles, because the game wouldn't start. That happens when only one of the two was rebuilt after the script engine changed. `build.create` refuses such a web player too.

### A player from other sources

The engine and the native player are two programs with two build scripts, and they must agree on every shader, rule and format. So each build writes a digest of the player's sources into the program: of its own package and all that it links, with edits that are not committed. The player says its digest once, when it starts, and the engine compares it with its own. Nothing is asked again for a picture.

A player with another digest, or none, is not used for previews, films, light bakes, fluids, running games or routes, and it is not exported. The request fails with `outdated_player`. The message names the player, says which of the two programs is the older one and gives the command that builds it: `./scripts/native.sh` for the player, `./scripts/build.sh` for the engine. An engine that was built again while it ran has to be started again.

The web player has a digest of its own sources in the same way, and the engine that of both players. It is read from the file:

- **Before a build.** `build.create`, `build.plan` and `export.web` refuse a player in `target/client` from other sources and name `./scripts/wasm.sh web`. With `PE_WEB_THREADS=1` they look at the player with threads and name its command. A game in packages has a player of its own, which the export builds again by itself. That player belongs to the engine that makes the export: if the sources in the checkout changed since `./scripts/build.sh`, the export is refused, even when a finished player is there. Otherwise two exports before and after a change would hold the same player.
- **Before a build is played or drawn.** A finished build keeps the player it was made with. Games in the browser, browser previews, browser routes, measurements and multiplayer rooms refuse a build with a player from other sources, and `build.create` makes a new one of the same revision. `export.web` with `build` still copies the older build, and a page on a web server never asks.

- A build of unchanged sources has the same digest, on every computer. Tests, documents and code that only the engine uses are not part of it.
- `scripts/build.sh` says at its end when a player no longer matches, for instance after `--no-wasm`.
- `PSYCHOENGINE_PLAYER_BIN` and `ENGINE_NATIVE_PLAYER` name a player but don't excuse it. `pe build --custom` marks the players it makes, too.
- A player with a linked game (`PE_LINK_GAME`) has the digest of the checkout it was built from. The game itself is checked by its own digest.
- An engine compiled without the build scripts carries no digest and takes every player.

### A preview that takes long

`render.capture`, `render.sweep` and `view.diagnose` have no fixed time. The player, and the browser too, tells the engine once a second how much it has done, and it may go on for as long as that rises. So a large scene on a slow machine gets its picture. A worker that doesn't get on is ended with everything it started, and the request fails:

| Code | What happened |
| --- | --- |
| `preview_worker_timeout` | The worker said nothing for 120 seconds, or for 300 with a clip, a path-traced picture or a sweep. The message names the part of the work it was in |
| `preview_worker_stalled` | It reported, but did nothing more for 600 seconds |
| `preview_worker_stopped` | It ended before it answered |

A worker also ends by itself within seconds when the engine that waits for it is gone.

### What is different on Windows

- **Icon and details.** The export writes the game's icon, name, version, company and copyright into the `.exe`, so Explorer and Task Manager show them. No code changes. Export the same build twice and you get the same bytes.
- **Names.** Windows cannot hold a file called `con.wav` or `aux.json`, or two names that differ only in case. The export refuses such content files by name. A project called `aux` becomes `aux-game.exe`.
- **Messages.** The player opens no console. Started from a terminal, it writes to that terminal. At their prompt cmd and PowerShell do not wait for it, so its text follows the next prompt. [Reading its output](#read-the-players-output-on-windows) shows how to wait, capture and redirect. Started from Explorer, a failure to start shows a message box. A `--script` or `--route` run, and one in a service, which has no screen, only end with exit code 1. After the game has opened, a failure also writes `last-error.txt` and a [crash report](#crash-reports), as on other systems.
- **Nothing to install.** The export brings every library that Windows does not have. A player built on Windows needs up to four files of Microsoft's C++ runtime, such as `vcruntime140.dll`. `scripts/native.sh` puts them beside the player from Visual Studio's redistributable folder, or from the folder in `PSYCHOENGINE_VC_REDIST_DIR`, and `export.native` copies them and refuses a player that lacks one. Keep them beside the game: a PC without the Visual C++ package cannot start it otherwise.
- **Memory.** The manifest in the program, `targets/player-desktop/player.manifest`, asks Windows for its segment heap, which many threads share faster than the older one. The export adds it to a player that was built on a Mac, and the engine's own program has it too. Windows 10 before version 2004 ignores the entry. A game with its own plugins gets it from `./pe build --custom`.
- **Signing.** The program is not signed, so SmartScreen can warn about a downloaded copy. Sign the exported `.exe`, not the player, because the icon is added on export. [Ship it](#ship-it-sign-then-zip) shows where.

### Read the player's output on Windows

| From | Wait, and see the text there | Capture, with the exit code |
| --- | --- | --- |
| Cmd | `start "" /wait game.exe --version` | In a batch file: `game.exe --version > out.txt`, then `%errorlevel%`. At the prompt: `start "" /b /wait game.exe --version > out.txt`. Without `/b`, `start` gives the program no file to write to. |
| PowerShell | `Start-Process -Wait -NoNewWindow .\game.exe --version` | <code>$v = .\game.exe --version &#124; Out-String</code>, then `$LASTEXITCODE`. Without the pipe PowerShell does not wait and `$v` stays empty. |
| Git Bash | `./game.exe --version` | `v=$(./game.exe --version)`, then `$?` |

## What the folder holds

```text
dist/native/
  lantern-road                  the player, renamed
  THIRD-PARTY-NOTICES.txt       notices for the player's libraries
  SDL3.dll                      on Windows, the library for windows and input
  libcrypto-3.dll  libssl-3.dll   on Windows, OpenSSL, if the player has multiplayer
  msvcp140.dll  vcruntime140.dll  ...   on Windows, Microsoft's C++ runtime
  dxcompiler.dll                on Windows, the Direct3D 12 shader compiler
  content/
    manifest.json               kind local-native, build ID, sizes and SHA-256 of every file
    world.json  orders.venom    the simulation
    interface.pui               the engine interface, when the game has one
    scenery/  audio/  ...       the cooked files of the web build, byte for byte
    desktop/icon.png            the game's icon, when the export was given one
```

`content/` is the web build without its page: no HTML, scripts, Wasm, styles or page fonts. Each file keeps the digest it has in the web manifest, and `source` in the native manifest is the SHA-256 of the web export's top-level manifest. The player checks size and digest of every file it reads and refuses a file that is not listed. Files stored only as Brotli stay compressed on disk.

The icon is the only file not taken from the web build. It is listed in the native manifest with its digest like the others.

Keep the whole folder together when you distribute it, including the notices. [`pe zip`](#ship-it-sign-then-zip) makes one file of it. Game content, plugins and imported assets keep their own terms, as for a [web export](delivery.md).

The player looks for `content/` beside itself, then in `../Resources/content` so it also works inside a macOS application bundle. It can open another export directly, including a web export, which is useful while developing:

```sh
target/native/psychoengine-player ./game/dist/web
```

## Graphics backends

The player draws through Metal on a Mac, and through Vulkan or Direct3D 12 on Windows. Windows gets Vulkan when its driver offers it.

If the first choice cannot open the device or compile the game's shaders, the player prints the reason and opens again on the other one. It does the same when a pipeline that only a later frame needs cannot be compiled: the game goes on from the same tick on the other backend. A backend that failed is not tried again until the program restarts. Once none is left, the player stops with a non-zero exit status and a message that gives every reason. It writes the message to standard error and to `last-error.txt` in the [data folder](#saves-and-preferences). On Windows it also shows a message box to someone who started the game by double-click. A release build ends at any panic, also one on the thread that compiles the shaders, so a panic there does not lead to the other backend.

The change can come while the [loading screen](#checking-parity) is up, since the shaders compile behind it. The window stays open. On Windows the loading screen goes on while the next backend opens its device, and the picture with the icon and the name carries on where it was. On a Mac the window holds its last picture for up to a second and then shows the same loading screen from its start. Nothing on it tells of the change. The compile also starts over, so the wait is longer. If the next backend uses another graphics card, the quality tier is chosen again. A device that stops working while the shaders compile counts as a failure of its backend too. The message for a last failure appears once the window has closed. A `--script` run waits for the next backend before its first step.

| Variable | Effect |
| --- | --- |
| `WGPU_BACKEND` | The backends to start with, such as `dx12` or `vulkan`. The others are still used if these fail. |
| `PSYCHOENGINE_DAWN_CACHE_DIR` | The folder for compiled shaders. |
| `PSYCHOENGINE_DAWN_CACHE_DISABLE` | `1` keeps no compiled shaders. |
| `WGPU_DX12_COMPILER` | Set to anything: the graphics library chooses the compiler, and the player does not look for `dxcompiler.dll` beside itself. |
| `PSYCHOENGINE_BACKEND_FAIL` | For tests: break a shader on purpose on the backends listed, such as `vulkan,dx12`. |

`metrics.graphics.device` in a desktop `inspect` gives the `backend` in use and lists `failedBackends` with their reasons. On Direct3D 12 it also gives the `shaderCompiler`, `DXC` or `FXC`.

### Direct3D 12 and its shader compiler

Direct3D 12 needs Microsoft's shader compiler, DXC, in `dxcompiler.dll` beside the player. Windows itself has only the older FXC. FXC rejects some of the engine's lighting shaders and had not finished others after 100 seconds, so a 3D game without DXC leaves Direct3D 12 at once for Vulkan. A planar game compiles with FXC.

`scripts/native.sh` puts DXC beside a Windows player, and `export.native` copies it into the game. The script takes it from the folder in `PSYCHOENGINE_DXC_DIR`, else from the DXC release it names itself, which it downloads once unless `PE_OFFLINE=1` is set, else from an installed Windows SDK. It needs version 1.8.2505 or newer. To do the same by hand, for a player that is already built (on a Mac its folder is `target/native/windows-x64`):

```sh
python3 -B scripts/shader_compiler.py --from path/to/unpacked-dxc \
  --output target/native --notices target/native/NATIVE-THIRD-PARTY-NOTICES.txt
```

**Before giving a game to others**, use the compiler from a DXC release, not the one from the SDK's `bin` folder. That folder is not in [Microsoft's list of files a program may include](https://learn.microsoft.com/en-us/legal/windows-sdk/redist). The export's `warnings` say so when it applies. Releases are published as the NuGet package [`Microsoft.Direct3D.DXC`](https://www.nuget.org/packages/Microsoft.Direct3D.DXC) and [on GitHub](https://github.com/microsoft/DirectXShaderCompiler/releases). Unpack one, point `--from` at it, and review its license files. Then add the DLL's version, size and SHA-256 to `licenses/shader-compiler.json` with `"distribute": true`. `--strict` refuses any file that is not cleared there.

**Shader cache.** DXC is slow, so the player keeps what it makes. It stores compiled shaders and pipelines in `%LOCALAPPDATA%\PsychoEngine\dawn-cache`, where all games share them. A Mac has the same cache in `~/Library/Caches/PsychoEngine/dawn-cache`, and Linux in `~/.cache/PsychoEngine/dawn-cache`. A file is found by a digest of its key and is checked before use. The player removes none of them. Deleting the folder is safe.

## Ship it: sign, then zip

An exported folder becomes one file for players in up to three steps:

```sh
./pe export ./game --target native --output dist/release
# Your own signing command goes here, on dist/release/<project-id>.exe
./pe zip ./game/dist/release
```

`pe zip` writes `dist/<project-id>-<version>-<platform>.zip`, or the file named with `--output`. In a session, `export.zip` does the same with a `path` and an optional `output` beneath `dist/`.

- **The folder is checked first.** Every file in `content/` has to be the one its manifest names, and there may be no other. A missing, changed or extra file stops it. Files beside `content/`, such as a readme of yours, go in as they are. What a system leaves in folders (`.DS_Store`, `Thumbs.db`, `desktop.ini`, `._*`) stays out and is listed as `skipped`. Links are refused.
- **Equal folders give equal bytes,** on every system. Names are in a fixed order with `/` between folders, every date is 1 January 1980, and only the player is marked as a program, so it starts after unpacking on macOS and Linux. An update of the engine can change how the zip is compressed.
- **The zip is checked after writing.** The engine reads every file back from it and compares the SHA-256 with what it read from the folder. Only then does the new zip take its name. Until that moment a zip that is already there stays as it was, also when something fails.
- **Large games.** Files and zips over 4 GB work, with the zip format's fields for them. Python, .NET and the `tar` of Windows unpacked a game with files of 4.5 and 5.3 GB. FAT32 drives hold no file over 4 GB. Names beyond ASCII are stored as UTF-8.

It returns the `path`, `bytes` and `sha256` of the zip, the number of `files`, the `target`, and for Windows whether the program is `signed`. That says only that a signature is there, not whether Windows trusts it. `warnings` says once more when the folder holds a shader compiler that is [not cleared for giving to others](#direct3d-12-and-its-shader-compiler).

**Signing.** The engine holds no certificate, and nothing it exports carries your name. Sign between the two commands, because the export changes the program and the zip is final. On Windows, with your own certificate and the SDK's `signtool`:

```powershell
signtool sign /fd SHA256 /tr <your timestamp server> /td SHA256 /a dist\release\<project-id>.exe
```

On macOS, sign, notarize and staple the `.app` in the same place. Only the program may change: `content/` has to stay as exported. A signature with a timestamp differs each time, so sign once and keep that folder if you need the same zip again.

**No installer.** The zip needs no rights, no setup and no uninstaller, and the game runs from any folder, so the engine makes no installer. Saves live [outside the folder](#saves-and-preferences), so a new version can replace the old one. An installer would add a Start menu entry, an entry for removing the game and updates in place. It would need a tool that writes `.msi`, `.msix` or `setup.exe` files, which Windows does not bring, and in practice a certificate: Windows installs an `.msix` only when it is signed, and warns about an unsigned installer as it does about the game. Stores bring their own installer and take the folder or the zip.

## Icon, version and company

`game.release` in `game.json` holds what an exported program says about itself. Every field is optional:

```json
"release": {
  "version": "1.2.0",
  "company": "Two Lamps",
  "copyright": "© 2026 Two Lamps",
  "icon": "assets/icon.png"
}
```

In a session, set the object as a whole: `{"op":"game.set","field":"release","value":{…}}`. A single field such as `release.version` can be set once the object is there.

| Field | Accepted | Where it shows |
| --- | --- | --- |
| `version` | One to four numbers up to 65535 with dots between, and optionally a label: `1.2.0`, `1.2.0-beta.1` | On Windows, the file and product version in Properties, Details. On macOS, the bundle's version, without the label. The [crash report](#crash-reports) and the export's receipt. |
| `company` | One line of up to 200 characters | On Windows, the company of the running program in Task Manager and in the file's details. |
| `copyright` | One line of up to 200 characters | On Windows, Properties, Details. On macOS, Get Info of the bundle. |
| `icon` | A PNG in the project folder | See below. |

A game without a `version` shows the engine's version, as before. The details never reach the simulation, so saves and recordings stay valid when they change. `project.validate` names a wrong field. They are part of the game's settings, so a change needs a new build. The picture itself is read from the project folder on export, so changing only the picture does not.

**The icon.** Without one the player shows the PsychoEngine seal, which is built into it. The `icon` option of an export wins over the project's. The export squares the PNG on a transparent background, scales it to at most 1024 pixels and stores it as `content/desktop/icon.png`. The icon must be a PNG in the project, at least 16 pixels on a side and not fully transparent. Anything else stops the export with the reason, which `pe export` gives before it builds. One picture makes all sizes: 16 to 256 pixels in an `.exe`, 16 to 1024 in a macOS bundle. Below 256 pixels the export warns that it will look blurred. Give it a 1024 pixel square that fills the square, as Windows and Linux icons do. On macOS, where icon artwork sits in 824 of 1024 pixels with a clear margin, the player and the application bundle place an icon on that grid unless its outer edge is already transparent, so it matches the size of the other icons in the Dock. The seal is treated the same way.

| System | Where the icon appears |
| --- | --- |
| macOS | The Dock and the application switcher while the game runs. With `app`, also Finder, Launchpad and the Dock before launch. |
| Windows | The `.exe` file in Explorer, the window's title bar and the taskbar. |
| Linux on X11 | The window icon. |
| Linux on Wayland | Nothing. Wayland compositors take icons from a desktop entry, which the export does not write. |

## Application bundle

`app` is for a macOS target and is refused for others. It writes:

```text
dist/native/
  THIRD-PARTY-NOTICES.txt
  lantern-road.app/Contents/
    Info.plist                  name, identifier games.psychoengine.<project-id>, version
    MacOS/lantern-road          the player
    Resources/icon.icns         the icon at 16 to 512 points, at one and two pixels per point
    Resources/content/          as above
    Resources/THIRD-PARTY-NOTICES.txt
```

An export on a Mac seals the bundle with a signature that names nobody. macOS can then see that no file is missing or changed. Without the seal it takes the bundle for damaged, so an export elsewhere warns that you have to sign it yourself. The seal needs no certificate, and equal exports get the same one.

It isn't notarized. It opens on the Mac that exported it. Downloaded on another Mac it is quarantined, and Gatekeeper blocks it until that Mac's owner allows it in System Settings. To distribute it, sign and notarize it with your own Apple developer identity, which replaces the seal.

## Which games run

A web export picks one of two page shells. One is drawn by the engine, the other is built from page elements.

| Game | Native player |
| --- | --- |
| Has an engine interface (`interface.pui` in the build, the [portable UI](portable-ui.md)) | Full port of the platform shell. |
| Has none (the arcade page) | Refused. Its HUD and menus exist only as page elements. Give the game an engine interface. |

`export.native` refuses such a game before writing anything, and the player refuses it when it starts.

Menus, HUD, pause, settings, rebinding, saves, recordings and level streaming behave as on the page, because the interface is the same Venom code and the same pack. The shell maps devices as follows.

| Device | Behaviour |
| --- | --- |
| Keyboard | Physical key positions use the browser's code names (`KeyW`, `Space`, `ArrowLeft`), so bindings and saved remaps mean the same thing in both players. [Modifier keys and clicks](portable-ui.md#modifier-keys-and-clicks) include `AltLeft` (left Option on Mac), `Meta` (either Command key on Mac) and `Control+Shift+KeyK`. Text fields take typed text and input-method composition. |
| Mouse | Clicks, drags and the wheel go to the interface first. Otherwise the buttons listed in the game's `controls` act. With `cursor: "captured"` the pointer is held and relative motion drives look. Add [`lookDelta:true`](presentation.md#input) alongside `look:true` to receive mouse distance separately from stick input. Escape releases it and pauses. |
| Controller | Every connected controller is read in the browser's standard layout, so button and axis numbers in `controls` are unchanged. They behave as in the page's portable shell, described in [multi-view](multi-view.md): with one player they all drive the game, and a game that declares `players` gives each controller its own seat. A button already held when a controller appears is ignored until released. Unplugging a controller releases only what it held and cancels only that controller's active rumble. If somebody played with it, the game pauses, and `inspect().input.devices` says `disconnect`. Pausing, opening a modal, losing focus or hiding the window stops active rumble and suppresses new cues. On Windows, Xbox controllers and those that pass for one come through XInput. The controllers of the PlayStation 4 and 5 and the Switch Pro Controller are [read and driven directly](#playstation-and-switch-controllers-on-windows). A controller that Steam already passes on as an Xbox one is not read twice. For the others, rumble plays through SDL 3 on every system, with per-pad replacement and tail-decay state tracking. A cue for a controller without motors counts as unsupported, and `inspect` reports the capability under `input.pads.rumble`. |
| Clipboard | Copy, cut and paste in a text field use the system clipboard on all three desktop platforms: `NSPasteboard` on macOS (Command+C/X/V), Win32 `CF_UNICODETEXT` via `user32`/`kernel32` on Windows (Ctrl+C/X/V), and Wayland (`wl-copy`/`wl-paste`) with X11 fallback (`xclip`, then `xsel`) under bounded subprocess timeouts on Linux. Headless sessions or Linux machines without a clipboard helper fall back gracefully to a no-op / empty paste. |
| Touch | Touch points arrive as pointer events. Every finger is a contact of its own, also on two touchscreens at once. |
| Window | Losing focus or being hidden pauses play and releases held controls. A window that is fully covered is not drawn. Covering it while the game loads does not stop the loading: shaders still compile and the menu's materials still upload, and the menu waits. On macOS this also holds for a window that opens behind another one, and only a hidden game that has finished loading may enter App Nap. |
| Screen and sleep | Windows and macOS do not count a controller as somebody at the computer. The player does it for them, for a game in the foreground: every 30 seconds while a controller is used, during a replay, and during play until nothing was touched for 30 minutes, so that a film inside a game is not cut off. No screen saver starts then either. When the computer goes to sleep the game pauses, and it goes on from the same tick. |

## Sound

The player mixes at the output device's rate and hands the device interleaved samples. It follows the page's mixer: five buses (music, ambient, effects, dialogue, interface), music ducking under dialogue, room sends, zone reverb from the build's impulse response, a master gain and a limiter. Cue files are the build's PCM WAV files. Sound graphs and continuous streams come from the same `SoundBank` the page uses, rendered at 48 kHz and resampled when the device runs at another rate. The mix itself, spatialization and what the simulation asks to hear are unchanged.

The mix has a thread of its own, which the system schedules as sound. It works one part of 128 frames further ahead than the device asks for, and 8 ms at least. That is 12.7 ms for a device that takes 10 ms at a time. The device's callback only copies finished frames. It takes no lock and uses no heap, and a game that hangs does not interrupt the sound. When the callback finds too little, it fades to silence within a millisecond and back in, and the mix keeps two parts more from then on, up to 60 ms. A load, a seek, a new run, a pause or a hidden window drops what was mixed ahead. `inspect` counts the times it ran dry as `gaps` and shows `aheadFrames` and `longestMixMs`, the longest that one part took. A part plays for 2.67 ms. Windows gives a sound thread at most four fifths of a processor thread while others want it, so parts that take over 2.1 ms on average run dry in the end, however far ahead the mix is. `lateVoices` counts sounds that reached the mix after their time. They start at once and keep their length, and a loop goes on where it should be. `waitingBatches` is what the game has changed and the mix has not taken yet. Nothing of it is lost.

The mixer gets the events of a tick before the frame is drawn, so sounds do not wait for the display. Two sounds a tick apart are heard a tick apart, although ticks run on the frames that are drawn and come sooner or later. All of them therefore wait about as long as the latest frame of the last two seconds needed. The wait grows at once when a frame comes later still, and shrinks slowly while nothing starts. `tickWaitMs` shows it. From a tick to the device it takes about 40 ms at 60 or 144 frames a second with periods of 10 ms, and a tick more at 30 frames a second. The page waits a fixed 42 ms instead.

Audio imported with `settings.stream` stays compressed as block ADPCM or FLAC in memory. The player decodes the blocks it needs for a loop, a single effect or the selected range of a named cue. Streamed assets have their own size budget separate from PCM. The same [audio limits](audio.md) and the same three-second charge against the decode budget apply, and `inspect` lists the file under `streams`.

Under `graphMix.spatial` the player behaves as the page does. The stream's 3D voices and zone returns are added after the room send. A finite clip with a position plays through the stream's 3D renderer, not the stereo panner. Its history row is marked `placed`. If the stream fails, the clip falls back to the stereo panner. When the bank has occlusion, the player runs `SoundProbe` next to the game. After each batch of game events it measures the positional voices from the listener's eye against the game's colliders. The stream then muffles each voice from its start. The probe only reads the game, so recordings and digests do not change.

Differences from the page:

- The limiter is a compressor of the same threshold and ratio, not the browser's own node, so peaks above the threshold are shaped slightly differently.
- Generated music and ambience presets are a port of the page's synthesis and are close, not sample-identical.
- There are no per-bus spectrum meters. `inspect` reports the mix peak, the loudest scheduled voice and the device callback count instead.
- Sound never feeds back into the simulation, on either player.

`--audio null` runs without a device. `--audio-dump FILE` writes the whole mix as a 48 kHz stereo WAV when the player exits, which is how the tests check that a game makes sound.

For synchronized captures, begin the script with `{"fixedStep":true}`. Each presented picture then contributes exactly 800 stereo frames to the WAV, including menus and frames between screenshots. Writing extra diagnostic passes adds no audio time. When editing a clip, trim the corresponding lead-in from the WAV and play one screenshot per tick at 60 fps, or every second screenshot at 30 fps. An explicit `{"fixedStep":false}` returns recording to wall time. Device playback always follows its own clock.

## PlayStation and Switch controllers on Windows

Xbox controllers and those that pass for one come through XInput. The player reads and drives these others by their own reports, over a cable and over Bluetooth:

| Controller | Maker and product | Read | Rumble |
| --- | --- | --- | --- |
| PlayStation 4, also through Sony's wireless adapter | `054c`: `05c4`, `09cc`, `0ba0` | Cable, Bluetooth | Cable, Bluetooth |
| PlayStation 5, also the Edge | `054c`: `0ce6`, `0df2` | Cable, Bluetooth | Cable, Bluetooth |
| Switch Pro Controller | `057e`: `2009` | Cable, Bluetooth | Cable, Bluetooth |

- **No real one has confirmed this yet.** Nobody who worked on it had one of these controllers. The layouts are those that two independent public descriptions give alike, apart from a few details with one source.
- No other device is opened. Windows must give the maker and the product in the device's path, and the open device must confirm both.
- Over a cable a Switch Pro Controller is silent until a program asks it to use the cable. The player does that, switches on the first of its four lights, and reads from its memory how its sticks were measured. When the game closes, the player lets go of it. One that does not answer within a few seconds is left out.
- A report that is cut off, or whose checksum over Bluetooth is wrong, is dropped, and what was held stays held. A controller that sends reports all the time and then says nothing right for half a second holds nothing any more, until it is heard again.
- One controller counts once. If it is connected by cable and over Bluetooth at the same time, the cable counts, and it keeps its seat when the cable comes or goes. The player tells by the controller's address. A launcher that passes a controller on as an Xbox one names the real one in `SDL_GAMECONTROLLER_IGNORE_DEVICES`, or those to read in `SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT`, and the player obeys both. A program that passes a controller on without either, and without keeping the real one to itself, makes it count twice.
- A rumble report changes only the motors. The lights, the player number and the triggers keep what they have.
- Each controller has a thread of its own, so the game never waits for one. A controller that refuses three reports in a row, or takes longer than a second for one, counts as one without motors and still plays. If another program keeps the writing to itself, the controller plays without rumble. If it keeps the reading too, the player tries again every two seconds.
- Over Bluetooth, the first rumble makes a PlayStation controller send a longer report from then on, until it is switched off. This player reads both. A program that reads controllers through DirectInput no longer sees that controller until it was switched off and on. So the player sends a PlayStation controller nothing before a game asks for rumble, and nothing at all if the player has turned rumble off. No public description knows a way back other than switching the controller off.
- When the game closes or the computer goes to sleep, the motors stop. A PlayStation controller may rumble on if the player is ended by force in the middle of a pulse. Pulses are at most five seconds long.

## Saves and preferences

Saves, settings, key remaps and exported recordings live outside the game folder.

| System | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/games.psychoengine.<project-id>` |
| Windows | `%APPDATA%\games.psychoengine.<project-id>` |
| Linux | `$XDG_DATA_HOME/games.psychoengine.<project-id>`, or `~/.local/share/...` |

`--data DIR` or `PSYCHOENGINE_PLAYER_DATA` chooses another folder. Saves are written in generations as on the page and are bound to the game and simulation fingerprint, so each version of the game keeps its own. **Continue** also [tries a save of another version](portable-ui.md#saves-of-another-version) and opens it if it leads to the same state. One that does not fit stays in the folder. The window [goes on meanwhile](portable-ui.md#while-a-save-opens). Saves are not shared with the browser player, whose storage belongs to the browser.

The player writes saves and the player's [progress](progress.md) on a thread of its own, so the game doesn't stop for the disk. `u.game.persistence`, `hasSave` and `lastSaved` change once the save is on the disk, a few frames after the command. If a slot is saved again while its last save still waits, only the newer one is written. Loading, exporting and closing wait for all of them.

An exported recording is written to `recordings/` in that folder. To import one, choose Open file in the pause menu and drop the file on the window. There is no file dialog. Both players write a whole number as `1`, never `1.0`, so a recording from one opens in the other and in `render.capture` or a film, even after a JavaScript tool has rewritten the file. Older recordings that hold `1.0` still open. If the renderer fails, the player writes a recovery save and `last-error.txt` there before closing. An imported recording replays only in the build that made it, or in one with the same simulation. Any other is refused with `incompatible_recording`, also when it comes from an older engine whose commands had more fields.

**Closing.** Saves and key bindings that were asked for before the end are written before the program goes. That holds for the window's close button, for Command+Q and Quit in the Dock on a Mac, for the game's [`quit` command](portable-ui.md#quitting-and-the-close-button), and for signing out or shutting down on Windows and macOS. A drive that does not answer gets ten seconds. Then the window has long gone, and the program ends without the last save. The one before it stays readable. A graphics driver that still compiles shaders gets four seconds more.

**After an error.** The recovery save is offered at the next start, by the menu's ordinary Continue where it belongs to the same run as the last save. [The rules](portable-ui.md#after-an-error). A panic, a fault in native code, a forced end and a power cut leave no time to make one. So while a game is played, what was played is added once a second to a journal in `storage/`, and the next start makes the recovery save from it. Such a save has no state of the interface, which starts afresh. The journal goes when the game ends in order, returns to its menu or comes to its result. A later version of the game cannot use it.

Beside the journal lies the state of the run, taken with the first line and then about once a minute. The recovery starts from it and plays only what came after, usually a minute at most. In the example games that is 0.4 to 2 seconds, however long the run was. Playing all of it again took 4 to 22 seconds for ten minutes. The state counts only for the same build and the same run, which a digest over the file and all input up to its tick decides. Without one that fits, all input is played again as before. When an error leaves time to write the recovery, the game is asked for its input alone, and the state is the one that is already there.

A new state takes the place of the last, so it does not grow the folder with every minute. It took 2 to 11 kB in the example games. It holds the events of the run, so it grows with those. Taking it holds up the game for 0.1 to 0.5 ms there, and packing and writing are left to the thread of the saves. If a large game needs longer than a millisecond, the next state waits a minute for each. One that packs to 64 MiB or more is not kept.

**A second copy.** A game that is started again while it runs only brings its window to the front, so two copies never write to the same saves. The first holds a lock on `running.lock` in its folder. The system frees it however the program ends. If the first is just closing, the second waits until its saves are written. To run two copies on purpose, for example two builds, give one of them its own `--data` folder. On Linux with Wayland the desktop may only point to the window.

## Crash reports

A game that stops on an error writes a report to `crash-reports/` in the folder above. On Windows the player's message box names the file, and everywhere its output in a terminal does. The game sends nothing: whoever plays decides whether to pass the file on. Windows and macOS can keep crash reports of their own. Whether they send those is set in the system. The five newest reports are kept.

```text
Bell Yard stopped because of an error.
This file was written on this computer and has not been sent to anyone.

What happened: access violation writing address 0x8 (code 0xc0000005) in bell-yard.exe+0x29f9a7
Time:          2026-12-23 14:15:30 UTC, 12.3 s after the start
Game:          bell-yard, build 3f0c...
Version:       1.2.0
Engine:        PsychoEngine 0.2.2
System:        Windows 10.0.26300, x86_64
Symbols:       5B0E...1
Graphics card: NVIDIA GeForce RTX 4090 Laptop GPU, Vulkan, driver NVIDIA 621.47

Last messages, in seconds after the start
  1.204  Direct3D 12 could not start: ...

Stack of the main thread, innermost call first
    0  bell-yard.exe+0x29f9a7
```

| What fails | macOS | Windows | Linux |
| --- | --- | --- | --- |
| A panic in the engine or a plugin | Report | Report | Report |
| An error that ends the game in order, such as a graphics device that is lost for good or a damaged file | Report without a stack | Report without a stack | Report without a stack |
| A native fault: an access violation, a stack overflow, an exception in a driver | Report | Report and a memory dump, `.dmp` | Only what the system itself keeps |
| A call to `abort`, mostly in a library that found an error | Report | Report and a memory dump, if the library shares Windows' C runtime. Otherwise a fast fail, as below | Only what the system itself keeps |
| Memory that the system refuses | Report, as an `abort` | Report without a stack, by a second process | Only what the system itself keeps |
| A fast fail, or an end from outside such as by the Task Manager | Nothing after a forced end | Report without a stack, by a second process | Nothing |
| Memory that is freed twice, once the system notices it | Report, as an `abort` | Report with the calls, without a dump | Only what the system itself keeps |
| A write past the end of a piece of memory, once the system notices it | Report, as an `abort` | Mostly a fast fail, so a report without a stack, by a second process. Windows 10 before version 2004: report with the calls | Only what the system itself keeps |

**What is left out.** The text holds neither the player's name nor the PC's. Of each path only the last part stays, or its place under a label such as `<game data>`. The dump holds the addresses on the threads' stacks and the names of the loaded libraries. Its other values, folders and text are filtered out. It still is a piece of the game's memory, so ask for it only when the text is not enough.

**Reading the stack.** An exported game has no symbols, so its calls are a program and an offset. `scripts/native.sh` keeps them beside the player, in `psychoengine_player.pdb` on Windows and, with `--symbols`, in `psychoengine-player.symbols` on a Mac. A release build always keeps them. That file is not exported. Keep it for each version you ship. On a Mac those of the last eight builds with names also stay in `target/symbols`, and without `--symbols` the report's own one is found there. With it, this prints the report with function names, and refuses the file of another build:

```sh
./scripts/with-env python3 -B scripts/crash_symbols.py REPORT.txt --symbols psychoengine-player.symbols
```

The same command reads a profile of a running game on a Mac. Build the player with `./scripts/native.sh --symbols`, run `sample PID 5 -file REPORT.txt` while the game plays, or let [`pe profile`](profiling.md#see-what-the-threads-do-on-a-mac) do both, and it lists the functions by the time each spent, how busy each thread was and the calls with their names. For a long authoring command, build with `./scripts/build.sh --symbols`, sample the `engine` process and name `target/release/engine.raw` as the symbols.

A PDB can only be read on Windows, the file for a Mac on any computer. The dump opens in Visual Studio or WinDbg with the same PDB. In a report from a Mac the second line can name the function that failed once more, because a processor register still held an address in it. Calls into macOS have their names already.

**The second process on Windows.** Some ends get past every handler in the game. So an exported game with a window starts its own program once more, with `--after-game`. That process only waits for the game to end. If the game neither closed nor left a report, it writes one with the exit code and the last messages, shows the message box and ends. After an end from outside there is no message box, only the file. If the game's main thread had not answered for five seconds or more before, the report says that the game was hanging.

- It is started before the graphics device opens, on a thread of its own. If it cannot start, the game goes on and says so in its messages.
- It shares a small piece of memory with the game and opens no file or folder of it. After an ordinary end it has gone within milliseconds. After a crash it stays until the message box is closed, as the game does with its own.
- A game that is closed, signed out of or stopped with Ctrl+C gets no report. Scripted runs, previews and a content folder given on the command line have no second process.

**A lost graphics device.** A driver that restarts, a card that is unplugged or a command that never ends takes the graphics device away. The game opens a new one and goes on from the same tick. A third loss, each within a minute of the one before, ends it with a report. On Direct3D 12 the report and the player's messages give Windows' reason for each loss:

| Reason | What it means |
| --- | --- |
| removed (`0x887a0005`) | The graphics card was taken out or switched off, or its driver was replaced. |
| hung (`0x887a0006`) | The card did not finish the game's work in time, or got a command it could not run. |
| reset (`0x887a0007`) | The driver restarted the card. |
| driver error (`0x887a0020`) | The driver stopped on an error of its own. |
| invalid call (`0x887a0001`) | The game used Direct3D 12 in a way it does not allow. |
| out of memory (`0x8007000e`) | There was no memory left. |

Vulkan and Metal say only that the device is lost.

**Trying it.** `--crash-test panic`, `fault`, `overflow` or `abort` makes an exported game fail once it runs. With `--route` it needs no window, and `abort` then leaves nothing on Windows, because no second process runs. `--crash-test device` needs one: it takes the graphics device away each time the game has one, on Direct3D 12 with `ID3D12Device5::RemoveDevice`. That call ends the devices of this program only and does not restart the driver. `tests/e2e/desktop_crash.py` does the first three on an exported game. On Windows, `CRASH_WINDOW=vulkan,dx12` adds a fault, a fast fail and a lost device on each of these backends, in a window on a desktop nobody sees, where it reads the message box.

**When the report fails.** A full drive, a folder the game may not write to, or a lock that the failed thread holds costs the report and nothing else. The player waits up to 5 seconds for each part of it, then shows the message without a file name. The exit code tells of the error in every case. It is 1 after an error that ends the game in order. On Windows it is 101 after a panic and the code of the exception after a native fault. On macOS and Linux a signal ends the program: SIGABRT after a panic, which a shell shows as 134, and the fault's own signal, such as SIGSEGV, 139. With a console, standard error has the message too.

**On macOS** the system goes on as usual after the report. It keeps its own crash log of all threads, which the Console app lists under Crash Reports, and shows its own message, which offers to send that log to Apple. A signal that another program sends with `kill` is reported like a fault.

**Limits on Windows.** The player ends itself after a report, so Windows' own error reporting does not start, and its event log has no entry for the crash. A fast fail, which is also how a library with a C runtime of its own gives up, leaves neither a stack nor a dump. Windows' own error reporting may start then, and its event log can name the place. If whoever ends the game ends its second process too, or the computer goes down, nothing is left. A report about damaged memory names the place that noticed, which is often not the one that did the damage. A fault while the heap is locked leaves the text but no dump.

## Command line

```text
psychoengine-player [content] [options]

  content              A native export's content folder, or a web export.
                       Defaults to the content beside the executable.
  --data DIR           Keep saves and preferences in DIR.
  --profile NAME       auto, mobile, compact, standard, high or ultra.
  --graphics-memory N  Behave as if the card had N MiB.
  --size WxH           Window size in logical pixels. Default 1280x720.
  --window-mode MODE   windowed, borderless or fullscreen.
  --output MODE        auto, sdr or hdr. Default auto, or sdr with --script.
  --audio MODE         device (default) or null.
  --audio-dump FILE    No device. Write the mix as a WAV when the player exits.
  --live-stdin         Read JSON commands on stdin during interactive play.
  --prepare-live DIR   Compile and validate source project libraries without opening a window.
  --dev-game PATH      Optional override manifest (`link.json`) or directory
                       (same as `PE_DEV_GAME`); ordinary projects auto-discover.
  --script FILE        Play scripted input, captures and inspections, then exit.
  --route FILE         No window. Play a recorded route and write --report.
  --report FILE        Where --route writes its JSON report.
  --crash-test KIND    Fail on purpose once the game runs: panic, fault,
                       overflow, abort or device. See Crash reports.
  --live               No window. Run a game for the service that started
                       this player, until the connection to it ends.
  --version            Print the engine version.
  --help               Print this.
```

The exit status is zero after a normal close and non-zero with a message on standard error otherwise.

`--profile` overrides the player's stored quality and the project's tier. Without either the player [chooses from the graphics card](graphics-memory.md#the-tier). A `--script` run uses the project's tier or Standard instead, so captures match between computers.

`--output` chooses between an SDR window and one with [HDR output](hdr-output.md). Without it the player uses the stored preference `game.renderer.output`, else `auto`, which presents HDR where the display reports a high range. A `--script` run uses `sdr` unless `--output` is given. A scripted capture of an HDR frame clips at white in its PNG and writes `<name>.hdr.json` beside it.

### Change builds while playing

Start the player with `--live-stdin` to try a new build in the same window while someone plays with the keyboard, mouse or controller. Use a separate data folder to keep test saves apart.

```sh
target/native/psychoengine-player ./game/dist/native/content --live-stdin --data ./test-saves
```

For a trusted **source project**, run the developer player separately before publishing a new folder. This moves the first Venom game and menu compilation out of the interactive window.

```sh
target/native/psychoengine-player --prepare-live ./game/next
```

Use the same player, toolchain, developer overrides and `PE_SCRIPT_CACHE` as the running game. The helper reads `game.json`, opens the cached libraries to validate them, then exits without ticking the game or touching saves. A successful call exits with code zero and prints `prepared_live=<build> game=<bool> menu=<bool>`. Each flag indicates whether a dynamic library was prepared. Keep this folder unchanged through the swap. A failure leaves the running player untouched. Sealed builds do not need this step.

Send one UTF-8 JSON object per line on standard input. First send `{"op":"status"}` and copy the reply's `build` into `fromBuild` below. Use an absolute path or a path relative to the player's working directory. Keep each sealed build in a separate folder and leave it there for rollback.

| Request | Effect |
| --- | --- |
| `{"op":"status"}` | Return `frames`, `frameMs` (median `p50`, 95th percentile `p95` and sample `count`), `camera`, `uiDigest` and the number of `errors`. |
| `{"op":"swap","path":"./game/dist/next/content","fromBuild":"0123456789abcdef0123"}` | Open a sealed build, such as a native `content/` or web `app-<build>/` folder. The optional `fromBuild` string rejects a stale request before opening the folder. |
| `{"op":"rollback"}` | Undo the last build change at the current game tick. The player remembers up to 16 changes. |
| `{"op":"redo"}` | Reapply the last undone change. A new build change clears redo history. |

Read one JSON reply line from standard output before sending the next request. Each reply includes `ok`, the active `build`, `phase`, `beforeTick` and `tick`, plus `result` on success or `error` on failure. For a build change, check `result.applied`, `result.unchanged`, `result.canRollback` and `result.canRedo`. When no supported resource changed, the active build stays the same. Use the top-level `build` for the next request.

The player checks requests between frames after loading. It can swap spatial materials, models and scenes with poses preserved, gameplay bytecode and the portable interface. Changing the game or scene ID, simulation mode, renderer or custom GPU graph requires a restart. So does replacing a compiled native plugin. For parameter overrides and simulated input, use [scripted runs](#scripted-runs). A failed step triggers a reverse rollback of earlier steps. Check `error` for any rollback failures.

**Limits.** Use a trusted local editor and trusted builds. The player opens no network listener. Only `--live-stdin` enables this channel, and it cannot be combined with a script, route, worker or tool.

- Each request can use up to 16 KiB including the newline. Use only the fields shown above. A malformed or oversized line gets one error reply and the next line is read normally.
- Only one request runs at a time. A separate thread waits for input and writes replies, though loading and applying a build can delay a frame. Closing the pipe leaves the game playable.

### Unified Venom scripting (dev auto-discovery vs production linking)

Single `.venom` files, multi-file `scripts/` trees, multi-package `package.blood` games, and compiled `venom:<pkg>` menus share ONE unified auto-discovery, confinement, hot-reload, and static-linking pipeline with three independent choices:

- **Source organization (zero manifest required):** Start with `scripts/game.venom`, split into sibling `scripts/*.venom` / `scripts/*.blood` files with zero API changes, or grow into convention local `package.blood` directories (`game/package.blood`, `packages/core/package.blood`, `menu/package.blood` matching `ui/config.json` `"entry": "venom:<pkg>"`). Precedence order: (1) optional `--dev-game` / `PE_DEV_GAME` explicit override (file or directory), (2) `<project>/link.json` or `<project>/scripts/link.json`, (3) convention local `package.blood` packages (depth ≤ 3), (4) single-file / multi-file `scripts/` auto-package.
- **State management (orthogonal to source layout):** Choose **JSON state** (`@derive(std.Json)` `State` + `step` -> in-place live hot-reload with `migrate` / `on_reload`) OR **recorded / private state** (`enter_recorded` / `report` / non-JSON `State` + optional zero-copy `level()` -> atomic input-tape replay hot-reload) in any source layout; auto-detected from source signatures unless explicitly overridden in `link.json` (`"state": "json" | "recorded"`).

| Workflow | Activation | Player binary | Hot-reload |
| --- | --- | --- | --- |
| **Development** | `pe play ./my-game --edit` or `psychoengine-player ./my-game` (optional override: `--dev-game PATH` / `PE_DEV_GAME=PATH`) | Stock unlinked `psychoengine-player` (zero player rebuilds) | Automatic 250 ms polling of all discovered `.venom`, `.blood`, `package.blood`, and `link.json` files into BLAKE3-cached incremental `cdylib`s; in-place state preservation for JSON state, atomic `0..tick` replay for recorded state, and state-preserving swaps for compiled `venom:<pkg>` menus |
| **Production** | `pe export --project ./my-game --target web` or `--target native` | Statically linked desktop & Wasm32 players (peak LTO performance), built by the export when none fits | Disabled (`restart_required`); the next export notices a change |

```sh
# Development iteration (auto-discovers single file, multi-file scripts/, convention package.blood, or project link.json):
pe play ./my-game --edit
target/native/psychoengine-player ./my-game

# Type-check its code in about a second, without a build. `--lint` adds the linter, `--json` prints one value:
pe check ./my-game

# Optional explicit override when packages live outside the project folder:
PE_DEV_GAME=/abs/path/to/link.json target/native/psychoengine-player ./my-game
target/native/psychoengine-player ./my-game --dev-game /abs/path/to/link.json

# Production, from the exact same project directory:
pe export --project ./my-game --target web --output ./out
```

**A game in packages gets players of its own.** When the rules script starts with `// @linked`, `pe export`, `build.create`, `export.web` and `export.native` look for a player that holds the packages as they are now and that was built from the sources of this engine. If there is none, the export builds it with `scripts/wasm.sh` or `scripts/native.sh`, which takes a few minutes, and keeps it in `target/games/<game>/`. What the compiler made stays in `build` there, so the build after an edit compiles only what the edit touched. Delete that folder to get its room back. The stock players in `target/client` and `target/native` stay as they are. The export also renews the `// @linked` line in what it writes, so nobody has to regenerate it. The file in the project keeps its old line.

- The packages come from `link.json` in the project or from its folders. If they lie elsewhere, name them with `PE_LINK_GAME=/abs/path/to/link.json`.
- `PE_WEB_THREADS=1` builds and packs the browser player with threads.
- A player named with `PE_WEB_CLIENT`, `ENGINE_NATIVE_PLAYER` or `--player` is used as it is, and refused if it holds another game.
- Such a player needs the sources of the engine, so an installed release without them says so. A desktop player of a game in packages is built on the system it is for.
- An export compiles for speed: `scripts/wasm.sh release` for a page, and `scripts/native.sh` with `PE_NATIVE_OPT=3` for a desktop game.
- `pe check ./my-game` type-checks the same packages against the sources of this engine and builds nothing. An error names the file in the project. It works for plain scripts too, and exits with 1 when something is refused.
- By hand it is `PE_LINK_GAME=/abs/path/to/my-game ./scripts/native.sh` or `./scripts/wasm.sh release`. `PE_PLAYER_OUT` and `PE_CLIENT_OUT` name another folder for the result.

**Security & confinement boundary:** Unsealed project directories auto-discover only pure-Venom sources inside the project (`caps: []`, no `ffi:`/`allow_ffi:`, confined script APIs). Sealed exports (`manifest.json`), shipped stamped native exports, and statically linked `PE_LINK_GAME` builds never auto-discover local files — statically linked and stamped players always take priority and never consult `PE_DEV_GAME`, while sealed exports accept only an explicit developer-controlled `--dev-game` / `PE_DEV_GAME` override.

### Moving the window and switching modes

In **Windowed**, drag the title bar or resize an edge. If the game captures the mouse, press Escape to pause first. Alt-drag (Option-drag on Mac) with the left button in a menu, pause or result screen to move the window from its content area. During gameplay or while assigning a binding, the player leaves that gesture available for input.

Press **F11** or **Alt+Enter** to toggle between a window and fullscreen. The shell leaves bound keys, text editing and binding prompts alone. A game can also offer a [window mode control](portable-ui.md#window-modes).

| Mode | Desktop behavior |
| --- | --- |
| `windowed` | A resizable window with a title bar. Returning to it restores the previous size and position on the same display. |
| `borderless` | Windowed fullscreen covers the display on the current desktop. |
| `fullscreen` | A native fullscreen Space on Mac. Windows and X11 use an exclusive mode matching the current desktop resolution and refresh rate when available. |

Where the host only supports composited fullscreen, including Wayland, the shortcut uses borderless. The player saves the last successful change for the game under `game.renderer.windowMode`. Until a player has changed it, the mode is the one [the project asks for](portable-ui.md#window-modes), or windowed. Use `--window-mode windowed` to recover from an unsuitable preference. A `--script` run ignores the saved mode and leaves it alone unless given its own `--data` directory.

The window opens again where the player left it, with its size and on the same monitor, also when it was maximized. A full screen opens on that monitor too. If the monitor is gone, the window opens in the middle of the main one. It keeps its size, or as much of it as fits with its title bar beside the task bar, or beside the menu bar and the Dock of a Mac. If the title bar would be out of reach, the window opens in the middle. The player writes this under `game.renderer.window` when the game closes. `--size` opens a window of that size instead, whatever the last run left or the project asks for, and leaves what is kept alone. Wayland tells no program where its window is, so only the size returns there.

Spatial games can also offer [scene resolution, render scale, graphics settings, VSync and anti-aliasing](portable-ui.md#scene-resolution-render-scale-graphics-settings-and-anti-aliasing). These apply both in a window and in fullscreen. The player remembers the preferences under `game.renderer.outputResolution`, `game.renderer.resolution`, `game.renderer.antiAliasing`, `game.renderer.graphics`, `game.renderer.vsync`, and `game.renderer.shadowCacheMiB`. A script without a private data folder leaves the player's preferences alone.

## Checking parity

Three checks share the replay and digest machinery the engine already has.

**A route, without a window.** `route.play` takes `runner: "desktop"` beside `native` and `browser`. It runs the route in the engine, then starts the player on the sealed build with `--route`, and compares status, receipts and the recording, which carries the final digest. The report has one `native.*` check per field, as for the browser runner. The player also restores the recording and seeks to three earlier ticks and back, and fails if any digest differs.

```sh
./pe route.play --session ID --build BUILD --route walk --runner desktop --request-key walk-desktop
```

The same thing by hand, for an exported game:

```sh
./pe dev.route ./game --route walk
./game/dist/native/<project-id> --route ./game/routes/walk.json --report report.json
```

`report.json` holds `digest`, `tick`, `status`, `receipts`, `recording`, `checkpoints`, `restored` and `verdict`. The checks after the route play it about five times more. For a recording or a timing of a long route, set `"checks": false` in its file: the verdict is then `unchecked`. `pace` lists the median, 95th percentile and longest tick of every 600 ticks, or of as many as `"paceTicks"` says. A game that fills up slowly is judged by its last rows. `physics` in each row says what the bodies did in a tick of it, on average: the pairs that were near, touched, were measured or only carried along, what was too fast for the solver and had to be swept, the impacts that came of it, the pairs looked at to solve those, and the pairs swept again after them. `"threads": 1` computes the game on one thread. The digest stays the same, and the times then show the whole work of a tick. `"physicsAt": [440]` writes the bodies of tick 440 beside the report, as its scripts leave them to the physics. `physics-speed` steps them on without the game, so its first tick does what the game did, blow for blow. It prints the time of a tick and a fingerprint of where they end, so a change to the solver is measured in the crowd of a real fight within seconds: `scripts/with-env venom build targets/physics-speed --release`, then `physics-speed MOMENT.json 1 1 20` for the first tick, 20 times on one thread.

**A played session.** In a scripted window run, a `record` step writes the inputs so far with the digest they led to. Feeding that recording back as an inline route, with `expect.digest` set to the window's digest, shows that a headless run given only the window's inputs reaches the same state.

**The first launch.** For a game with an engine interface, `inspect` reports the time before the first frame under `startup.launch`. `firstFrameMs` counts from the start of the program. `stagesMs` splits it, in this order: `window`, `files` (reading and verifying), `world` (the simulation), `device`, `pipelines` (shader compilation), `scene` and `firstFrame`. `device` and `pipelines` are absent for planar games. `loadingFrameMs` is when the loading screen first appeared, or null if the pipelines were ready before it could. `startup.elapsedMs` is separate: it starts at the first frame and covers the wait for early materials.

The first launch of a game compiles its shaders, which takes most of that launch. The system keeps the result, so later launches skip it. The player keeps [part of it](#direct3d-12-and-its-shader-compiler) itself. On macOS the cache belongs to the bundle identifier: a new build of the same game with unchanged shaders starts quickly, and one with changed shaders, usually from an engine update or a material change, compiles again. Each profile compiles its own shaders. The player compiles them on all processor cores, so other heavy programs slow a first launch more than a later one. On macOS the compile runs ahead of default-priority work such as builds. The game waits only for the pipelines the opening world draws with, and the others [compile behind it](profiling.md#shader-compilation-at-startup). The NVIDIA driver on Windows keeps its cache by the name of the executable, so a renamed copy is a first launch again. On an RTX 4090 Laptop GPU, Echo's first frame then took 11 to 16 seconds, and under 3 with a cache. To repeat a first launch on macOS without clearing anything, start the player with `MTL_SHADER_CACHE_SIZE=0` in its environment.

**Shaders for later.** What the first picture does not need compiles on other threads while the game runs: the interface, glass and fading actors, clouds, water, smoke, the sky of the atmosphere and debris. The interface comes first: its shaders are asked for while the scene opens, and the opening does not wait for them. The others follow one after another once the first picture is shown, and only for effects that the game's files or scripts name. An effect that shows earlier waits for the rest of its shaders in that picture. `metrics.graphics.programs` in `inspect` gives `compiling`, how many are still open, and `awaited`, how many a picture after the first had to wait for.

**While it compiles.** The window answers from the moment the device is ready. On Windows it answers before that too, because the device opens on a thread of its own: the graphics driver needs one to three seconds, and more on a busy computer. It can be moved, resized and closed while the shaders compile on other threads, and other input is ignored until the menu. A game with [`waitForEarlyMaterials`](material-detail.md#load-held-items-early) shows its own `loading` interface, with `loading.ready` at 0 and the final `loading.total`. Other games show their icon, their name and a line that fills with the compiled shaders. This picture appears after 0.6 seconds, so that a start with everything in the cache goes from black straight to the game. It leaves out a name that the game's fonts cannot write, which the title bar still shows. The window is black before that, from its first moment. It opens before the game is read, 0.3 seconds after the start on an M3 Max. The level's geometry and first textures are created on another thread meanwhile. A first launch took 7 to 24 seconds on the machines measured. After 60 seconds the window title adds `still opening the graphics device`, or `still compiling shaders` with how many are ready, and standard error names what the graphics driver has not returned, again at twice that age and so on. The launch goes on, since a driver at work cannot be interrupted, and the window can still be closed. A `--script` run compiles before its first frame, so that its frame counts do not depend on the shader cache, and reports no `loadingFrameMs`.

**Another quality tier or display output.** Either needs a new renderer, which opens the same way: the window answers, the game stands still at its tick, and the interface comes back as it was. The choice is stored once its renderer works. If none opens for it, the last tier and output that worked come back, and the reason is listed in the errors of the player's report. A saved game or level that is asked for meanwhile loads right after.

**The test.** `tests/e2e/desktop_player.py` does all of this on a small game it authors: it exports natively and checks the folder against the web manifest, plays one route through the engine, the player and the live authoring run, plays in a window with scripted keyboard, controller and mouse input, checks that the mix is not silent, saves, launches again, continues the save, and replays each recording headless. It exports the game again with an icon, and on macOS as an application bundle, and checks the icon family, the manifest entry and that the player shows the game's icon. Then it exports `tests/fixtures/bell-yard` with `pe export --target native`, plays both its routes in the exported player against the headless runner, and plays it in a window with the mix captured. Last, it plays a positional continuous voice under `graphMix.spatial` and checks its pitch in the captured mix.

`tests/e2e/windows_export.py` checks an export for Windows without starting it. On a Mac it needs both players, exports one build for the Mac and for Windows and compares them: the content must be byte-identical. On Windows it checks the PC's own player. The Windows program must be a windowed x64 one that imports only system libraries, with the player's own sections unchanged and the game's icon and name added. A player with the wrong bytes, version or platform must be refused.

```sh
./scripts/with-env python3 -B tests/e2e/windows_export.py
```

`tests/e2e/desktop_windows.py` runs on Windows and asks Windows about an exported game. It starts it from cmd, both PowerShells and Git Bash and reads the text and exit codes, on a console, captured and in a file. It reads and closes the message box, reads the icon and the details as Explorer does, and starts the game with no shader cached while it asks whether the window answers. It also plays a route, a game whose name Windows reserves, and one in a path past 260 characters. `WINDOWS_GAME` runs the same checks on a game exported on another machine:

```sh
WINDOWS_GAME='C:\Games\bell-yard\bell-yard.exe' WINDOWS_DIGEST=DIGEST ./scripts/with-env python3 -B tests/e2e/desktop_windows.py
```

`DIGEST` is `status.digest` from `./pe dev.route tests/fixtures/bell-yard --route ring` on that machine.

`tests/e2e/desktop_backends.py` checks the [graphics backends](#graphics-backends) of an export. On Windows it plays the game on Vulkan and on Direct3D 12 with nothing added by hand, starts it again to see the cached shaders used, breaks each backend in turn and removes `dxcompiler.dll`. On any system it breaks every backend and checks that the player soon stops with the reasons.

`tests/e2e/desktop_lifecycle.py` closes an export in every way a player can: by its menu, by the window with and without a question, on a Mac by Command+Q and Quit in the Dock, and on both by signing out. It checks that the saves asked for just before are there, and that the game pauses when Windows says that the computer sleeps or when the controller in use is gone. It starts a game twice, and lets one fail to see what Continue does afterwards. Last, it moves the window and looks where the next start opens it. On Windows it runs on a desktop that nobody sees with Windows' own renderer, which takes about ten minutes. `LIFECYCLE_BACKEND=vulkan` takes the graphics card and one minute. On a Mac the game sends these requests to itself, through a small library that the test compiles with `cc`. That needs no permission and closes nothing else.

`tests/e2e/desktop_split.py` authors `tests/fixtures/split.venom` and plays it in the desktop player with the keyboard and a scripted controller. It checks the two side-by-side views, a controller joining as player two, the `P2` action names, rumble reaching only player two's controller, a cutscene that both have to skip, and the seat kept across an unplug. It needs `target/release/engine`.

`tests/e2e/desktop_stream.py` does the same for the 4,096-cell world of `tests/e2e/levels_stream.py`. It checks that every page and cell package is in `content/` with its web digest, plays a 1,500-tick walk headless and in the exported player, and plays the world in a window. The window run must cross cells without a level request, install pages and packages, draw far ground and stand-ins, and replay headless to its digest. A second run with one changed cell package still plays and replays. Both preview workers also draw the walk, complete from their first picture on.

```sh
./scripts/with-env python3 -B tests/e2e/desktop_stream.py --engine target/release/engine --client target/client
```

```sh
./scripts/with-env python3 -B tests/e2e/desktop_player.py --client target/client
./scripts/with-env python3 -B tests/e2e/desktop_player.py --client target/client --browser
```

`--browser` adds the Chromium runner to the route comparison. `DESKTOP_WINDOW=0` skips the part that opens a window, for a machine without a display. `DESKTOP_PLAYER` names another player binary and `DESKTOP_PROOF` a file for the JSON report.

### Scripted runs

`--script FILE` takes a JSON array of steps and exits after the last one. It ends at once with the reason if the build's scene does not open. `errors` in an inspection names everything that is missing in the picture. The test window uses ordinary stacking. The player ignores physical keyboard, mouse, focus and visibility changes during the run. It simulates cursor capture without hiding or locking the system pointer. If the graphics backend reports a fully covered window, scripted frames and captures continue into a texture at the same size. Interactive play still pauses when hidden. On macOS the run also holds a process activity, so App Nap cannot slow it. Each step runs when its `wait` is satisfied, and is echoed to standard error with the tick and phase. A step that waits longer than two minutes fails the run.

| Step | Effect |
| --- | --- |
| `{"wait": {"phase": "playing", "tick": 90, "frames": 5, "ms": 200, "node": "save"}}` | Any combination. `node` waits for an enabled interface node with that ID. Add `"windowMode":"windowed"` to wait for a completed window change, or `"streamed":true` to wait until the view has all its streamed cells, geometry pages and texture tiles. A step may take two minutes. `"within": 400` beside `wait` gives it that many seconds. |
| `{"key": "KeyD", "down": true}` | Key down or up. `tap` presses and releases. `typed` supplies text. `shift`, `control`, `alt` and `meta` set modifiers for one step. To hold a side across steps, press `AltRight`, for example, then release it with `{"key":"AltRight","down":false}`. |
| `{"pointer": "pointerdown", "x": 10, "y": 20, "button": 0}` | One pointer event in logical pixels. `click: [x, y]` moves, presses and releases. |
| `{"press": "save"}` | Click the middle of an interface node, by ID. |
| `{"wheel": 120, "x": 10, "y": 20}`, `{"motion": [dx, dy]}` | Wheel and relative mouse motion. |
| `{"pad": {"buttons": [1, 0], "axes": [0, 0, 0, 0]}}` | Controller state in the standard layout. `null` disconnects it. |
| `{"pads": [{"index": 1, "id": "B", "rumble": true, "buttons": [1], "axes": [0, 0, 0, 0]}]}` | Every connected controller. A controller missing from the list is unplugged. `rumble` gives it a motor, so rumble cues count as played. |
| `{"focus": false}`, `{"visible": false}` | Window focus and visibility. |
| `{"sleep": true}` | What a computer that goes to sleep does to the game. |
| `{"import": "file.json"}` | Hand the shell a recording file, as a drop would. |
| `{"swap": "path/to/build", "poseMode": "preserve", "params": {...}, "preview": false}` | Live-swap materials, models, scene, bytecode, interface and/or runtime parameters from another sealed build folder (`content/` or `app-<build>/`), resetting virtual-texture caches and rolling back automatically on error. With `"preview": true`, `"clearPreview": ["name"]` drops the preview of the listed parameters. |
| `{"rollback": true}` | Roll back the most recent desktop live swap to its previous sealed build and parameter values. |
| `{"redo": true}` | Apply the swap again that was rolled back last, with its parameter values. A new `swap` forgets the ones rolled back before it. |
| `{"inspect": "state.json"}` | Write the shell's state: phase, tick, digest, HUD, interface nodes, input, audio, persistence, timings. |
| `{"traceFrames": 4096}` | Keep 1,024 to 8,192 frames for the next trace and inspection. Set this before a long run so writes can wait until the run ends. |
| `{"trace": "frames.json"}` | Write the retained frames (default 1,024), main thread and graphics card, as a trace that `ui.perfetto.dev` or `chrome://tracing` opens. See [profiling](profiling.md#long-frames-in-the-desktop-player). |
| `{"record": "played.json"}` | Write `{tick, digest, recording}`. |
| `{"loseAudio": true}` | Drop the sound device, as unplugging it does. The player opens the default device again. |
| `{"loseDevice": true}` | Destroy the graphics device, as a driver reset does. The player must make a new one and go on. |
| `{"capture": "frame.png"}` | Write the next presented frame. |
| `{"capture":"turn.png","passes":["lit","direct","indirect","normal"]}` | Also write `turn.lit.png`, `turn.direct.png`, `turn.indirect.png` and `turn.normal.png` from the same committed 3D frame. |
| `{"fixedStep": true}` | Advance the simulation clock by one 60 Hz interval per frame, so writing a sequence of PNGs cannot skip gameplay ticks at normal playback speed. Save times, script deadlines and performance counters still follow wall time. Set it to `false` to resume real-time simulation. |
| `{"close": true}` | Ask the game to close, as the window's button does. |
| `{"exit": true}` | Close. |
| `{"kill": true}` | End the program at once with code 9. Nothing is saved, as after a crash. |

File names are relative to the script's folder.

### Record lighting passes together

Use one capture step for each output frame. This example records two successive ticks during play.

```json
[
  {"fixedStep":true},
  {"wait":{"tick":120}},
  {"capture":"a.png","passes":["lit","direct","indirect","normal","unlit","ao"]},
  {"capture":"b.png","passes":["lit","direct","indirect","normal","unlit","ao"]},
  {"exit":true}
]
```

The plain PNG includes the sky, post-processing and interface at display size. Sibling files show diagnostic shading on scene surfaces at the internal render size. Empty pixels can be black. `lit` is the shaded color before compositing, `unlit` is albedo, `normal` shows surface normals and `ao` shows material ambient occlusion. Other choices include `roughness`, `metallic`, `depth`, `shadow`, `velocity`, `bounce` and `specular`.

You can include screen effects in the same list. Use these views with one gameplay camera.

| Pass | Image |
| --- | --- |
| `ssao`, `contact` | Screen-space ambient visibility and contact shadow visibility. White means unoccluded. |
| `cloud`, `cloudTransmittance` | Filtered cloud radiance and transmittance. Clear air gives black radiance and white transmittance. |
| `linear` | Preview of the painted scene before temporal resolve, at internal resolution. |
| `history` | Preview of the resolved history before particle overlays, at the history resolution. This can be larger than the other views when upscaling. |

The PNGs for color buffers are exposure-adjusted previews. The player uses the committed camera, transforms and light data without advancing simulation or temporal history between views. Additional draws, readbacks and PNG encoding increase the time to record a frame. Use `fixedStep` for consecutive ticks and a separate uncaptured run for timing.

You can request all the views for one frame together. The desktop player groups shared channels, then reads back at most 128 MiB at a time, including row padding. It reads visibility once and reuses the coverage for later surface batches. For example, at 2560 × 1440, `lit`, `direct`, `indirect` and `normal` use two transfers of 112.5 and 56.25 MiB. The same request also works at 3840 × 2160. If a single attachment is too large, the error identifies the attachment and dimensions. In that case, reduce the capture viewport.

## How it is built

The renderer is in `packages/render`, which compiles for desktop targets as well as Wasm. The native graphics backends are in `ffi/wgpu`, which only the desktop links. `targets/player-desktop` holds everything a desktop host needs that a page gets from the browser: the window and event loop, the output device and controllers (all through SDL 3 in `ffi/sdl3`), the file loader, storage and the shells. Keeping those in their own package means they never enter the Wasm build, the notice for a web export does not grow, and the renderer has one implementation instead of a fork.

The page shell's responsibilities, and what replaces each one:

| Page | Desktop |
| --- | --- |
| Fetch the manifest and files, check digests, decompress | `bundle.blood` reads the folder, checks size and SHA-256, decodes Brotli-only files. |
| Worker that owns the game and renderer, messages to and from the page | `play_loop.blood` runs game and renderer on the main thread, handles in-place live swaps and rollbacks (materials, models, scene, program, UI and runtime params) with generation-fenced virtual-texture LRU page caching, and returns values and queued events. Requests the page posts between frames are queued and run between frames. |
| Canvas, device-pixel sizing, resolution scaling, context loss | Window surface at physical size, the same resolution governor, renderer recovery with a recovery save. |
| `requestAnimationFrame`, frame pacing, fixed 60 Hz steps from a time carry | Redraw requests with the same cadence and step logic in `play_window_stage.blood`. Wall-clock time only decides how many fixed steps to run. |
| Keyboard, pointer, wheel, pointer lock, gamepad polling, touch | Window events and raw mouse motion mapped to browser key codes and the standard controller layout in `device_input.blood`. |
| Shell state machine, menus, settings, rebinding, notices | `platform_controls.blood` and `play_ui_menu.blood`. |
| Web Audio graph, worklet for continuous sound | `sound_output.blood`: a software mixer on its own thread, ahead of the device callback. |
| `localStorage` and save generations | Files under the data folder, in `save_folder.blood` and `saves.blood`. |
| Download and file picker for recordings | A file in `recordings/`, and drag and drop. |
| Level streaming and background decoding | A loader thread. |
| Catalogue pages and cell packages of a [streamed world](streaming.md) | `streamed_cells.blood`: files read on other threads, installed between frames. |
| Visibility and focus | Window focus and occlusion events. |
| Accessibility mirror of the interface | `ffi/sdl3/c/pe_mac_host.c` for [macOS](#screen-readers), and none yet for Windows and Linux. |

Not replaced, because nothing on a desktop needs them or they belong to a page: the embedding API, sequences driven by a host page, the service-less page font loading and the touch button overlay.

## Screen readers

On macOS, VoiceOver, Switch Control, Voice Control and the zoom read the interface of the game through NSAccessibility. The player has no adapter for Windows or Linux yet. An author has nothing to add beyond [names and roles](portable-ui.md#input-and-accessibility).

- **What they get.** Every element with its name, description, role, place, state and position in a list, in reading order and with what holds it. Sliders and meters have a value, sliders can be set. Fields have their text, caret and selection, and can be read by character, word, line and paragraph. Elements that are scrolled out of sight are part of the list too.
- **What they can do.** Press, switch, choose, open and close, set a value, select text, move the focus and scroll. A slider also goes up and down by a step, and scrolling means bringing one element into sight. All of it becomes an interface event with the source `accessibility` and goes the way of a key or a click. Pressing something that is out of sight scrolls there first.
- **What they hear.** Changes of the focus, a name, a state, a value or a text, what comes and goes, and messages in elements with `role="status"`, `role="alert"` or `aria-live`. The system gets the words of a message with a priority: high for `assertive`, medium for `polite`. It has no report for an element that becomes disabled, so a reader learns that when it comes by.
- **What it costs.** The game leaves a pointer to a list that it has anyway, which takes less than a tenth of a microsecond a frame. It makes that list again only in frames in which the interface changes or moves, in about 0.2 µs for each element (0.1 ms for 500). An element that only moved, or stayed as it was, shares its words with the list from before. Nothing else happens before the first question of a reader, and it ends after 30 seconds without one. It goes on for as long as VoiceOver or Switch Control runs.
- **While the game stands still,** for example to load a level, every question of a reader waits. Reports of changes follow when the game goes on.

`packages/interface/src/tree_elements.blood` makes the list, and `accessibility.blood` beside it says what is in it. The desktop reads it there. A page, `inspect` and `ui.test` get the same as JSON, under the name `semantics`. `ffi/sdl3/c/pe_mac_host.c` hands it to macOS. `packages/interface/src/screen_reader.blood` describes it as the trees that Windows and Linux ask for. Nothing in the player passes those on yet.

**macOS** asks on the game's thread, between two frames, and wants its reports from there. While a reader asks, a frame gives it up to 8 ms, because it waits for every answer before its next question. Without that, a busy game answered about 50 questions a second. With it, it answered about 25,000 (small ones, from a thread in the player that stood in for a reader). An interface of 500 elements costs about 0.25 ms to compare, at most every 30 ms and only when it changed, and about 1 µs for each question about an element. A program that only waits for reports, as the zoom does, may ask nothing for a long time, and macOS doesn't say whether there is one. So the focus is still reported after the 30 seconds. The tests ask the elements in a hidden window as AppKit does, and `tests/e2e/desktop_lifecycle.py` does the same inside an exported game. Another program would need the permission to control the computer, so no test sees what arrives there.

No person has listened to a game with a real screen reader yet.

## Limits and what was checked

- Run and checked on macOS on Apple silicon with Metal: window, rendering, keyboard, mouse, a scripted controller, sound through the real device, saves, icons, the application bundle and the parity test above. A physical controller was not connected. Its events come through SDL 3 and the same mapping the scripted controller exercises.
- Windows 11 with an RTX 4090 Laptop GPU: an MSVC build ran the same checks on Vulkan: `tests/e2e/desktop_player.py --browser`, with its window, scripted input, saves, icons, sound and parity. A physical controller, HDR and exclusive fullscreen were not checked. The same checks also passed on Direct3D 12. The first start of each exported game compiles its shaders, which took 16 to 20 seconds on Vulkan and 25 to 34 on Direct3D 12. That was before the player showed its [loading screen](#checking-parity) during the compile, when Windows could call the window unresponsive. Later starts took one to three seconds. The loading screen, the windowed program, its message box and the `.exe` icon [were checked there later](platform-checks.md#exported-games). No game [exported on a Mac](#export-for-windows-from-a-mac) has run on Windows yet.
- Linux: [`--check`](cross-build.md#the-desktop-player) type-checks the player for it. It has not been linked or run.
- [Windows and Linux checks](platform-checks.md) lists how the player should choose its backend, surfaces and formats there, and what a person must check on each.
- An export is for one platform. A Mac exports for itself and Windows. The engine signs nothing in your name and makes no installer. The application bundle is macOS only.
- The shells are ports of the page shells as of 2026-12-18. Page-side work after that is not in the desktop shells until it is ported. Several controllers, local seats, rumble (with per-pad disconnect cancellation, pause suppression and platform diagnostics), cross-platform clipboard (macOS, Windows, Linux Wayland/X11), split-screen views, [streamed worlds](streaming.md), streamed music, positional clips in the spatial stream, live occlusion, and in-place live swaps with rollback and virtual-texture cache fencing are ported. These stay with the page: stereo headset views (WebXR), the touch button overlay, and the live inspector, which only the editor's development preview turns on.
- One game window. A monitor must offer a matching video mode for exclusive fullscreen.
- Network play is not part of this target.
- Before the game's files, the player is about 28 MB on a Mac, 36 MB on Windows and 40 MB for Windows from a Mac. The shader compiler adds 16 MB.
