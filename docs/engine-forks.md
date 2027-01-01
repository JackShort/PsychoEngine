# Project-specific engine revisions

`pe fork` snapshots source, a single project, its imported assets and its package lock. The editable copy is independent of the original checkout, other projects and repository remotes. An operator can qualify a different algorithm for one project while preserving the upstream build and export for rollback.

The command copies, hashes and compares files, and keeps receipts. It compiles and runs nothing, never clones repositories, downloads archives or changes a remote. You build and run the copies yourself, with the operating system privileges of your account. The project copy is an isolation boundary for revisions and data, with no operating system sandbox. Only a direct local CLI can operate on a fork. Project files, agent sessions, daemons and registry metadata cannot silently choose executables.

## Portable builds

Use `scripts/build.sh` to produce the native release and WebGPU player. This requires Python 3. The builder refuses a program that still holds a local path of the checkout, the compiler or the home folder. On macOS it also strips the program first. The launcher sets `ENGINE_HOME` to the running installation. Direct invocations can set that variable for custom layouts. Standard `bin` and `target` layouts locate resources relative to the executable.

`pe fork remap --path "$FORK" --verify-artifact FILE` looks for the same local paths, and those of the fork, in a program that you built there. Verify the current machine's source-path check against any additional locally compiled package binary with `python3 -B scripts/release_env.py verify FILE`. This checks known build roots only. It does not audit authored strings, private user data or third-party distribution rights.

## Trial workflow

From a complete source checkout, build the engine, then create a small project with [custom graphics passes](graphics.md) or substitute an existing project that has regression routes. Choose a new directory outside the project, either under the engine's `target` or outside the engine tree. The workspace contains private asset copies if the source project does. On Windows the path of the workspace may have 150 characters, since the linker there opens no file whose path reaches 260. The path of the project has no such limit.

```sh
python3 -B scripts/author.py tests/fixtures/graphics.venom --out "$PWD/target/trial-project"
export FORK="$PWD/target/trial-fork"
export PROJECT="$PWD/target/trial-project/graphics"
./pe fork init --path "$FORK" --project "$PROJECT"
./pe fork status --path "$FORK"
```

`$FORK/upstream` holds the untouched source, `$FORK/edit` the copy to change and `$FORK/project` the game. `--upstream DIR` takes the source from another checkout than the one of `pe`. `baseline.source` is the digest of the source and `candidate` that of `edit`.

Build the engine in `$FORK/edit` before you change anything there, export the game with it and run its regression routes. Then record this build. `--build` takes a name of your choice for it, such as the build ID of the export.

```sh
(cd "$FORK/edit" && ./scripts/build.sh)
./pe fork record-revision --path "$FORK" --build "$BUILD"
```

Use the returned `id` for `UPSTREAM`. The first pin must match the untouched upstream, so it is compared to itself. Take `PROOF` from the `proof` of the answer.

```sh
./pe fork qualify --path "$FORK" --reference "$UPSTREAM" --candidate "$UPSTREAM"
./pe fork pin --path "$FORK" --id "$UPSTREAM" --proof "$PROOF" --generation 0
```

Make source changes under `$FORK/edit`. Call `status` again and read `patch`. Build, export and test again, and record the new revision as `CANDIDATE`. Measure both builds in the order reference, candidate, candidate, reference with the same recording and view. `--trials` takes the samples of the four trials in milliseconds, where `a` is the reference and `b` the candidate, and `--delta` how much more time the candidate takes, in percent. `gpu` and `gpuMedian` are GPU time. Use `times` and `intervalMedian` for the frame interval when GPU timestamps are unavailable.

The optional `--max-regression` puts a percentage ceiling on that time. Where the two trials of one revision lie further apart than the ceiling, as on a graphics card that changes its clock, the comparison is undecided and does not qualify the candidate. Without a ceiling the command judges no times. It then qualifies a revision only against itself, as for the first pin. Another candidate gets `eligible:false` with the reason in `undecided`, and cannot be pinned.

```sh
./pe fork status --path "$FORK"
./pe fork record-revision --path "$FORK" --build "$NEW_BUILD"
./pe fork verify --path "$FORK" --id "$CANDIDATE"
./pe fork qualify --path "$FORK" --reference "$UPSTREAM" --candidate "$CANDIDATE" --max-regression 10 \
  --delta '{"deltaPct":{"gpuMedian":2.0}}' \
  --trials '[{"source":"a","gpu":[10.0,10.1]},{"source":"b","gpu":[10.2,10.3]},{"source":"b","gpu":[10.2,10.2]},{"source":"a","gpu":[10.0,10.1]}]'
./pe fork pin --path "$FORK" --id "$CANDIDATE" --proof "$NEW_PROOF" --generation 1
./pe fork rollback --path "$FORK" --generation 2
```

`pin` in the status has the active revision, the one before it, the history and the `generation`. Pinning replaces one `engine.lock` with this selection. An old generation, an altered snapshot, an altered receipt or a mismatched qualification fails before changing the selection. A rollback restores the prior selection. It never rewrites a project's saves. Edits remain available after rollback.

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
