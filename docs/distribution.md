# Building PsychoEngine releases on a Mac

The [install guide](install.md) describes the agent workflow and the intended release assets. GitHub hosts the source and release downloads. A Git push never triggers a build, publishes a plugin or creates a release.

## Unified release CLI (`all | engine | plugins | plugin`)

`./scripts/release.sh` dispatches four subcommands (omitting the subcommand defaults to `engine` for backward compatibility). Every subcommand supports `--dry-run` (zero Git commits, zero pushes, zero GitHub uploads and zero mutated tracked files) and requires explicit interactive confirmation before any real push or upload.

| Command | Purpose |
| --- | --- |
| `./scripts/release.sh engine [VERSION \| --bump patch\|minor\|major] [flags...]` | Verified engine binary build, plugin verification, signing, local install check and GitHub Release publication. |
| `./scripts/release.sh plugins [--dry-run] [--output DIR] [--repo OWNER/REPO]` | Validate, test and stage changed/unpublished plugins, update `index.json` + `CATALOG.md`, commit/push, upload unpublished plugin archives via `tools/release.py --upload`, update `catalog::OFFICIAL` in `crates/engine/src/packages/catalog.rs`, verify with `cargo test --locked -p engine --lib packages::tests` and push the pin commit. |
| `./scripts/release.sh plugin --id <id> [--dry-run] [--output DIR] [--repo OWNER/REPO]` | Same verified plugin pipeline scoped to one plugin `--id` (testing `<id>` plus impacted dependents), updating `index.json`/`CATALOG.md`, uploading `<id>-<version>.zip` to `<id>-v<version>` and pinning `catalog::OFFICIAL`. |
| `./scripts/release.sh all [VERSION \| --bump patch\|minor\|major] [flags...]` | Runs `plugins` first (publishing any unpublished plugins and pinning `catalog::OFFICIAL`), then runs `engine` on that updated commit so the released `pe` binaries ship cryptographically pinned to the newly published catalog in one command. |

### Tag-driven version bumps and `--dry-run` stamping

For `engine` and `all`, the version argument is optional:

- Pass an explicit version (e.g. `./scripts/release.sh engine 0.3.0`), pass `--bump patch|minor|major` to compute the next release from `origin`'s latest `vX.Y.Z` tag (falling back to `Cargo.toml` before the first tag), or omit both in an interactive TTY to choose from suggested patch/minor/major bumps.
- On a real release where the target version is newer than `Cargo.toml`, the driver automatically updates `[workspace.package].version` in `Cargo.toml`, refreshes `Cargo.lock` offline, verifies `--locked`, and commits and pushes the bump before building, signing and tagging—keeping `Cargo.toml` in sync with Git tags without manual edits.
- On `--dry-run`, `Cargo.toml`, `Cargo.lock` and Git history remain untouched: the driver stamps compiled binaries via the `PSYCHOENGINE_BUILD_VERSION` compile-time override in `crates/engine/build.rs` so the bumped version is verified and locally installed end-to-end with zero file or Git mutations.

## Rehearse locally

Use a checkout with Rust and the Wasm tools in [the build instructions](../README.md), Node, Python 3.9 or newer, OpenSSL, Clang and the [cross-build prerequisites](cross-build.md). Keep the locked crates in the local Cargo cache. The commands below create independent directories and leave the running games untouched.

```sh
./scripts/release.sh engine --bump minor --dry-run --target macos-arm64 --output target/one-platform
./scripts/release.sh engine 0.1.0 --dry-run --output target/four-platforms
./scripts/release.sh plugins --dry-run --output target/plugins-plan
./scripts/release.sh plugin --id ocean --dry-run --output target/ocean-plan
./scripts/release.sh all --bump minor --dry-run --target macos-arm64 --output target/all-plan
```

The second command includes both Mac architectures and the Linux and Windows x64 targets. Add `--bootstrap` once to fetch missing Rust standard libraries pinned by the release Mac's installed compiler. Use `--prerelease` on a dry run to check the prerelease path. The dry run signs with an ephemeral RSA key. Its installers only accept files from an explicit local release directory. The dry path never creates a tag, draft or upload.

The driver runs the source privacy checks, Rust and JavaScript suites, package and toolchain tests, native and Wasm builds, plugin catalog verification, archive creation and signature verification. On a native target it installs the actual archive into a fresh test home and checks the CLI with no developer tools on PATH. Standard output identifies the local folder. Its contents include the following items.

| File | What it verifies |
|---|---|
| `checked.json` | Completed test suites |
| `binaries.json` | Target executable format, linkage checks, hashes and host execution flags |
| `registry/checked-members.json` | Counts of inspected files inside each independent package archive |
| `registry/package-report.json` | Separately installable packages, grants, examples, group tests and player exports |
| `local-evidence-0.1.0.json` | Inventory, versioned archives, target notices and signed checksums |
| `result.json` | Completed runs, platform execution, license review items and any publication URL |

A current kit includes one precomputed transfer record for the exact packaged WebAssembly module. `pe cache warm` can verify it after installation. See [static player startup](startup.md) for digest checks and the cold path on an unbundled fork.

Only the files under `v0.1.0/` are release assets. These include `install.sh`, `install.ps1`, `signing-public.pem`, the platform archives, `SHA256SUMS` and `SHA256SUMS.sig`. The other folders are local working data. A cross-linked binary still requires testing on its target OS. See [third-party notices](release-licenses.md) for the exact meaning of the license fields.

Each platform archive carries the engine's MIT license, a target-specific inventory and the corresponding Symphonia sources. Check the extracted files against the [reviewed inputs](release-licenses.md) before signing. The exported player and independently installed first-party plugins carry their own notices. Keep the review materials and local trial receipts private.

### Historical local run on December 17 (dry03)

All four targets compiled. Apple Silicon was the only host tested. The local Mac installation verified 688 files. A separately signed upgrade fixture connected MCP, installed Phase and Ocean in a blank project and exported the Psychoscript game. Frame 62 showed input after 52 ticks. The same instance remained connected through the installation switch and was rediscovered at frame 246. The test rejected six invalid installation or rollback cases. This run used disposable keys. Production signing and dependency review remain open.

## Test an upgrade without a remote release

Use an Apple Silicon Mac for this paired fixture. Run the native and Wasm builds first. Supply an absolute path to a prepared [managed browser cache](browser-runtime.md). The fixture creates a second native binary for the previous version in a separate source tree. Both versions use the same player and an ephemeral signing key.

```sh
python3 -B scripts/release/trial.py target/previous
python3 -B tests/e2e/distribution.py prepare target/test-releases "$CACHE" target/install-proof --previous 0.1.0-rc.1
python3 -B tests/e2e/distribution.py browser target/test-releases "$CACHE" target/install-proof --previous 0.1.0-rc.1
```

The tests create an empty home, initialize MCP, create a blank game, verify the source registry, grant Phase and Ocean, confirm MCP reports the new tools, sample a wave, build a small interactive scene through Psychoscript, simulate it and export a standalone game. The browser check sends real input, compares the presented frame and simulation tick, rolls back while the game is running, attaches to the same instance, then tests the standalone export for development endpoints. It uses managed Node, Playwright and Chrome from the selected cache. Keep any session IDs, development captures and machine paths in the local proof folder.

The negative checks cover a missing project version, malformed selector, altered checksum, signature or package and a damaged rollback target. The previous active version must survive each failure.

## Publication procedure

Publication requires an explicit decision by the repository owner. Verify the intended commit on `main`, tested platforms and final [license inventory](release-licenses.md). Obtain a reviewed RSA public key in `scripts/release/signing-public.pem` and keep its matching private key outside the repository with owner-only permissions. Set `PSYCHOENGINE_SIGNING_KEY` to that absolute file path in the maintainer's shell. Key contents never belong in the source, archives, development session or agent configuration.

For an authorized publication, use `./scripts/release.sh engine --bump patch` (or `./scripts/release.sh all --bump minor` to publish pending plugins and pin `catalog::OFFICIAL` before cutting the engine release, or `./scripts/release.sh engine 0.3.0-rc.1 --prerelease` for a preview). To publish plugin releases without cutting a new engine binary, run `./scripts/release.sh plugins` or `./scripts/release.sh plugin --id <id>`. The driver checks the repository and signing identity, requires interactive confirmation and rebuilds locally. Production packaging fails on unresolved notice checks. For engine releases it bumps and pushes `Cargo.toml`/`Cargo.lock` when advancing the version, verifies the exact clean Git revision again, tags that revision, pushes only the tag, asks GitHub CLI to create the release and downloads the assets into a new folder. It verifies the signed set against the local public pin and original checksums. A prerelease leaves the latest stable selection unchanged.

If publication is interrupted after a tag push, inspect the tag and remote assets before taking further action. The driver refuses to move an existing tag. Keep the original receipts and signed files intact.

## Source checks

Run `python3 -B scripts/check-privacy.py --all` to check every reachable commit. The checker also reads the contents of ZIP, tar and gzip files. During a release rehearsal, the same check runs on every generated package and platform archive before signing. The repository includes optional pre-commit and pre-push checks. Enable them for a new checkout with `git config --local core.hooksPath scripts/git-hooks` after checking for existing custom hooks. Reference media, marketplace downloads, project state and signing credentials stay outside the distribution. The [plugin registry](../PLUGINS.md) uses independent versions, locks and permissions.
