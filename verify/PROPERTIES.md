# PsychoEngine Verification Properties (`verify/`)

Every property-based test (`P-*`) and stateful model-based test (`M-*`) in `packages/pe-verify` carries a stable property ID, which the test names in `packages/pe-verify/src/verify_tests.blood` show. Each one draws its cases from a fixed seed. Failures emit deterministic shrinking output, a minimal counterexample, and a replay token.

## Running

```sh
# Everything in pe-verify, pe-examples and pe-kits, and the soak tests of the workspace
./scripts/check.sh --verify

# Only the property and model tests: those on this page, and those of assets, world, UI, cinema and more
./scripts/with-env venom test --release packages/pe-verify/src/verify_tests.blood

# Prove stateful models actually catch injected bugs (negative controls)
python3 scripts/check-faults.py --list
python3 scripts/check-faults.py --filter store-drop-conflict
python3 scripts/check-faults.py --filter net-stale-gen
```

## P: Native Property-Based Tests

### `mbt_store_project.blood` — `scene.patch` Atomicity, Validation & Planning
- **P-PATCH-1**: Randomized valid `scene.patch` batches (entity create/move/reparent/tag/sphere radius/remove, and fog) agree between the planned diff and the committed diff, planning leaves the project untouched, and the result still validates. The batches run on `StoreProject`, a small project in the test package, not on the engine's own `scene.patch`.
- **P-PATCH-2**: Injecting a single invalid operation at any index in a batch (duplicate entity ID, missing entity, invalid negative sphere radius, reparent cycle) rejects the entire batch atomically — the fingerprint of the project is unchanged, and every rule ID resolves in `explain_validation_rule`.
- **P-PATCH-3**: `diff_projects` algebra invariants across random edits: `diff(p, p)` is empty; `diff(a, b)` is the inverse of `diff(b, a)` (`add` ↔ `remove`, `before` ↔ `after`).

### `pbt_parsers_assets.blood` — Shrinking Parser & Framing Fuzzers
- **P-PARSE-1**: Random byte mutations, bit flips, truncations, and splices on `.usda`, `.usdc`, `.glb`, `.obj`, and `.stl` seeds never panic in the parsers of `plugins/importers`, and never run past a fixed amount of fuel.
- **P-PARSE-2**: Random byte streams fed in arbitrary chunk boundaries to `pe_network.WsFrameParser` (both masked client and unmasked server modes) never panic and reject oversized or RSV-bit frames cleanly.
- **P-PARSE-3**: Random byte buffers fed to `pe_importers.decode_ktx2_rgba` and `decode_protocol_frame` never panic; valid JSON envelopes under `REQUEST_LIMIT` round-trip to the same canonical hash, and lines over `REQUEST_LIMIT` fail closed.

## M: Stateful Model-Based Tests

### `mbt_store.blood` — Session, Patch, Branch, Merge & Revert State Machine
- **M-STORE-1**: Interleaved multi-actor `scene.patch`, `tx.stage`/`tx.commit`, `branch.fork`, `branch.merge`, and `revision.revert` transitions preserve optimistic concurrency: stale bases fail with `revision_conflict` without modifying branch heads. The store is a model over `StoreProject` too; the network tests below run the real `pe_network.Room`.
- **M-STORE-2**: Replaying the last committed mutation with the same `requestKey` and canonical request returns the original revision; reusing the same `requestKey` with different arguments is a mismatch and leaves heads untouched.
- **M-STORE-3**: Reverting the latest revision restores the exact pre-edit entity/fog snapshot; reverting across a conflicting later edit fails with `merge_conflict` and preserves the branch head.
- **M-STORE-4**: Negative control (`store-drop-conflict`) proves the reference model catches silent lost-update regressions.

### `mbt_network.blood` — Multiplayer Rollback, Seat Ownership & Impairment Room
- **M-NET-1**: Randomized `join`, `reconnect`, `disconnect`, seat contention, inputs, ticks, and `Impairment` (packet loss, jitter, latency, reordering) never violate exclusive seat ownership (`seat_occupied`).
- **M-NET-2**: Reconnecting increments client generation; input from a disconnected client is rejected, and the model never accepts input with a stale generation.
- **M-NET-3**: After arbitrary impaired inputs and reconnects, settling the room (`Room.advance` with `settle`) converges every connected peer's committed simulation state to the unimpaired authoritative server digest.
- **M-NET-4**: Negative control (`net-stale-gen`) proves the model catches generation-fencing regressions.
