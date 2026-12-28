# PsychoEngine Properties Under Tear (`tear/`)

Every property-based test (`P-*`) and model-based test (`M-*`) in the isolated `tear/` workspace carries a stable property ID. Every assertion's failure identity (`assert:<ID>@...` in `tear-host` / `tear/web`, or `<ID>` in `tear-pbt`) maps directly back to this registry.

This suite complements the existing sequential `verify/` workspace by targeting **true concurrent multi-actor rounds (`parallel_round` / `concurrency: 2`), real daemon/socket/MCP/relay front-door processes, stateful control-plane machines, and the JS/WASM web runtime (`tear/web/`)**.

## Running

```sh
# Full Tear CI-style gate (tear-pbt + pe-tear MBT + tear/web)
tear/check.sh

# Individual pe-tear host models (built in release into $CARGO_TARGET_DIR/release/pe-tear)
tear/run.sh --test <id> --runs 100
tear/run.sh --test <id> --plant-bug
tear/run.sh --test <id> --replay <tpbt1_...> --twice

# Native tear-pbt properties (PBT_PROFILE=nightly for 1000 cases)
cargo test --manifest-path tear/Cargo.toml --target-dir target/tear

# Web/JS Tear models
(cd tear/web && npx tear test --runs 50)
```

---

## M: Stateful & Concurrent Model-Based Tests (`pe-tear` & `tear/web/`)

### 1. Authoring Store, Live Edit, Jobs, Transport & MCP

#### `store-concurrent` (`tear/src/store_concurrent.rs`, `pe-tear`, `concurrency: 2`)
| ID | Property |
| --- | --- |
| `M-STORE-1` | Explicit stale `base` revisions on live sessions MUST be rejected (`revision_conflict`) and never commit. |
| `M-STORE-2` | Every committed head revision passes `project.validate` with zero corrupt writes. |
| `M-STORE-3` | Concurrent round CAS exclusivity: two simultaneous writes against the same base revision can never both advance head. |
| `M-STORE-4` | Session-close fencing: a closed session MUST be rejected (`session_closed`) on mutating ops (`scene.patch`, `workspace.sync`). |
| `M-STORE-5` | `workspace.sync` never leaves a wedged pending-checkout intent behind at quiescence. |
| `M-STORE-6` | Request-key idempotency: identical replay returns the prior receipt and revision; mutated payload under the same `requestKey` fails with `request_key_mismatch`. |

#### `daemon-mcp` (`tear/src/daemon_mcp.rs`, `pe-tear`, `concurrency: 2`, real `engine` daemon + Unix socket + MCP JSON-RPC bridge)
| ID | Property |
| --- | --- |
| `M-DAEMON-1` | Unqualified MCP `tools/list` never wedges after the active session is closed externally via another client/daemon; stale active session is cleared cleanly. |
| `M-DAEMON-2` | Dynamically loaded MCP toolset domains (`branch`, etc.) remain exposed while the active session is open and clear when the session closes. |
| `M-DAEMON-3` | MCP `resources/list` never wedges across concurrent session lifecycle transitions and edits. |
| `M-DAEMON-4` | The real `engine` daemon stays alive and the project remains valid across all concurrent CLI/socket + MCP rounds. |

---

### 2. Multiplayer Networking, Relay & Web Network Session

#### `network-room` (`tear/src/network_room.rs`, `pe-tear`, `concurrency: 2`, real `ScriptedRoom` + TCP/WebSocket/HTTP relay)
| ID | Property |
| --- | --- |
| `M-NET-1` | Seat exclusivity and active-peer cap: distinct seats are never owned by the same client, and active peers never exceed room capacity. |
| `M-NET-2` | Generation fencing: peer generations are strictly monotonic across reconnects, and stale-generation inputs are always rejected. |
| `M-NET-3` | Rollback/resimulation convergence: settled `network.compare` reports 0 digest mismatches across peers under input jitter/reordering. |
| `M-NET-4` | Relay room operations never fail with unstructured or internal errors under concurrent join/leave/create churn. |
| `M-NET-5` | Relay live room count never exceeds `max_rooms` and always matches `/health`. |
| `M-NET-6` | Relay CORS enforcement allows configured origins (`204`) and denies unauthorized origins (`403`). |

#### `web-network-codec` (`tear/web/network_codec.tear.ts`, `tear/web/`)
| ID | Property |
| --- | --- |
| `M-NETCODEC-1` | `decodeBinaryDelta` / `decodeBinaryBaseline` are atomic: truncated or malformed frames reject cleanly without wiping or polluting existing client baselines or `state.names`. |
| `M-NETCODEC-2` | Valid baseline + delta streams (including 32-bit `BIT_POS_DELTA` wrapping and component removal/replacement) reconstruct exact quantized positions and components. |

---

### 3. World Simulation, Physics, Streaming Levels, NPC Claims & SDK

#### `world-sim` (`tear/src/world_sim.rs`, `pe-tear`)
| ID | Property |
| --- | --- |
| `M-WORLD-1` | NPC spot claims respect per-spot capacity limits, forbid duplicate holders, and expire leases cleanly on tick advance. |
| `M-WORLD-2` | Seek/rewind determinism: revisiting any tick on the same timeline reproduces the bit-exact state digest. |
| `M-WORLD-3` | Recording replay equivalence: restoring a recording into fresh runs and advancing stays bit-exact. |
| `M-WORLD-4` | `Run::branch(tick)` produces a bit-exact independent prefix branch at the branched tick. |
| `M-WORLD-5` | `SharedBody` physics checkpoint serialize/deserialize round-trip and `state.invariant()` hold after every step/seek/control mutation. |

---

### 4. Asset Pipeline, Cookers, Importers, Packs & Plugin Packages

#### `packages-concurrent` (`tear/src/packages_concurrent.rs`, `pe-tear`, `concurrency: 2`)
| ID | Property |
| --- | --- |
| `M-PKG-1` | Tampered SHA-256 bundles or missing permission consents are always rejected fail-closed. |
| `M-PKG-2` | Dependency closure holds in both project and global lockfiles (`counter` installed implies dependency `helper` is present). |
| `M-PKG-3` | Concurrent two-actor install/upgrade/remove/rollback rounds never corrupt the lockfile or project validity. |
| `M-PKG-4` | Rollback restores a clean valid lockfile state with no dangling dependencies. |

---

### 5. Renderer State, Shadow Caching, Culling, Residency & Adaptive Quality

#### `renderer-state` (`tear/src/renderer_state.rs`, `pe-tear`)
| ID | Property |
| --- | --- |
| `M-RENDER-1` | Sun-shadow cascade dirty-state invalidation: static, dynamic, or sun-direction changes are never skipped as clean cache hits. |
| `M-RENDER-2` | `shadow_cache::Policy` memory budget stays bounded within caps and texture-allocation flags remain consistent with active caches. |
| `M-RENDER-3` | Geometry pool `Residency` tracks exact resident bytes, never produces overlapping allocations, and never evicts `HOLD`-protected pages. |
| `M-RENDER-4` | Local-shadow quadtree buddy atlas allocator (`shadows::Tiles`) produces strictly non-overlapping tiles and conserves total atlas texel area. |

---

### 6. Portable UI Compiler, Layout, Tree Diffing, Input & Accessibility

#### `ui-state` (`tear/src/ui_state.rs`, `pe-tear`)
| ID | Property |
| --- | --- |
| `M-UI-1` | Incremental `Surface` tree text and layout bounds match a fresh `Surface` restored from the snapshot + latest model (no stale dirty-cache renders). |
| `M-UI-2` | Focus always points to a valid visible focusable in-scope node, and open modal dialogs trap tab traversal strictly within modal scope. |
| `M-UI-3` | Hit-testing (`pick`) consistency: every visible pickable node with non-empty clipped bounds hits at its clipped center. |
| `M-UI-4` | `Surface::snapshot` / `Surface::restore` reproduces identical UI state and layout. |

---

### 7. Web & Desktop Runtimes, Storage, Audio & Cinema/Runner

#### `cinema-runner` (`tear/src/cinema_runner.rs`, `pe-tear`, `concurrency: 2`)
| ID | Property |
| --- | --- |
| `M-CINEMA-1` | `sequence.create` / `sequence.patch` / `sequence.read` preserve valid frame counts and authored track keyframes under concurrent edits. |
| `M-CINEMA-2` | `sequence.validate` succeeds on every valid authored sequence with matching frame counts. |
| `M-CINEMA-3` | `sequence.sample` is deterministic across repeated evaluations (`take`, `stateHash`, `eventHash`, `frames`). |
| `M-RUNNER-1` | Durable headless `run.step`, `run.seek`, and `run.snapshot` maintain bit-exact per-tick digests across concurrent mutations. |
| `M-RUNNER-2` | Stale `expectedTick` submissions on `run.step` are always rejected with `tick_conflict` (or `run_conflict`). |
| `M-RUNNER-3` | `run.restore` from a saved snapshot restores the exact recorded tick and digest. |
| `M-RUNNER-4` | Experiment forks (`run.fork` with `experiment: true`) isolate interventions from player recordings (`run.recording` rejects with `experimental_run`). |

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
| `M-TRANSFER-1` | The compiled `transfer.wasm` reader through `web/transfer.mjs` reproduces standalone RFC 7932 Brotli streams bit-for-bit across qualities `0..11`, postfix/direct settings, and structured/low-entropy/binary/long-distance payloads. |
| `M-TRANSFER-2` | Truncated streams, wrong declared sizes, trailing garbage, and arbitrary corrupt inputs are rejected cleanly with `'Unsupported game transfer'` (no hangs or silent corruption). |

---

## P: Native Property-Based Tests (`tear/tests/pbt_*.rs`)

### 1. Authoring Store, Wire Framing & Merge (`tear/tests/pbt_store_wire.rs`)
| ID | Test Function | Property |
| --- | --- | --- |
| `P-WIRE-1` | `p_wire_1_pipe_name_and_sddl_fail_closed` | Windows named-pipe names and SDDL strings validate deterministically and fail closed on malformed inputs. |
| `P-WIRE-2` | `p_wire_2_canonical_request_ignores_object_key_order` | Canonical request hashing ignores JSON object key ordering while distinguishing semantic value differences. |
| `P-WIRE-3` | `p_wire_3_frame_roundtrip_and_arbitrary_bytes_no_panic` | Transport frame encode/decode round-trips cleanly and never panics on arbitrary or truncated byte slices. |
| `P-DIFF-1` | `p_diff_1_three_way_merge_disjoint_commutativity` | Disjoint three-way JSON/scene merges are commutative and preserve both sides' edits. |

### 2. Multiplayer Wire Codecs & Spatial Grid (`tear/tests/pbt_network.rs`)
| ID | Test Function | Property |
| --- | --- | --- |
| `P-NET-1` | `p_net_1_binary_delta_quantized_roundtrip` | `BinaryEntityDelta` encode/decode round-trips quantized positions (including wide jumps > `i32::MAX` mm), rotations, visibility, and component additions/removals (including clearing the last replicated component). |
| `P-NET-2` | `p_net_2_decoders_never_panic_on_arbitrary_bytes` | All binary snapshot, delta, and seat-input decoders never panic on arbitrary fuzzed byte sequences. |
| `P-NET-3` | `p_net_3_compact_seat_input_roundtrip` | Compact seat input packets round-trip seat, sequence, tick, and quantized axes losslessly. |
| `P-NET-4` | `p_net_4_quat_smallest_three_accuracy_and_totality` | Smallest-three quaternion packing is total on arbitrary inputs and reconstructs finite unit quaternions within angular error bounds. |
| `P-NET-5` | `p_net_5_spatial_grid_matches_bruteforce` | Relevancy `SpatialGrid` radius queries have exact set parity with brute-force Euclidean scans. |
| `P-NET-6` | `p_net_6_ws_frame_parser_arbitrary_chunking` | WebSocket frame parser reconstructs exact opcode and payload under arbitrary byte chunk splits. |

### 3. World Streaming, Curved Solids, BVH & Terrain (`tear/tests/pbt_world.rs`)
| ID | Test Function | Property |
| --- | --- | --- |
| `P-WORLD-1` | `p_world_1_stream_extent_volume_never_overflows_or_wraps` | `levels::stream::Extent::volume()` saturates cleanly on extreme coordinates (never debug-panics or wraps to bypass `MAX_CELLS`). |
| `P-WORLD-2` | `p_world_2_cell_address_rebase_and_naming_algebra` | Streaming cell address formatting/parsing, local bounds, and origin rebasing satisfy round-trip and inverse laws. |
| `P-WORLD-3` | `p_world_3_curved_solid_bounds_reach_and_signed_distance` | Curved-world solid bounds, center containment, reach symmetry, and signed-distance sign conventions hold across shapes. |
| `P-WORLD-4` | `p_world_4_point_index_exact_parity_with_bruteforce` | Spatial BVH point index nearest/radius queries match brute-force scans exactly. |
| `P-WORLD-5` | `p_world_5_terrain_height_always_finite_across_landforms` | Terrain height sampling is always finite and validated across randomized landform stacks. |

### 4. Asset Pipeline, Mesh Optimization & Materials (`tear/tests/pbt_assets.rs`)
| ID | Test Function | Property |
| --- | --- | --- |
| `P-ASSET-1` | `p_asset_1_chunk_caps_and_coarse_budgets_conserve_bounds` | Static-mesh coarse budget allocation never panics on empty chunks (`t == 0`), respects per-chunk caps, and conserves total budget bounds. |
| `P-ASSET-2` | `p_asset_2_weld_and_shared_chunk_pack_preserves_triangles_and_bounds` | Vertex welding and spatial chunk packing preserve triangle counts and axis-aligned bounding boxes. |
| `P-ASSET-3` | `p_asset_3_importers_and_wire_decoders_never_panic_on_fuzzed_bytes` | Asset importers and pack wire decoders never panic on arbitrary fuzzed byte slices. |
| `P-ASSET-4` | `p_asset_4_material_cutout_flags_roundtrip` | Material alpha-cutout threshold encoding and opaque/cutout classification round-trip cleanly. |

### 5. Player Culling, Light Clustering, Shadows & Quality (`tear/tests/pbt_player.rs`)
| ID | Test Function | Property |
| --- | --- | --- |
| `P-PLAYER-1` | `p_player_1_cascade_frustum_aabb_and_sphere_have_zero_false_negatives` | Sun cascade frustum AABB and sphere culling tests have zero false negatives for contained points. |
| `P-PLAYER-2` | `p_player_2_light_clusters_never_miss_active_light_without_overflow` | Clustered lighting assignment includes every active light covering a cell (including exact boundary points) when below per-cell capacity. |
| `P-PLAYER-3` | `p_player_3_budget_mesh_lamps_respects_home_cell_ranking_and_modes` | `Clusters::budget_mesh_lamps` preserves non-proxy light modes and only downgrades overflowing lamps to mode `3`. |
| `P-PLAYER-4` | `p_player_4_local_shadow_view_rect_bitpacking_exact` | Local-shadow atlas view rectangle bit-packing round-trips `(x, y, w, h)` losslessly. |
| `P-PLAYER-5` | `p_player_5_quality_compact_profile_never_exceeds_ceilings` | Compact quality profile never enables mesh tracing or soft shadows and respects occlusion footprint ceilings. |

### 6. Portable UI Compiler, Geometry & Dirty-Check Cache (`tear/tests/pbt_interface.rs`)
| ID | Test Function | Property |
| --- | --- | --- |
| `P-UI-1` | `p_ui_1_jsx_and_css_parsers_never_panic_on_arbitrary_input` | JSX transform, CSS parser, and UI package compiler never panic on arbitrary strings. |
| `P-UI-2` | `p_ui_2_package_open_never_panics_on_arbitrary_bytes` | `interface::package::Package::open` never panics on arbitrary byte buffers. |
| `P-UI-3` | `p_ui_3_box2_intersect_and_transform_algebra` | `Box2::intersect` is commutative, idempotent, and subset-contained; `Box2::transformed` encloses all 4 transformed corners. |
| `P-UI-4` | `p_ui_4_surface_dirty_cache_snapshot_matches_latest_model` | `Surface::update` VM cache skip keeps `Surface` model fresh so `snapshot()`, `inspect()`, and hot `replace()` observe the latest unread model keys. |
| `P-UI-5` | `p_ui_5_reconcile_clears_stale_hover_in_same_frame` | `Surface::finish_update` re-resolves layout whenever `Router::reconcile` mutates any interaction state (`hover`, `active`, `popup`, `drag`, etc.), not only `focus`. |
