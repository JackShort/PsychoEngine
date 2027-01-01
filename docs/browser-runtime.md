# Browser automation in PsychoEngine

The CLI provisions browser tools only when browser-specific authoring checks need them. Project creation, headless simulation, native GPU captures (`render.capture`, `render.sweep`, `view.diagnose` under default `backend: "auto"`), `pe-terrain` GPU erosion, builds, and static exports all work with zero browser downloads. The first explicit browser parity check (`backend: "browser"`), live browser development session, browser measurement, or browser film worker installs missing components on demand. An exported game uses the player's own browser.

```sh
pe browser status
pe browser install
pe browser verify
```

| Command | What it checks |
|---|---|
| `status` | Lists paths, selected providers, pinned sizes and missing download bytes. No network or cache writes. |
| `install` | Downloads missing managed components, checks their SHA-256 digests and verifies extracted files before committing each directory. It also checks existing managed trees. |
| `verify` | Verifies every managed file and framework link without downloading. Starts Node and imports Playwright. Run `render.capture` in a project to test actual GPU access. |

For automation, run `install` during machine setup and `verify` after switching to offline mode. Two controllers sharing a cache serialize installation. An interrupted transfer cannot activate a partial runtime. If verification reports a changed directory, move that version aside and repeat `install`. The runtime does not modify the installed engine. An older engine can keep its own pinned versions.

## Platforms and storage

The [resource lock](../packages/engine/src/browser/lock.json) covers Apple silicon and Intel macOS, Linux x86-64 and Windows x64. Each host downloads about 240–260 MB. Allow 1 GB of writable space for the runtime and staging. The Linux binaries need a glibc desktop environment with the browser's [system libraries](https://playwright.dev/docs/browsers#install-system-dependencies). A minimal container may lack those libraries. The CLI never runs a system package manager. WebGPU support still depends on the OS, GPU driver and available adapter.

| System | Default user cache |
|---|---|
| macOS | `~/Library/Caches/PsychoEngine/browser` |
| Linux | `$XDG_CACHE_HOME/PsychoEngine/browser` or `~/.cache/PsychoEngine/browser` |
| Windows | `%LOCALAPPDATA%\PsychoEngine\browser` |

## Overrides

The source CLI uses the same managed browser as an installed CLI. A separate Playwright cache is no longer an implicit override for `pe`. Use absolute paths and trusted files. A supplied executable or module replaces the corresponding managed component. Its provenance and compatibility belong to the operator. The CLI reports these entries as `explicit`.

| Variable | Effect |
|---|---|
| `PSYCHOENGINE_BROWSER_CACHE` | Sets the writable browser cache independently of the engine, project and service state. |
| `PSYCHOENGINE_BROWSER_AUTO_INSTALL=0` | Requires an explicit install before browser commands can use missing tools. |
| `PSYCHOENGINE_BROWSER_OFFLINE=1` or `PSYCHOENGINE_OFFLINE=1` | Disables runtime downloads. |
| `PSYCHOENGINE_BROWSER_ARCHIVES` | Uses this local directory instead of the network. Copy the three original archives for this host under the filenames at the ends of their URLs in `status`. The same hash and extraction checks apply. |
| `PSYCHOENGINE_NODE` | Selects a Node executable. Use Node 20 or newer. |
| `PSYCHOENGINE_PLAYWRIGHT` | Selects the local Playwright or Playwright Core `index.mjs` entry point. |
| `NODE_LIB` | Legacy module directory containing `playwright` or `playwright-core`. In this mode the CLI can use Node from PATH unless explicitly overridden. |
| `CHROMIUM` | Selects a Chromium-compatible executable. A headless-shell build supports offscreen runs only. |
| `HEADLESS=1` | Forces offscreen launches, even when a development request asks for a window. |
| `DEFAULT_GPU=1` | Leaves the GPU blocklist and the choice of a graphics backend to the browser. Otherwise the harness ignores the blocklist and requests Metal on macOS. Chromium always starts with `--enable-unsafe-webgpu`, since version 147 refuses every indirect dispatch without it. |

Offline example with a preloaded archive directory on macOS or Linux

```sh
export PSYCHOENGINE_BROWSER_CACHE="$HOME/.cache/pe-preview"
export PSYCHOENGINE_BROWSER_ARCHIVES="/opt/approved-browser-archives"
export PSYCHOENGINE_BROWSER_OFFLINE=1
export HEADLESS=1
pe browser install
pe browser verify
```

Windows PowerShell users can set the same variables with `$env:PSYCHOENGINE_BROWSER_OFFLINE = '1'` and `$env:HEADLESS = '1'`.

## Provenance and scope

Each managed component comes directly from its upstream host on demand. The executable embeds the distribution URLs, sizes and SHA-256 pins. The engine distribution and web exports exclude these third-party binaries.

- [Node.js 24.24.0](https://nodejs.org/dist/v24.24.0/) uses the [upstream checksums](https://nodejs.org/dist/v24.24.0/SHASUMS256.txt). The cache keeps the executable and [license and third-party notices](https://github.com/nodejs/node/blob/v24.24.0/LICENSE).
- [Playwright Core 1.62.1](https://www.npmjs.com/package/playwright-core/v/1.62.1) ships under Apache-2.0. Its cached package includes `LICENSE`, `NOTICE` and `ThirdPartyNotices.txt`.
- [Chrome for Testing 151.0.7922.34](https://googlechromelabs.github.io/chrome-for-testing/151.0.7922.34.json) is Google's automation build. Review the [Chrome terms](https://www.google.com/chrome/terms/) and the notices in the downloaded distribution. Use this [testing browser](https://developer.chrome.com/docs/automation-and-testing/chrome-for-testing) only with trusted content. When preparing an internal archive mirror, check the terms for each component before sharing copies.

The preview and development controllers use local Unix sockets or Windows named pipes. The development server serves static game content on loopback. Control requests travel over the separate private channel. The static export excludes the browser harness and development hooks.

## Verify a staged release

The optional test driver uses Python solely to orchestrate the check. Pass a staged CLI, its populated managed cache and a fresh output directory. The child CLI receives a clean home, an empty tool search path, a private service state and offline mode. The first command checks the cache and exports a capsule scene made from a blank project. The second checks cold and warm captures, discovery, read-only attachment, GPU frame observation and closure.
