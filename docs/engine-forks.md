# Project-specific engine revisions

`engine fork` snapshots source, a single project, its imported assets and its package lock. The editable copy is independent of the original checkout, other projects and repository remotes. An operator can qualify a different algorithm for one project while preserving the upstream build and export for rollback.

This operation compiles and runs trusted local source. Cargo is offline with a locked dependency graph, and the command never clones repositories, downloads archives or changes a remote. Build scripts have the operating system privileges of the calling account. The project copy is an isolation boundary for revisions and data, with no operating system sandbox. Only a direct local CLI can operate on a fork. Project files, agent sessions, daemons and registry metadata cannot silently choose executables.

## Portable builds

Use `scripts/build.sh` to produce the native release and WebGPU player. This requires Python 3. The builder remaps Rust source paths for the engine, package cache, toolchain and target directory. The macOS release also strips linker records on a copy before verification. The launcher sets `ENGINE_HOME` to the running installation. Direct invocations can set that variable for custom layouts. Standard `bin` and `target` layouts locate resources relative to the executable.

Fork toolchains with `sourcePaths:"remap1"` apply the same checks to the copied CLI and player before writing a revision receipt. The independent SDK packager checks the trace executable too. Existing revisions retain their original bytes. Verify the current machine's source-path check against any additional locally compiled package binary with `python3 -B scripts/release_env.py verify FILE`. This checks known build roots only. It does not audit authored strings, private user data or third-party distribution rights.

## Trial workflow

From a complete source checkout, build the engine, then create a small project with [custom graphics passes](graphics.md) or substitute an existing project that has regression routes. Choose a new directory outside the project, either under the engine's `target` or outside the engine tree. The workspace contains private asset copies if the source project does. On Windows the path of the workspace may have 150 characters, since the linker there opens no file whose path reaches 260. The path of the project has no such limit.

```sh
python3 -B scripts/author.py tests/fixtures/graphics.psy --out "$PWD/target/trial-project"
export FORK="$PWD/target/trial-fork"
export PROJECT="$PWD/target/trial-project/graphics"
./engine fork init "$FORK" --project "$PROJECT"
./engine fork status "$FORK"
```

Read `baseline.source` and assign that complete SHA-256 to `SOURCE`. The first run compiles native and WebAssembly code under a workspace-specific target directory. It uses the locally cached Rust dependencies, wasm-bindgen and the WebGPU player build profile. It verifies the export and every native regression route.

Cargo creates the workspace's `cache` directory on the first build. After all builds finish, tagged compiler intermediates can be reclaimed with `cargo clean --offline --target-dir "$FORK/cache"` from the source workspace. Only use that command on an existing, Cargo-tagged build directory for this fork. Keep the revision, source, project and verification folders. Older caches may lack Cargo's tag, so leave them in place if Cargo declines cleanup. Opening a fork after a cleanup revalidates its pinned sources and the next build repopulates the cache.

```sh
./engine fork build "$FORK" --source upstream --expect "$SOURCE"
```

Use the returned `id` for `UPSTREAM`, then take `proof` from the comparison if `eligible` is true. The first pin must match the untouched upstream. Run commands one at a time as each receipt supplies the next input.

```sh
./engine fork compare "$FORK" --id "$UPSTREAM" --route clock --frames 96
./engine fork pin "$FORK" --id "$UPSTREAM" --proof "$PROOF" --generation 0
./engine fork run "$FORK" --expect "$UPSTREAM" --route clock
```

Make source changes under `$FORK/edit`. Call `status` again. Read `patch` and assign `candidate` to `EDIT`. Compare to the active revision. The optional `--max-regression` puts a percentage ceiling on median GPU time, using frame interval when GPU timestamps are unavailable. The comparison reports the decision. Where the two trials of one revision lie further apart than the ceiling, as on a graphics card that changes its clock, `withinBudget` is `null`, `undecided` says why, and the comparison does not qualify the candidate. Without a ceiling the operator reviews timings before pinning.

```sh
./engine fork status "$FORK"
./engine fork build "$FORK" --source edit --expect "$EDIT"
./engine fork verify "$FORK" --id "$CANDIDATE"
./engine fork compare "$FORK" --id "$CANDIDATE" --route clock --frames 96 --max-regression 10
./engine fork pin "$FORK" --id "$CANDIDATE" --proof "$NEW_PROOF" --generation 1
./engine fork run "$FORK" --expect "$CANDIDATE" --operation verify
./engine fork rollback "$FORK" --generation 2
```

`status.active` reports the absolute CLI, project, home, state and export paths. Pinning atomically replaces one `engine.lock` recording the selection, project, package lock, save schema and history. An old generation, altered snapshot, altered compiled player, incompatible version or mismatched qualification fails before changing the selection. State paths are revision-specific. A rollback restores the prior selection and its original export. It never rewrites a different project's saves. Edits remain available after rollback.

## Verified local run

The test client changed only the bloom filter in the isolated renderer. The upstream and edited browser builds used different Wasm modules and produced visibly different captures. Each pair matched within the same version. Native and Wasm checkpoint digests survived restore, seek, pin and rollback.

| Standard 1280 × 720 | Original | Modified |
|---|---:|---:|
| Web export | `67067d3061cf07abc4ed` | `ca4f08623c252e3496ee` |
| GPU samples | 192 | 192 |
| Median GPU time | 2.818 ms | 2.687 ms |
| p95 GPU time | 4.588 ms | 4.456 ms |
| Median frame interval | 8.30 ms | 8.30 ms |
| Estimated GPU memory | 88,477,756 bytes | 88,477,756 bytes |

This short ABBA run checks comparison mechanics. It does not establish a sustained speedup. Both builds used a fixed view of the same recording. The final tick remains on screen for the samples beyond the short route.
