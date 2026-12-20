# PsychoEngine Verification Properties (`verify/`)

Every property-based test (`P-*`) and stateful model-based test (`M-*`) in the isolated `verify/` Cargo workspace carries a stable property ID. Failures emit deterministic shrinking output, a minimal counterexample, and a replay seed saved under `verify/tests/*.proptest-regressions`.

## Running

```sh
# Standard PR profile (default proptest cases)
./scripts/check.sh --verify

# Stress / nightly profile
PROPTEST_CASES=512 ./scripts/with-env cargo test --locked --manifest-path verify/Cargo.toml

# Prove stateful models actually catch injected bugs (negative controls)
VERIFY_PLANT_BUG=store-drop-conflict ./scripts/with-env cargo test --locked --manifest-path verify/Cargo.toml --test mbt_store -- --nocapture
VERIFY_PLANT_BUG=net-stale-gen ./scripts/with-env cargo test --locked --manifest-path verify/Cargo.toml --test mbt_network -- --nocapture
VERIFY_PLANT_BUG=pkg-skip-tamper ./scripts/with-env cargo test --locked --manifest-path verify/Cargo.toml --test mbt_packages -- --nocapture
```

## P: Native Property-Based Tests

### `tests/pbt_patch.rs` — `scene.patch` Atomicity, Validation & Planning
- **P-PATCH-1**: Randomized valid `scene.patch` batches (entity create/move/reparent/tags/component set/remove) agree between `scene.plan` (preview diff + invalidation) and `scene.patch` (committed diff), and preserve `project.validate` verdict `pass`.
- **P-PATCH-2**: Injecting a single invalid operation at any index in a batch (duplicate entity ID, missing entity, invalid negative sphere radius, reparent cycle) rejects the entire batch atomically — head revision and `world::fingerprint` are unchanged, and every `validation_failed` rule ID resolves in `rule.explain`.
- **P-PATCH-3**: `change::diff` algebra invariants across random edits: `diff(p, p)` is empty; `diff(a, b)` is the inverse of `diff(b, a)` (`add` ↔ `remove`, `before` ↔ `after`).

### `tests/pbt_parsers.rs` — Shrinking Parser & Framing Fuzzers
- **P-PARSE-1**: Random byte mutations, bit flips, truncations, and splices on `.usda`, `.usdc`, `.glb`, and `.obj` seeds never panic in `model::pipeline` (and never report an unexpected worker panic).
- **P-PARSE-2**: Random byte streams fed in arbitrary chunk boundaries to `network::rfc6455::FrameParser` (both masked client and unmasked server modes) never panic and reject oversized or RSV-bit frames cleanly.
- **P-PARSE-3**: Random byte buffers and mutations fed to `ktx::rgba` and `transport::protocol::frame` never panic; valid JSON envelopes under `REQUEST_LIMIT` round-trip bit-exactly, and lines over `REQUEST_LIMIT` fail closed.
- **P-PARSE-4**: Package path hygiene (`packages::test_hooks::validate_relative_path`) rejects traversal (`..`), absolute paths, backslashes, NUL bytes, Windows reserved device names, and empty segments without panicking on arbitrary UTF-8 strings.

## M: Stateful Model-Based Tests

### `tests/mbt_store.rs` — Session, Patch, Branch, Merge & Revert State Machine
- **M-STORE-1**: Interleaved multi-actor `scene.patch`, `tx.stage`/`tx.commit`, `branch.fork`, `branch.merge`, and `revision.revert` transitions preserve optimistic concurrency: stale bases fail with `revision_conflict` without modifying branch heads.
- **M-STORE-2**: Replaying any committed mutation with the same `requestKey` and canonical request returns the exact original receipt; reusing the same `requestKey` with different arguments fails with `request_key_mismatch` and leaves heads untouched.
- **M-STORE-3**: Reverting an unconflicted revision restores the exact pre-edit entity/fog/state snapshot; reverting across a conflicting later edit fails with `merge_conflict` and preserves the branch head.
- **M-STORE-4**: Negative control (`VERIFY_PLANT_BUG=store-drop-conflict`) proves the reference model catches silent lost-update regressions.

### `tests/mbt_network.rs` — Multiplayer Rollback, Seat Ownership & Impairment Room
- **M-NET-1**: Randomized `join`, `reconnect`, `disconnect`, seat contention, inputs, ticks, and `Impairment` (packet loss, jitter, latency, reordering) never violate exclusive seat ownership (`seat_occupied`).
- **M-NET-2**: Reconnecting increments client generation; stale generations are fenced and rejected on `network.input` / `network.disconnect`.
- **M-NET-3**: After arbitrary impaired inputs and reconnects, settling the room (`network.advance { settle: true }`) converges every connected peer's committed simulation state to the unimpaired authoritative server digest.
- **M-NET-4**: Negative control (`VERIFY_PLANT_BUG=net-stale-gen`) proves the model catches generation-fencing regressions.

### `tests/mbt_packages.rs` — Plugin Package Install, Upgrade, Tamper & Rollback
- **M-PKG-1**: Randomized DAG sequences of `registry.add`, `plugin.package.install`, `plugin.package.update`, `plugin.package.remove`, and `plugin.package.rollback` (both project and global scopes) conserve exact SHA-256 pins in the lockfile and match the reference lock model after every step.
- **M-PKG-2**: Tampering with any archive byte or digest, introducing dependency cycles, attempting version downgrades via `plugin.package.update`, or supplying missing/out-of-closure `allow` permissions fails closed and leaves the project head revision and global lock digest byte-identical.
- **M-PKG-3**: Project rollback (`to: r_...`) and global rollback (`to: <digest>`) restore exact prior pins and versions.
- **M-PKG-4**: Negative control (`VERIFY_PLANT_BUG=pkg-skip-tamper`) proves the model catches integrity-check bypasses.
