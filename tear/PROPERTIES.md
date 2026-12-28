# PsychoEngine Verification Properties (`packages/pe-verify` & `tear/`)

Every property-based test (`P-*`) and model-based test (`M-*`) in PsychoEngine's Pure-Venom verification suite (`packages/pe-verify`, `caps: []`, zero `unsafe`, zero FFI) and web runtime suite (`tear/web/`) carries a stable property ID. Every assertion and fail-first `verify.breaks` mutation gate maps directly back to this registry.

The Pure-Venom suite runs on Venom's native `pkg/verify` (exhaustive BFS finite-state model checking, ShortLex shrinking PBT, fail-first `verify.breaks` mutation gates), `std.sync.SimPool` multi-actor concurrent rounds, and `std.fuel.run_metered` watchdogs, PLUS the live 15-`WorldPlugin` `world.Run.start_with` + 22-`AuthorPlugin` `AuthorCtx` Cross-Plugin Gauntlet.

## Running

```sh
# Full Pure-Venom Tear gate (pe-verify + pe-examples + pe-kits + tear/web)
tear/check.sh

# Pure-Venom pe-verify models & properties directly via Venom
tear/run.sh
tear/run.sh --test M-STORE
tear/run.sh --plant-bug          # runs all 8/8 fail-first verify.breaks mutation checks
tear/run.sh --list
tear/run.sh --replay <bt1_...>

# Or directly via scripts/with-env + venom
./scripts/with-env venom --db target/venom-db check --all-errors packages/pe-verify
./scripts/with-env venom --db target/venom-db test --release packages/pe-verify

# Web/JS Tear models
(cd tear/web && npx tear test --runs 50)
```

---

## M: Stateful & Concurrent Model-Based Tests (`packages/pe-verify/src/` & `tear/web/`)

### 1. Authoring Store, Live Edit, Jobs, Transport & MCP

#### `mbt_store` (`packages/pe-verify/src/mbt_store.blood`, exhaustive BFS + stateful trace + `SimPool` 2-actor CAS + `store-drop-conflict`)
| ID | Property |
| --- | --- |
| `M-STORE-1` | Explicit stale `base` revisions on live sessions MUST be rejected (`revision_conflict`) and never commit; `tx.stage`/`tx.commit` races reject cleanly. |
| `M-STORE-2` | Every committed head revision passes validation with zero corrupt writes; replaying any `requestKey` returns the exact prior receipt while mutated payloads fail with `request_key_mismatch`. |
| `M-STORE-3` | Concurrent round CAS exclusivity (`std.sync.SimPool`): two simultaneous writes against the same base revision can never both advance head; `revision.revert` restores exact pre-edit snapshots on unconflicted commits and rejects conflicting earlier reverts with `merge_conflict`. |
| `M-STORE-4` | Session-close fencing: a closed session MUST be rejected (`session_closed`) on mutating ops (`scene.patch`, `workspace.sync`). Negative control `store-drop-conflict` proves lost-update regressions fail the BFS gate. |
| `M-STORE-5` | `workspace.sync` never leaves a wedged pending-checkout intent behind at quiescence. |
| `M-STORE-6` | Request-key idempotency: identical replay returns the prior receipt and revision; mutated payload under the same `requestKey` fails with `request_key_mismatch`. |

#### `mbt_daemon_mcp` (`packages/pe-verify/src/mbt_cinema_render_pkg_daemon.blood`, exhaustive BFS + `SimPool` + `std.fuel.run_metered` + `mcp-drop-tool-sync`)
| ID | Property |
| --- | --- |
| `M-DAEMON-1` | Unqualified MCP `tools/list` never wedges after the active session is closed externally; stale active session state clears cleanly. |
| `M-DAEMON-2` | Dynamically loaded MCP toolset domains (`branch`, etc.) remain exposed while the active session is open and clear when the session closes (negative control: `mcp-drop-tool-sync`). |
| `M-DAEMON-3` | MCP `resources/list` never wedges across concurrent session lifecycle transitions and edits. |
| `M-DAEMON-4` | Metered background jobs complete deterministically under `std.fuel.run_metered` and terminate runaway loops fail-closed on fuel exhaustion. |

---

### 2. Multiplayer Networking, Relay & Web Network Session

#### `mbt_network` (`packages/pe-verify/src/mbt_network.blood`, real `pe_network.Room` + `RelayRouter` + exhaustive BFS + `net-stale-gen`)
| ID | Property |
| --- | --- |
| `M-NET-1` | Seat exclusivity and active-peer cap: distinct seats are never owned by the same client, and active peers never exceed room capacity. |
| `M-NET-2` | Generation fencing: peer generations are strictly monotonic across reconnects, disconnected/stale-generation inputs are rejected (negative control: `net-stale-gen`). |
| `M-NET-3` | Rollback/resimulation convergence: settled `Room.advance(1, true)` converges all active peers under dynamic `Impairment` (`latency`, `jitter`, `loss`, `retry`) and reconnects. |
| `M-NET-4` | `RelayRouter` room open/attach/forward operations reject invalid auth tokens fail-closed without corrupting live rooms. |
| `M-NET-5` | `RelayRouter` live room count never exceeds `max_rooms` and always matches opened room count. |
| `M-NET-6` | Relay CORS security headers (`pe_network.security_headers`) allow configured origins (`Access-Control-Allow-Origin` + `Vary: Origin`) and isolate unauthorized origins (`Cross-Origin-Resource-Policy: same-origin`). |

#### `web-network-codec` (`tear/web/network_codec.tear.ts`, `tear/web/`)
| ID | Property |
| --- | --- |
| `M-NETCODEC-1` | `decodeBinaryDelta` / `decodeBinaryBaseline` are atomic: truncated or malformed frames reject cleanly without wiping or polluting existing client baselines or `state.names`. |
| `M-NETCODEC-2` | Valid baseline + delta streams (including 32-bit `BIT_POS_DELTA` wrapping and component removal/replacement) reconstruct exact quantized positions and components. |

---

### 3. World Simulation, Physics, Streaming Levels, NPC Claims & SDK

#### `mbt_world_sim` (`packages/pe-verify/src/mbt_world_sim.blood`, real `pe_npc` + real `world.Run` + `SimPool` 1T==4T + `world-skip-spot-cap`)
| ID | Property |
| --- | --- |
| `M-WORLD-1` | Real `pe_npc` spot claims respect per-spot capacity limits (`spot_one` cap 1, `spot_two` cap 2), forbid duplicate holders, and expire leases cleanly on tick advance (negative control: `world-skip-spot-cap`). |
| `M-WORLD-2` | Real `world.Run` seek/rewind determinism: revisiting any tick `0..=horizon` reproduces the bit-exact recorded state digest. |
| `M-WORLD-3` | Recording/snapshot replay equivalence: restoring into independent runs and advancing stays bit-exact. |
| `M-WORLD-4` | `Run.fork(tick)` produces a bit-exact independent prefix branch at the forked tick. |
| `M-WORLD-5` | `Physics.snapshot_json` / `Physics.fingerprint` round-trip determinism and `SimPool` 1T == 4T physics digest invariance hold across all steps. |

---

### 4. Asset Pipeline, Cookers, Importers & Plugin Packages

#### `mbt_packages` (`packages/pe-verify/src/mbt_cinema_render_pkg_daemon.blood`, exhaustive BFS + `SimPool` + `pkg-skip-tamper-check`)
| ID | Property |
| --- | --- |
| `M-PKG-1` | Tampered digests or missing permission consents are always rejected fail-closed (negative control: `pkg-skip-tamper-check`). |
| `M-PKG-2` | Dependency closure holds in both project and global lockfiles (`counter` installed implies dependency `helper` is present). |
| `M-PKG-3` | Concurrent two-actor BLAKE3 verification & lockfile rounds on `SimPool` never corrupt validity. |
| `M-PKG-4` | Rollback restores a clean valid lockfile state with no dangling dependencies. |

---

### 5. Renderer State, Shadow Caching, Culling, Residency & Adaptive Quality

#### `mbt_render` (`packages/pe-verify/src/mbt_cinema_render_pkg_daemon.blood`, real `pe_render` + exhaustive BFS + `render-skip-dirty-cascade`)
| ID | Property |
| --- | --- |
| `M-RENDER-1` | Real `pe_render.CascadeCache` dirty-state invalidation: static, dynamic, or sun-direction changes are never skipped as clean cache hits (negative control: `render-skip-dirty-cascade`). |
| `M-RENDER-2` | Real `pe_render.ShadowPolicy` + `ShadowBudget` memory budget stays bounded within caps and `has_static_texture` flags remain consistent with allocated caches. |
| `M-RENDER-3` | Real `pe_render.PageResidency` tracks exact used vertex/index counts, never produces overlapping allocations, and never evicts `RESIDENCY_HOLD`-protected pages. |
| `M-RENDER-4` | Real `pe_render.LampTiles` quadtree buddy atlas allocator produces strictly non-overlapping tiles and conserves exact atlas texel area (`live + free == edge^2`). |

---

### 6. Portable UI Compiler, Layout, Tree Diffing, Input & Accessibility

#### `mbt_ui_state` (`packages/pe-verify/src/mbt_ui_state.blood`, real `interface.Surface` + `pe_ui` + exhaustive BFS + `ui-stale-text-node`)
| ID | Property |
| --- | --- |
| `M-UI-1` | Real `interface.Surface` incremental tree node IDs, texts, visibility, and layout bounds match a fresh `Surface` rebuild (negative control: `ui-stale-text-node`). |
| `M-UI-2` | Focus always points to a valid visible focusable in-scope non-disabled node, and open modal dialogs trap `tree.tabs_indices()` strictly within modal scope. |
| `M-UI-3` | Hit-testing consistency: every visible pickable node with non-empty clipped bounds hits at its clipped center and misses outside `bounds`. |
| `M-UI-4` | `Surface.snapshot()` / `Surface.restore()` reproduces bit-exact `Surface.digest()`, and `pe_ui` `PEUI` v1 + `PUI0001` snapshot/encode round-trips deterministically. |

---

### 7. Cinema, Headless Runner, Cross-Plugin Gauntlet & Web Runtime

#### `mbt_cinema_runner` (`packages/pe-verify/src/mbt_cinema_render_pkg_daemon.blood`, real `pe_cinema` + real `world.Run` + `corrupt-seek-digest`)
| ID | Property |
| --- | --- |
| `M-CINEMA-1` | Real `pe_cinema.Sequence` authoring & FOV track patching preserve valid frame counts (`16`) and authored keyframes. |
| `M-CINEMA-2` | `Sequence.validate` succeeds on every valid authored sequence with matching frame counts. |
| `M-CINEMA-3` | `CinemaSimState.evaluate_at` is bit-exact across repeated evaluations (`ok`, `focal`, `fov`, `PluginState.digest`). |
| `M-RUNNER-1` | Real `world.Run` step, seek, and snapshot maintain bit-exact per-tick digests (negative control: `corrupt-seek-digest`). |
| `M-RUNNER-2` | Stale `expectedTick` submissions on `run.step` are always rejected with `tick_conflict`. |
| `M-RUNNER-3` | `run.restore_snapshot` restores the exact recorded tick and digest. |
| `M-RUNNER-4` | Experiment forks isolate interventions from player recordings (`experimental_run`). |

#### `plugin_gauntlet` (`packages/pe-verify/src/plugin_gauntlet.blood`, live 15-`WorldPlugin` `world.Run.start_with` + 22-`AuthorPlugin` `AuthorCtx` + 17-`SimPlugin`)
| ID | Property |
| --- | --- |
| `M-PLUGIN-1` | Zero-cost dormancy inside real `world.Run.start_with`: blank & explicitly disabled projects activate 0 of 15 `WorldPlugin`s and match `world.NoPlugins {}` bit-for-bit. |
| `M-PLUGIN-2` | All 15 `WorldPlugin`s (`ocean`, `destruction`, `fluids`, `vfx`, `atmosphere`, `vegetation`, `navigation`, `npc`, `crowds`, `vehicles`, `cloth`, `character-animation`, `audio`, `ui`, `terrain`) run simultaneously in `world.Run.start_with` in valid topological order with bit-exact 30-tick `seek`, `save_snapshot`/`restore_snapshot`, `fork`, Base64 `PluginStateStore` round-trip, and `SimPool` 1T == 4T invariance. |
| `M-PLUGIN-3` | Floating-origin `WorldPlugin.shift_frame(delta)` satisfies additivity (`shift(d1)+shift(d2) == shift(d1+d2)`) and inverse round-trip (`shift(+d)+shift(-d) == identity`) across all 15 active `WorldPlugin`s. |
| `M-PLUGIN-4` | All 22 `AuthorPlugin`s register with zero ID, command, MCP tool name, or schema collisions, and enforce `AuthorCtx` `GrantDenied` fail-closed isolation and `Ask`/`Answer` suspension/replay semantics. |

#### `web-resolution` (`tear/web/resolution.tear.ts`, `tear/web/`)
| ID | Property |
| --- | --- |
| `M-RES-1` | Dynamic resolution scale always stays within `[floor, 1.0]`. |
| `M-RES-2` | Shading relief ladder activates only at floor scale, keeps tier in bounds, and matches active state to tier > 0. |
| `M-RES-3` | Sustained GPU or memory pressure at floor scale never starves 24-sample GPU timing windows; the relief ladder still demotes cleanly. |
| `M-RES-4` | Relief ladder configuration (`budget` auto / null / zero / custom tiers) produces valid non-empty tier ladders. |

#### `web-levels` (`tear/web/levels.tear.ts`, `tear/web/`, `concurrency: 2`)
| ID | Property |
| --- | --- |
| `M-LEVELS-1` | Prepared level handle ownership: exactly one live game handle exists at quiet, zero double-frees occur, and discarded/cancelled in-flight `prepareLevel` handles are always freed without leaks. |
| `M-LEVELS-2` | Stale async `prepareLevel` completions from superseded transitions never commit after cancellation or superseding requests. |
| `M-LEVELS-3` | Renderer active level matches the game's active level after every settled transition or batch step. |

#### `web-storage` (`tear/web/storage.tear.ts`, `tear/web/`)
| ID | Property |
| --- | --- |
| `M-SAVE-1` | Two-slot `Saves` journal integrity: reloading a tab only ever opens genuinely committed ticks (surviving single-slot or head corruption via fallback to the intact generation). |
| `M-SAVE-3` | Quota failure fallback: when persistent writes throw `QuotaExceededError`, the current tab's in-memory fallback still returns the latest committed tick. |

#### `web-transfer` (`tear/web/transfer.tear.ts`, `tear/web/`)
| ID | Property |
| --- | --- |
| `M-TRANSFER-1` | `web/transfer.mjs` `unpack(bytes, size)` reproduces standalone RFC 7932 Brotli streams bit-for-bit across qualities `0..11`, postfix/direct settings, and structured/low-entropy/binary/long-distance payloads. |
| `M-TRANSFER-2` | Truncated streams, wrong declared sizes, trailing garbage, and arbitrary corrupt inputs are rejected cleanly with `'Unsupported game transfer'` (no hangs or silent corruption). |

---

## P: Native Pure-Venom Property-Based Tests (`packages/pe-verify/src/verify_tests.blood`)

### 1. Authoring Store, Patching, Wire Framing & Merge (`mbt_store.blood`)
| ID | Property |
| --- | --- |
| `P-PATCH-1` | Randomized valid `scene.patch` batches (create/move/reparent/tags/radius/fog/remove) agree between plan and commit and preserve `validate`. |
| `P-PATCH-2` | Injecting a single invalid op at any index `0..=batch.len()` rejects the batch atomically without mutating state, and every rule ID resolves in `explain_validation_rule`. |
| `P-PATCH-3` | `diff_projects(p, p)` is empty; `diff_projects(a, b)` is the exact inverse of `diff_projects(b, a)` (`add` ↔ `remove`, `before` ↔ `after`). |
| `P-WIRE-1` | Named-pipe paths and SDDL strings validate deterministically and fail closed on malformed inputs. |
| `P-WIRE-2` | Canonical request hashing ignores JSON object key ordering (including nested objects) while distinguishing semantic value differences. |
| `P-WIRE-3` / `P-PARSE-3` | Transport frame encode/decode round-trips nested JSON values cleanly, never panics on arbitrary bytes or KTX2 payloads, and rejects lines over `REQUEST_LIMIT` (`4 MiB`). |
| `P-DIFF-1` | Disjoint three-way merges are commutative and idempotent (`merge(b, o, o) == o`); conflicting same-field edits fail closed with `merge_conflict`. |

### 2. Multiplayer Wire Codecs & Spatial Grid (`mbt_network.blood`)
| ID | Property |
| --- | --- |
| `P-NET-1` | Real `pe_network.BinaryEntityDelta` encode/decode round-trips quantized positions (including wide jumps > `i32::MAX` mm, BUG-006), rotations, visibility, and component additions/removals (including clearing the last component, BUG-005). |
| `P-NET-2` / `P-PARSE-2` | Real `pe_network` delta, compact seat-input, and RFC 6455 `WsFrameParser` decoders never panic across arbitrary chunk splits and `max_payload` caps, and reject RSV-bit & oversized frames fail-closed. |
| `P-NET-3` | Real `pe_network.encode_compact_seat_input` / `decode_compact_seat_input` round-trips seat, sequence, tick, and quantized axes losslessly. |
| `P-NET-4` | Real `pe_network.pack_quat_smallest_three` / `unpack_quat_smallest_three` is total and reconstructs unit quaternions (`|len^2 - 1| < 1e-4`, `|dot| > 0.9995`). |
| `P-NET-5` | Real `pe_network.SpatialGrid` radius queries have exact set parity with brute-force Euclidean scans. |
| `P-NET-6` | Real `pe_network.WsFrameParser` reconstructs exact opcode and payload under arbitrary byte chunk splits. |

### 3. World Streaming, Curved Solids, BVH & Terrain (`mbt_world_sim.blood`)
| ID | Property |
| --- | --- |
| `P-WORLD-1` | Real `world.StreamExtent.volume()` saturates cleanly on extreme coordinates including pinned BUG-007 counterexamples (never overflows or wraps below `MAX_CELLS`). |
| `P-WORLD-2` | Real `world.stream_cell_name`/`stream_parse_cell`, `world.CellAddress`, and `world.CellGrid.rebase_point` satisfy local bounds, round-trip, and inverse laws. |
| `P-WORLD-3` | Real `world.Shape.Cone` and `world.Shape.Cylinder` bounds, center containment, signed distance sign conventions, and reach symmetry hold across random parameters. |
| `P-WORLD-4` | Real `world.PointIndex` stackless preorder BVH AABB queries match brute-force scans exactly. |
| `P-WORLD-5` | Real `world.Terrain` validation and height sampling are always finite across all landforms (`Flat`, `Hills`, `Island`, `Valley`, `Void`). |

### 4. Asset Pipeline, Importers, Mesh Optimization & Materials (`pbt_parsers_assets.blood`)
| ID | Property |
| --- | --- |
| `P-PARSE-1` | Shrinking byte edits (`FlipBit`, `Replace`, `Truncate`, `Insert`, `Splice`) on golden OBJ, GLB, STL, USDA, and USDC seeds never trap, hang, or panic inside `std.fuel.run_metered`. |
| `P-ASSET-1` | Real `pe_importers.distribute_chunk_caps` and `allocate_coarse_budgets` conserve exact totals, respect per-chunk caps, and never panic on empty chunks (pinned BUG-008 `[0, 1]`). |
| `P-ASSET-2` | Real `pe_importers.weld_model_vertices` preserves exact triangle multiset counts, AABB bounds, and in-bounds indices with zero vertex bloat. |
| `P-ASSET-3` | Prefix-seeded fuzzing across KTX2, glTF/GLB, USDA, USDC, OBJ, STL, PLY, and `art` material decoders never panics or hangs. |
| `P-ASSET-4` | Real `art.mat_cutout_flags`, `mat_threshold`, `mat_cutoff`, and `valid_material_flags` round-trip cleanly across `0..=255` (opaque + alpha-cutout). |

### 5. Player Culling, Light Clustering, Shadows & Quality (`mbt_cinema_render_pkg_daemon.blood`)
| ID | Property |
| --- | --- |
| `P-PLAYER-1` | Real `pe_render.cascade_matrix` + `OrthoFrustum` AABB and sphere culling tests have zero false negatives for contained points. |
| `P-PLAYER-2` | Real `pe_render.LightClusters` assignment includes every active light covering a cell (including exact grid boundaries) with zero overflow. |
| `P-PLAYER-3` | Real `pe_render.LightClusters.budget_mesh_lamps` preserves non-proxy light modes and only downgrades overflowing lamps to mode `3`. |
| `P-PLAYER-4` | Real `pe_render.pack_shadow_tile_word` / `unpack_shadow_tile_uv` / `LampViewGpu.from_tile` round-trips `(x, y, size)` losslessly. |
| `P-PLAYER-5` | Real `pe_render.QualityTier.Compact` shading mask & budgets never enable soft shadows or mesh tracing and respect shadow edge ceilings. |

### 6. Portable UI Compiler, Geometry & Dirty-Check Cache (`mbt_ui_state.blood`)
| ID | Property |
| --- | --- |
| `P-UI-1` | Real `interface.jsx_transform`, `Sheet.parse`, and `css_declarations` never panic on arbitrary strings. |
| `P-UI-2` | Real `interface.Package.open_pui` never panics on arbitrary byte buffers. |
| `P-UI-3` | Real `interface.Box2.intersect` is commutative, idempotent, and subset-contained; `Box2.transformed` encloses all 4 transformed corners under `Affine2`. |
| `P-UI-4` | Real `interface.Surface` model updates reflect latest read and unread model keys cleanly. |
| `P-UI-5` | Real `interface.Surface` clears stale `router.input.hover` in the same frame when a hovered widget becomes disabled. |
