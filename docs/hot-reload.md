# Desktop Player Live Hot-Reload Dev Loop

PsychoEngine includes a sub-second live hot-reload workflow for the native desktop player (`targets/player-desktop`, macOS & Linux) powered by Venom's `--dev --hot-swap` runtime export and single-definition `--emit patch-dylib --patch-def <FQN>` patching (`std.hot_swap` / `pe_script.HotPatchSession`).

## How It Works

1. **Resident `--dev --hot-swap` host (`target/hot/psychoengine-player-hot`)**:
   - Built once with `BLOOD_DEV_CC=libllvm`, `--dev`, `--hot-swap`, `--fp-strict`, `--lto off`, using an **isolated compiler store (`--slot hot`)** so stock `player`, `main`, and `test` build slots are never disturbed while sharing `$BLOOD_CACHE_DIR/objs`.
   - `--hot-swap` builds a `HostExport` binary exporting the Blood runtime and host symbols plus an atomic function-pointer dispatch slot (`@__blood_hs_slot_*`) and 64-bit canonical ABI `sig_hash` descriptor for every `@hot_swappable` function.
2. **Sub-second single-definition patch `.dylib`/`.so` (`--emit patch-dylib`)**:
   - On file save (or explicit `scripts/hot.sh patch --def <FQN>`), `scripts/hot_reload.py` compiles **only** the edited `@hot_swappable` definition into a ~50 KB `.dylib`/`.so` (zero relink of the ~88 MB desktop player executable!) using a lightweight zero-arg closure anchor (`--patch-entry pe_player_desktop.hot_reload_patch_anchor`, automatically falling back to `pe_player_desktop.main` for unanchored definitions).
   - Writes `<session>/current.json` atomically (`tmp` + `os.replace`) with a unique per-generation dylib path so `dlopen` never aliases a previously loaded image.
3. **Safe live swap & instant rollback (`targets/player-desktop/src/hot_reload.blood`)**:
   - Opt-in via `PE_HOT_RELOAD_DIR=<DIR>` or `--hot-reload <DIR>` (`--hot-reload=<DIR>`).
   - Verifies exact 64-bit ABI `sig_hash` equality BEFORE mutating any dispatch slot, swaps atomically, writes an atomic `<session>/status.json` receipt, and supports instantaneous LIFO rollback (`scripts/hot.sh rollback`).
   - On compile errors, malformed publications, missing slots, or ABI signature drift, logs a clear diagnostic and **keeps the resident player process alive on the previous working generation**.

## Zero-Cost Dormancy

- **Normal builds (`scripts/native.sh`, `scripts/build.sh`, `player-web`)**: omit `--hot-swap`, so `@hot_swappable` emits 0 dispatch trampolines, 0 global constructors, and 0 exported hot-swap tables.
- **Normal runs (no `PE_HOT_RELOAD_DIR` and no `--hot-reload*` flags)**: `hot_reload_requested()` returns `false` in O(1) with 0 background threads, 0 GPU allocations, and 0 heap allocations.

## Quickstart

```sh
# 1. Build the resident --dev --hot-swap desktop player host once (isolated --slot hot)
./scripts/hot.sh build

# 2. List all @hot_swappable slots compiled into the host
./scripts/hot.sh slots

# 3. Launch the resident player and watch targets/player-desktop/src for edits
./scripts/hot.sh watch -- <optional psychoengine-player args...>

# 3b. Headless resident probe loop (ideal for scripts & CI)
./scripts/hot.sh watch --probe

# 4. Scripted single-shot live patch & atomic rollback
./scripts/hot.sh patch --def pe_player_desktop.hot_reload_probe_value --wait-status
./scripts/hot.sh rollback --wait-status
./scripts/hot.sh status
```

### Adding `@hot_swappable` to Your Own Functions

Annotate any top-level non-inlined function you want to live-patch:

```blood
@hot_swappable
pub fn tune_camera_spring(stiffness: f32, damping: f32) -> f32 {
    stiffness * 0.85f32 - damping * 0.1f32
}
```

- Rebuild the resident host once after adding a new `@hot_swappable` annotation or changing its parameter/return signature (`./scripts/hot.sh build --force`).
- Body-only edits thereafter hot-patch live with zero restart.
- For sub-second (~0.5 s) reload latency on a hot loop of functions, reference them from a zero-argument anchor function (such as `pe_player_desktop.hot_reload_patch_anchor` or a custom `--patch-entry my_ns.my_anchor`); unanchored functions still hot-patch automatically via full-graph fallback.

### Host CLI Flags & Environment

| Flag / Env | Description |
| :--- | :--- |
| `PE_HOT_RELOAD_DIR=<DIR>` | Enable background hot-patch watcher on `<DIR>/current.json` during any normal player session. |
| `--hot-reload <DIR>` / `--hot-reload=<DIR>` | CLI equivalent of `PE_HOT_RELOAD_DIR` (stripped via `HotReloadFilteredEnv` before `run_desktop_entry()`). |
| `--hot-reload-poll-ms <N>` | Watcher poll interval in ms (default `50`, clamped `10..5000`). |
| `--hot-reload-list` | Print JSON listing all registered `@hot_swappable` slots & 64-bit `sigHash` values and exit 0. |
| `--hot-reload-probe` | Run headless resident probe host exercising built-in `@hot_swappable` hooks. |
| `--hot-reload-stdin` | Interactive line protocol (`eval`, `poll`, `slots`, `apply <fqn> <path>`, `rollback`, `quit`) for probe mode. |

## Measured Timings (Apple Silicon macOS arm64, `venom-v18`)

Measured directly against the full 15-plugin `pe_player_desktop.main` desktop player:

| Step | Wall Time | Compiler / Swap Time | Artifact Size |
| :--- | :--- | :--- | :--- |
| Cold `--dev --hot-swap` host build (`BLOOD_DEV_CC=libllvm`, `--slot hot`) | 111.0 s | — | 88.8 MB |
| Warm 1-line edit full host relink (`--dev --hot-swap`) | 7.25 s | — | 88.8 MB |
| Warm 1-line edit hot-patch (`--patch-entry pe_player_desktop.hot_reload_patch_anchor`) | **0.58 s** | 292 ms compile / 111 ms `dlopen`+swap | 50 KB |
| Warm sibling hot-patch (`hot_reload_probe_banner`, string allocation) | **0.38 s** | 265 ms compile / 115 ms `dlopen`+swap | 50 KB |
| Atomic live LIFO rollback (`scripts/hot.sh rollback`) | instant | **17 µs** | 0 B |

## Platform Support

- **macOS (`macos-arm64`) & Linux (`linux-x64`, `linux-arm64`)**: Full live `--hot-swap` + `--emit patch-dylib` support.
- **Windows / WebAssembly**: Venom `--emit patch-dylib` currently targets POSIX Mach-O/ELF hosts; `scripts/hot_reload.py` exits with a clear diagnostic on unsupported hosts while normal desktop/web builds remain unaffected.
