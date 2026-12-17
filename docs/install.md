# PsychoEngine agent setup

Use a signed build for your machine. The native `pe` program includes the Psychoscript compiler and runtime, MCP, a prebuilt WebGPU player, reusable templates, API schemas, a plugin SDK and the `psychoengine` skill. Creating games needs no Rust or Python installation. A WebGPU adapter is required for real-time rendering and in-engine films.

## From a published release

These commands are for a published release of [JackShort/PsychoEngine](https://github.com/JackShort/PsychoEngine). A local rehearsal has no public download URL. For a public release, use one of the following installers.

```sh
curl -fsSL https://github.com/JackShort/PsychoEngine/releases/latest/download/install.sh -o install.sh
sh install.sh
```

```powershell
Invoke-WebRequest -UseBasicParsing https://github.com/JackShort/PsychoEngine/releases/latest/download/install.ps1 -OutFile install.ps1
.\install.ps1
```

For a private repository, first sign in to GitHub CLI with read access to the release. In a new folder run the matching pair.

```sh
gh release download --repo JackShort/PsychoEngine --pattern install.sh
sh install.sh --private
```

```powershell
gh release download --repo JackShort/PsychoEngine --pattern install.ps1
.\install.ps1 -PrivateRepo
```

Keep tokens in the GitHub CLI credential store. Use `PSYCHOENGINE_PRIVATE=1` in the environment when running later private installs or updates. Never put credentials in a project, shell history or an MCP configuration.

**Trust the installer only after checking its origin.** The release installer embeds the public key. It verifies a detached signature over the checksum list and verifies the exact versioned archive before extraction. For first use, compare the key with a separately reviewed copy. The installer itself is part of the initial trust decision. A running installation uses its existing installer and key for updates. A local rehearsal uses a separate disposable key.

The installer chooses a platform and the version it was built for. To select a specific release, supply a version such as `0.1.0`. Unix needs curl, OpenSSL and tar. On Windows use Windows PowerShell 5.1 or PowerShell 7. By default the install root is `$XDG_DATA_HOME/psychoengine` or `~/.local/share/psychoengine` on Unix and `%LOCALAPPDATA%\PsychoEngine` on Windows. To change it, set `PSYCHOENGINE_HOME` to an absolute path before installing. Use `--no-path` or `-NoPath` to manage PATH yourself. Add the root's `bin` directory to PATH. Shell changes affect new terminals.

## Connect an agent

```sh
pe doctor
pe version
pe skill
pe guide psychoengine
pe describe scene.patch
pe mcp
```

Copy the directory returned by `pe skill` to your agent's skills folder as `psychoengine`. For a Codex installation with the default location, use the following commands with the path from that response.

```sh
mkdir -p "$HOME/.codex/skills"
cp -R "$SKILL_PATH" "$HOME/.codex/skills/psychoengine"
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
pe --session "$SID" script.run build.psy --key first-pass
pe --session "$SID" build.create --key build-island
```

Write `build.psy` as a Psychoscript function body. For a first read use `return await call("scene.query",{limit:8})`. Read `pe guide preview` to author and inspect visible changes. The first browser operation prepares a private runtime on demand. `pe browser status` reports availability and download requirements. Use `pe browser install` and `pe browser verify` to prepare it explicitly. See [browser runtime](browser-runtime.md) for offline configuration.

Open projects with absolute paths. Use unique request keys for writes and reuse a key only for an identical retry. Reconnect through `pe session.list` and `session.attach`. Merge a private branch and use `workspace.sync` before expecting changes on disk. Use `pe export "$PWD/island" --output dist/web` on the synchronized project or `export.web` for a session build. Exporting a game excludes the development control channel.

See `pe api` for complete schemas, `pe guide packages` for independently installed plugins and [Fab](fab.md) for the consent and license workflow. Reference games and their acquired assets are separate from the engine.

## Manage versions

- `pe versions` shows installed versions, the active version and its rollback target.
- `pe install 0.1.0` selects a specific signed version. `pe update` resolves the latest stable release once.
- `pe rollback` verifies the previous version before switching. Old version directories remain available to running games and existing sessions.
- Inside a game, `pe pin 0.1.0` writes `.psychoengine-version`. `pe unpin` removes that pin. A missing version produces an error that identifies the required install. `PSYCHOENGINE_VERSION` selects an installed version for a shell. An existing session's recorded version takes precedence when its ID is supplied directly.
- For offline installation, set `PSYCHOENGINE_RELEASE_DIR` to an absolute path containing versioned `v0.1.0` asset folders. Each must contain its signed sums and target archive. A sibling `latest` file is only needed for `pe update`. The same verification applies.
