# PsychoEngine agent setup

Use a signed build for your machine. The native `pe` program includes the Venom script compiler and runtime, MCP, a prebuilt WebGPU player, reusable templates, API schemas, the compiled plugins and the `psychoengine` skill. Creating games needs no Python installation. A WebGPU adapter is required for real-time rendering and in-engine films.

## From a published release

These commands are for a published release of [JackShort/PsychoEngine](https://github.com/JackShort/PsychoEngine). A local rehearsal has no public download URL. For a public release, use one of the following installers.

```sh
curl -fsSL https://github.com/JackShort/PsychoEngine/releases/latest/download/install.sh -o install.sh
sh install.sh
```

```powershell
Invoke-WebRequest -UseBasicParsing https://github.com/JackShort/PsychoEngine/releases/latest/download/install.ps1 -OutFile install.ps1
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

For a private repository, first sign in to GitHub CLI with read access to the release. In a new folder run the matching pair.

```sh
gh release download --repo JackShort/PsychoEngine --pattern install.sh
sh install.sh --private
```

```powershell
gh release download --repo JackShort/PsychoEngine --pattern install.ps1
powershell -ExecutionPolicy Bypass -File .\install.ps1 -PrivateRepo
```

Keep tokens in the GitHub CLI credential store. Use `PSYCHOENGINE_PRIVATE=1` in the environment when running later private installs or updates. Never put credentials in a project, shell history or an MCP configuration.

**Trust the installer only after checking its origin.** The release installer embeds the public key. It verifies a detached signature over the checksum list and verifies the exact versioned archive before extraction. For first use, compare the key with a separately reviewed copy. The installer itself is part of the initial trust decision. A running installation uses its existing installer and key for updates. A local rehearsal uses a separate disposable key.

The installer chooses a platform and the version it was built for. To select a specific release, supply a version such as `0.1.0`. Unix needs curl, OpenSSL and tar. On Windows use Windows PowerShell 5.1 or PowerShell 7. Windows refuses to run script files by default, so the command above allows this one file. By default the install root is `$XDG_DATA_HOME/psychoengine` or `~/.local/share/psychoengine` on Unix and `%LOCALAPPDATA%\PsychoEngine` on Windows. To change it, set `PSYCHOENGINE_HOME` to an absolute path before installing. Use `--no-path` or `-NoPath` to manage PATH yourself. Add the root's `bin` directory to PATH. Shell changes affect new terminals. First-party plugins compile directly into the workspace binaries (see [PLUGINS.md](../PLUGINS.md)).

## Connect an agent

```sh
pe doctor
pe version
pe skill
pe guide psychoengine
pe describe scene.patch
pe mcp
```

The `path` that `pe skill` returns names the skill's `SKILL.md`. Copy the directory that holds it to your agent's skills folder as `psychoengine`. For a Codex installation with the default location, set `SKILL_PATH` to that path and use the following commands.

```sh
mkdir -p "$HOME/.codex/skills"
cp -R "$(dirname "$SKILL_PATH")" "$HOME/.codex/skills/psychoengine"
```

Choose a new destination or review any existing skill before replacing it. Register a stdio MCP server named `psychoengine`. Point its command to the installed dispatcher if the agent host uses a separate PATH.

```json
{"mcpServers":{"psychoengine":{"command":"pe","args":["mcp"]}}}
```

Use `pe mcp --session ID` for a dedicated session. An unbound client can open one explicitly and pass the returned ID to subsequent calls. For direct tools use `--direct` and optionally `--no-output-schema`. Keep full output schemas for code-mode clients. Use `toolset.list` and `toolset.load` to narrow the working toolset.

## Start a game

```sh
pe project.create --path "$PWD/island" --template blank --key create-island
pe session.open --project "$PWD/island" --key open-island
# Set SID from the returned session field.
pe --session "$SID" scene.query --limit 8
pe --session "$SID" script.run build.venom --key first-pass
pe --session "$SID" build.create --key build-island
```

Write `build.venom` as a Venom script. It returns the operations to run. For a first read use:

```venom
@deterministic
pub fn run(_state: str, _input: str) -> Result<str, str> {
    .Ok(r#"{"calls":[{"op":"scene.query","args":{"limit":8}}]}"#)
}
```

Read `pe guide preview` to author and inspect visible changes—standard `render.capture`, `render.sweep`, and `view.diagnose` run natively on the bundled warm headless GPU worker without downloading Chromium. The first explicit browser operation (`backend: "browser"`, live dev browser, or browser film) prepares a private browser runtime on demand; `pe browser status`, `pe browser install`, and `pe browser verify` inspect or pre-stage it explicitly. See [browser runtime](browser-runtime.md) for offline configuration.

Open projects with absolute paths. Use unique request keys for writes and reuse a key only for an identical retry. Reconnect through `pe session.list` and `session.attach`. Merge a private branch and use `workspace.sync` before expecting changes on disk. Use `pe export "$PWD/island" --output dist/web` on the synchronized project or `export.web` for a session build. Exporting a game excludes the development control channel.

The project's history is in `.engine/venom.sqlite`. A step of a large project stores only the parts of it that changed. A project that an older engine saved keeps its old revisions as whole copies, which can take gigabytes. Run `pe --session "$SID" workspace.compact --key compact-1` once to shrink it. Every revision stays readable. Both the first new step of a large project and `workspace.compact` change the format of the history, and older engines then refuse to open the project.

Opening a project checks every piece of its history. Whether the pieces of an old revision still make what was saved is checked when somebody reads that revision, so a long history does not slow down every command. `pe --session "$SID" revision.check` reads all of them at once and names every damaged one under `damaged`. A damaged revision cannot be read, compared or gone back to, and the others stay as they are.

A project may also have a `.engine/journal.sqlite`, the history of a much older engine. The engine does not open or change it. It reads the project's files, so changes that were never synchronized to the files are only in that older history.

Each version of the engine compiles a game's scripts in a form of its own, and no other version can run them. So after an update or a rebuild:

- Previews are staged again by themselves, and a preview worker of the older player is replaced. `build.create` makes a new build, and playtests and new runs of a revision just work.
- An open run, a snapshot or a recording of a revision is played again from its inputs. It goes on if that leads to the same state. If not, or if its scripts were changed while it played, start a new run.
- An older build can't run in the engine or the desktop player any more. A call that names one says so. Make a new build of the revision with `build.create`. `export.web` still takes the older build, because that has its own web player.
- The engine and the players must come from the same source. `./scripts/build.sh` builds the engine and the web player, and `./scripts/native.sh` the desktop player. `build.create` and the exports refuse a player that can't run the scripts of this engine, and nothing uses a web player or a desktop player that [was built from other sources](native-player.md#a-player-from-other-sources).

Find the selected version's files in the `home` field of `pe doctor`. When running `./pe` from a source checkout instead of an installed release, `pe doctor` also reports a `checkout` section with `binaryStale`, `playerStale` and `nativePlayerStale`. The first goes by dates, the other two by the sources that each player was built from. Run `./scripts/build.sh` when `binaryStale` is true. It builds the engine, the web player and all plugins. Run `./scripts/wasm.sh web` when only `playerStale` is true: the web player is missing, or was built from other sources than this engine. Run `./scripts/native.sh` when `nativePlayerStale` is true. It builds the desktop player. The `examples/programs/lib` directory contains reusable Venom functions for scene creation, movement, characters, diagnostics and districts plus a JSX and CSS example. Copy only the helpers you need into your project.

`player.ready` tells whether the files of the web player are there, and `nativePlayer.ready` whether there is a desktop player and where. Neither is needed for the engine itself, so `ready` can be true without them.

See `pe api` for complete schemas, [the plugin guide](../PLUGINS.md) for the compiled plugins and [Fab](fab.md) for the consent and license workflow. Reference games and their acquired assets are separate from the engine.

## Manage versions

- `pe versions` shows installed versions, the active version and its rollback target.
- `pe install 0.1.0` selects a specific signed version. `pe update` resolves the latest stable release once.
- `pe rollback` verifies the previous version before switching. Old version directories remain available to running games and existing sessions.
- Inside a game, `pe pin 0.1.0` writes `.psychoengine-version`. `pe unpin` removes that pin. A missing version produces an error that identifies the required install. `PSYCHOENGINE_VERSION` selects an installed version for a shell. An existing session's recorded version takes precedence when its ID is supplied directly.
- For offline installation, set `PSYCHOENGINE_RELEASE_DIR` to an absolute path containing versioned `v0.1.0` asset folders. Each must contain its signed sums and target archive. A sibling `latest` file is only needed for `pe update`. The same verification applies.

On macOS and Linux the first shell installer needs access to standard system utilities. For later `pe install` and `pe update` calls the dispatcher appends the standard system directories when launching the installer. An agent with a restricted PATH can still use local releases. Private downloads also need `gh` on PATH.

### Audit an upgrade

The executable on PATH is the bootstrap launcher. It stays in place while running sessions use it. Each signed release supplies its own dispatcher through a `DISPATCHER` record containing the protocol, release version and SHA-256 of its CLI. The launcher reads the active version once, checks that release's dispatcher against the installed inventory, then hands version selection to it. Changing the single `active` file switches the dispatcher and default runtime together. An open MCP process keeps its existing engine until you reconnect.

Run `pe doctor` after an update. In `dispatcher`, `version` and `sha256` identify the dispatcher used for this invocation. The `runtime` field identifies the engine selected for your game. It can be older when a pin or session is in effect. The `bootstrapVersion` and `bootstrapSha256` fields describe the installed launcher. A true `bootstrapMatchesReceipt` means its bytes still match the local `bootstrap.sha256` recorded at setup. These checks detect local changes relative to the installation. The release signature is checked when acquiring the archive.

If an update stops before activation, retry it. The installer and rollback share a process lock that releases on exit. For a failed active dispatcher checksum, run `pe rollback` to verify and restore the previous release without starting the damaged one. The reply includes `recovered` when this recovery path runs. A missing or damaged rollback target leaves the selection unchanged.

For an installation that predates this protocol, run the current release's verified installer directly once. The original launcher has no handoff capability. If its updater already selected a newer runtime, `pe doctor` can report `dispatcher.adoptionRequired` until you complete this step. Let any older installer finish first. If Windows reports the original executable is busy, close the old `pe` processes and rerun the installer. After this migration normal updates and rollbacks can proceed with other sessions open. Older runtime versions still work but may omit dispatcher details from their own `pe doctor` replies.

### Keep an agent on the project's engine

The installed dispatcher selects an engine before starting the CLI or MCP server. It first checks for an existing session, then `PSYCHOENGINE_VERSION`, then the project's pin. Otherwise it uses the active installation. Run `pe version` inside the project to check the selected version. Run `pe versions` to check the global selection. Updating or rolling back the global selection leaves pins and existing sessions in place.

For example, a client working outside the game directory can save the following request as `open.json`. Replace the path with the absolute path to the game.

```json
{"project":"/work/island","requestKey":"open-island"}
```

Run `pe session.open --args open.json`. A positional project path, `--project`, inline JSON, a regular JSON file and JSON on standard input select the same project. For streamed JSON use `pe session.open -` or `pe session.open --args -`. A bare `-` after `script.run` or `script.submit` continues to mean Venom source.

Start a dedicated MCP server with `pe mcp --session ID` or `pe mcp --args session.json`, where the file contains `{"session":"ID"}` with the returned ID. An unbound server chooses its version at startup, before it can receive any project requests. Start it in the pinned game directory or select its version in the environment. Use separate server processes for games requiring different engines.
