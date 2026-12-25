//! Deterministic, synchronized live room hot-patching without disconnecting peers
//! or restarting the match.
//!
//! A `HotPatch` bundle (updated Psychoscript rules source/bytecode, tuning overrides,
//! and/or non-structural table patches) is validated and compiled UPFRONT before being
//! scheduled for a future `applyTick > currentTick`. Invalid scripts/patches are
//! rejected atomically with zero mutation to the running room.
//!
//! Scheduled patches are recorded in the room journal so standbys and restarted hosts
//! apply the exact same patch at `applyTick` with an identical world digest, broadcast
//! `{kind: "hotpatch", ...}` to connected peers, and surface active patches in `sync`
//! baselines for late-joining or reconnecting peers.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};

pub(super) const MAX_PATCHES_PER_ROOM: usize = 512;
pub(super) const MAX_HOTPATCH_BYTES: usize = 4 * 1024 * 1024;
const MAX_PATCH_ENTRIES: usize = 4096;

/// Canonical JSON formatter matching JavaScript `JSON.stringify` with sorted object keys
/// and integer-valued float normalization so Rust and JS compute byte-identical SHA-256 digests.
pub(super) fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else if let Some(f) = n.as_f64() {
                if f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0 {
                    out.push_str(&(f as i64).to_string());
                } else {
                    out.push_str(&serde_json::to_string(n).unwrap_or_else(|_| "0".into()));
                }
            } else {
                out.push('0');
            }
        }
        Value::String(s) => {
            out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()));
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (idx, k) in keys.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_else(|_| "\"\"".into()));
                out.push(':');
                write_canonical(&map[k], out);
            }
            out.push('}');
        }
    }
}

fn validate_json_value(v: &Value, depth: usize) -> Result<()> {
    ensure!(depth <= 16, "hot-patch JSON nesting exceeds limit");
    match v {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(()),
        Value::Number(n) => {
            ensure!(
                n.as_f64().is_some_and(f64::is_finite),
                "hot-patch contains non-finite number"
            );
            Ok(())
        }
        Value::Array(items) => {
            ensure!(items.len() <= 2048, "hot-patch array too large");
            for item in items {
                validate_json_value(item, depth + 1)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            ensure!(map.len() <= 512, "hot-patch object too large");
            for (k, val) in map {
                ensure!(
                    !matches!(k.as_str(), "__proto__" | "constructor" | "prototype"),
                    "forbidden key {k:?} in hot-patch payload"
                );
                validate_json_value(val, depth + 1)?;
            }
            Ok(())
        }
    }
}

fn valid_patch_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key.split('.').all(world::valid_id)
        && !key
            .split('.')
            .any(|seg| matches!(seg, "__proto__" | "constructor" | "prototype"))
}

/// Non-structural live hot-patch bundle scheduled for synchronized application at `apply_tick`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct HotPatch {
    pub patch_id: String,
    pub version: u32,
    pub apply_tick: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_bytecode_b64: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tuning: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub digest: String,
}

impl HotPatch {
    /// Compute SHA-256 of the script payload (source or bytecode) if present.
    pub fn script_sha256(&self) -> Result<Option<String>> {
        if let Some(src) = &self.script_source {
            return Ok(Some(shard::sha256_hex(src.as_bytes())));
        }
        if let Some(b64) = &self.script_bytecode_b64 {
            let bytes = STANDARD
                .decode(b64)
                .context("invalid base64 in hotpatch scriptBytecodeB64")?;
            return Ok(Some(shard::sha256_hex(&bytes)));
        }
        Ok(None)
    }

    /// Compute the deterministic SHA-256 content digest verifiable identically in Rust and JS.
    pub fn compute_digest(&self) -> Result<String> {
        let script_sha = self.script_sha256()?;
        let payload = json!({
            "patchId": self.patch_id,
            "version": self.version,
            "applyTick": self.apply_tick,
            "scriptSha256": script_sha,
            "tuning": self.tuning,
            "tables": self.tables,
        });
        Ok(shard::sha256_hex(canonical_json(&payload).as_bytes()))
    }

    /// Fill `digest` from canonical content fields.
    #[allow(dead_code)]
    pub fn seal(mut self) -> Result<Self> {
        self.digest = self.compute_digest()?;
        Ok(self)
    }
}

/// Validated, pre-compiled hot-patch ready for synchronized application at `apply_tick`.
#[derive(Clone, Debug)]
pub(super) struct PreparedPatch {
    pub patch: HotPatch,
    pub cooked_bytecode: Option<Vec<u8>>,
    pub script_sha256: Option<String>,
}

/// Immutable record of an applied hot-patch (included in baselines & journal checkpoints).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AppliedPatchRecord {
    pub patch_id: String,
    pub version: u32,
    pub apply_tick: u32,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tuning: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tables: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub before_digest: String,
    pub after_digest: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PeerRejection {
    pub client: String,
    pub patch_id: String,
    pub version: u32,
    pub digest: String,
    pub reason: String,
    pub tick: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HotPatchTelemetry {
    pub scheduled: u64,
    pub applied: u64,
    pub rejected_invalid: u64,
    pub rollbacks: u64,
    pub peer_acks: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peer_rejections: Vec<PeerRejection>,
}

/// Serializable checkpoint representation for `journal.rs` ring-journal compaction.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HotPatchCheckpoint {
    pub applied: Vec<AppliedPatchRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_bytecode_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_script_source: Option<String>,
    pub telemetry: HotPatchTelemetry,
}

/// Per-room live hot-patching coordinator.
#[derive(Clone, Default)]
pub(super) struct HotPatchRuntime {
    pub scheduled: Vec<PreparedPatch>,
    pub applied: Vec<AppliedPatchRecord>,
    /// Applied patches retained in cooked form so diagnostic replicas can apply them at `apply_tick`.
    applied_prepared: Vec<PreparedPatch>,
    pending_broadcasts: VecDeque<Value>,
    pub telemetry: HotPatchTelemetry,
}

impl HotPatchRuntime {
    pub fn is_empty(&self) -> bool {
        self.scheduled.is_empty() && self.applied.is_empty()
    }

    pub fn has_pending(&self) -> bool {
        !self.scheduled.is_empty()
    }

    pub fn latest_script_bytecode(&self) -> Option<&[u8]> {
        self.applied_prepared
            .iter()
            .rev()
            .find_map(|p| p.cooked_bytecode.as_deref())
    }

    pub fn drain_broadcasts(&mut self) -> Vec<Value> {
        self.pending_broadcasts.drain(..).collect()
    }

    /// Build the wire broadcast payload `{kind: "hotpatch", ...}` for connected peers.
    pub fn wire_message(prepared: &PreparedPatch, status: &str) -> Value {
        let p = &prepared.patch;
        let mut msg = json!({
            "kind": "hotpatch",
            "patchId": p.patch_id,
            "version": p.version,
            "applyTick": p.apply_tick,
            "digest": p.digest,
            "status": status,
            "hasScript": prepared.cooked_bytecode.is_some(),
            "scriptSha256": prepared.script_sha256,
            "tuning": p.tuning,
            "tables": p.tables,
        });
        if let Some(desc) = &p.description {
            msg["description"] = json!(desc);
        }
        msg
    }

    /// Upfront validation & compilation BEFORE scheduling. Any failure leaves `self` and `run`
    /// completely untouched (atomic rejection).
    pub fn validate_and_prepare(
        &self,
        run: &Run,
        patch: HotPatch,
    ) -> Result<PreparedPatch> {
        ensure!(
            world::valid_id(&patch.patch_id),
            "invalid hotpatch patchId {:?}",
            patch.patch_id
        );
        ensure!(patch.version >= 1, "hotpatch version must be >= 1");
        ensure!(
            patch.apply_tick > run.state.tick,
            "hotpatch applyTick ({}) must be strictly greater than current tick ({})",
            patch.apply_tick,
            run.state.tick
        );
        ensure!(
            patch.apply_tick <= run.state.limit,
            "hotpatch applyTick ({}) exceeds match limit ({})",
            patch.apply_tick,
            run.state.limit
        );
        ensure!(
            self.applied.len() + self.scheduled.len() < MAX_PATCHES_PER_ROOM,
            "at most {MAX_PATCHES_PER_ROOM} hot-patches per room"
        );
        ensure!(
            !(patch.script_source.is_some() && patch.script_bytecode_b64.is_some()),
            "supply either scriptSource or scriptBytecodeB64, not both"
        );
        ensure!(
            patch.script_source.is_some()
                || patch.script_bytecode_b64.is_some()
                || !patch.tuning.is_empty()
                || !patch.tables.is_empty(),
            "hotpatch must contain script, tuning, or table changes"
        );
        ensure!(
            serde_json::to_vec(&patch)?.len() <= MAX_HOTPATCH_BYTES,
            "hotpatch exceeds {} KiB limit",
            MAX_HOTPATCH_BYTES / 1024
        );
        ensure!(
            patch.tuning.len() <= MAX_PATCH_ENTRIES && patch.tables.len() <= MAX_PATCH_ENTRIES,
            "hotpatch tuning/table entries exceed {MAX_PATCH_ENTRIES}"
        );
        ensure!(
            self.scheduled
                .iter()
                .all(|s| s.patch.patch_id != patch.patch_id)
                && self.applied.iter().all(|a| a.patch_id != patch.patch_id),
            "duplicate hotpatch patchId {:?}",
            patch.patch_id
        );
        let latest = self.latest_version();
        ensure!(
            patch.version > latest,
            "hotpatch version ({}) must be strictly greater than previous version ({latest})",
            patch.version
        );

        // Validate tuning & table keys + non-structural JSON payloads.
        for (k, v) in &patch.tuning {
            ensure!(valid_patch_key(k), "invalid hotpatch tuning key {k:?}");
            validate_json_value(v, 0)?;
            if let Some(stage) = run.nav.stage.as_deref()
                && let Some(spec) = stage.param_specs.get(k)
            {
                sim(spec.parse_value(k, v))?;
            }
        }
        for (k, v) in &patch.tables {
            ensure!(valid_patch_key(k), "invalid hotpatch table key {k:?}");
            validate_json_value(v, 0)?;
        }

        // Verify SHA-256 content digest.
        let expected_digest = patch.compute_digest()?;
        ensure!(
            !patch.digest.is_empty() && patch.digest == expected_digest,
            "hotpatch digest mismatch (expected {expected_digest})"
        );
        let script_sha256 = patch.script_sha256()?;

        // Compile & preflight Psychoscript upfront so invalid scripts NEVER enter the schedule.
        let cooked_bytecode = if let Some(src) = &patch.script_source {
            let mut next_project = run.template().clone();
            next_project
                .scripts
                .insert(next_project.game.rules.clone(), src.clone());
            sim(next_project.validate())?;
            // Link it as a build does: the libraries and behaviors of the
            // game run in the same program and are replaced along with it.
            ensure_linkable(&next_project)?;
            let bytes = sim(world::sdk::link(&next_project, src).and_then(|p| world::cook_rules(&p)))
                .with_context(|| format!("hotpatch {:?} script compilation failed", patch.patch_id))?;
            Some(bytes)
        } else if let Some(b64) = &patch.script_bytecode_b64 {
            let bytes = STANDARD
                .decode(b64)
                .context("invalid base64 in scriptBytecodeB64")?;
            ensure!(
                bytes.len() <= world::MAX_COOKED_GAMEPLAY_BYTES,
                "hotpatch bytecode exceeds maximum size"
            );
            let mut rules = sim(world::Rules::new(&bytes))
                .context("hotpatch bytecode failed to load in Psychoscript VM")?;
            sim(rules.preflight())
                .context("hotpatch bytecode failed Psychoscript preflight")?;
            Some(bytes)
        } else {
            None
        };

        let prepared = PreparedPatch {
            patch,
            cooked_bytecode,
            script_sha256,
        };
        // Loading a program is not enough: it also has to take over the running
        // state. Try that on a copy, so that a failure is known now and not
        // when the match reaches the tick. A patch behind others may need what
        // they bring, so it cannot be tried yet.
        if prepared.cooked_bytecode.is_some() && self.scheduled.is_empty() {
            apply_prepared_to_run(&mut peer::copy_current(run)?, &prepared)
                .context("the running match cannot take over the hotpatch script")?;
        }
        Ok(prepared)
    }

    /// Read the patch of a `network.hotpatch` command and fill in what it left
    /// out. While the clock runs, the caller cannot know the tick at which the
    /// command arrives, so `delayTicks` counts from there. The journal keeps
    /// the command as it came: a replay reaches it at the same tick and with
    /// the same patches before it, and so fills in the same values.
    pub fn complete(&self, args: &Value, tick: u32) -> Result<HotPatch> {
        let mut raw = args.get("patch").unwrap_or(args).clone();
        let fields = raw.as_object_mut().context("expected an object for patch")?;
        fields.remove("delayTicks");
        if args.get("delayTicks").is_some() {
            ensure!(
                !fields.contains_key("applyTick"),
                "give the patch an applyTick or the command delayTicks, not both"
            );
            let delay = args.int("delayTicks", 1)?;
            ensure!(delay >= 1, "delayTicks must be at least 1");
            fields.insert("applyTick".into(), json!(tick.saturating_add(delay)));
        }
        ensure!(
            fields.contains_key("applyTick"),
            "say when the patch applies, with delayTicks or with applyTick in the patch"
        );
        if !fields.contains_key("version") {
            fields.insert("version".into(), json!(self.latest_version() + 1));
        }
        let mut patch: HotPatch = serde_json::from_value(raw)?;
        if patch.digest.is_empty() {
            patch.digest = patch.compute_digest()?;
        }
        Ok(patch)
    }

    /// The highest version among the applied and scheduled patches, or 0.
    fn latest_version(&self) -> u32 {
        let applied = self.applied.iter().map(|a| a.version);
        let scheduled = self.scheduled.iter().map(|s| s.patch.version);
        applied.chain(scheduled).max().unwrap_or(0)
    }

    /// Validate upfront and schedule a `HotPatch` for future tick `apply_tick`.
    pub fn schedule(&mut self, run: &Run, patch: HotPatch, trace: &mut Trace) -> Result<Value> {
        let prepared = match self.validate_and_prepare(run, patch) {
            Ok(p) => p,
            Err(e) => {
                self.telemetry.rejected_invalid += 1;
                return Err(e);
            }
        };
        let wire = Self::wire_message(&prepared, "scheduled");
        let summary = json!({
            "patchId": prepared.patch.patch_id,
            "version": prepared.patch.version,
            "applyTick": prepared.patch.apply_tick,
            "digest": prepared.patch.digest,
            "status": "scheduled",
            "hasScript": prepared.cooked_bytecode.is_some(),
        });
        trace.note("hotpatch.schedule", "server", summary.clone());
        self.pending_broadcasts.push_back(wire);
        self.scheduled.push(prepared);
        self.scheduled.sort_by(|a, b| {
            a.patch
                .apply_tick
                .cmp(&b.patch.apply_tick)
                .then_with(|| a.patch.version.cmp(&b.patch.version))
                .then_with(|| a.patch.patch_id.cmp(&b.patch.patch_id))
        });
        self.telemetry.scheduled += 1;
        Ok(summary)
    }

    /// Cancel a scheduled (not-yet-applied) hot-patch before `apply_tick` and record rollback telemetry.
    pub fn rollback_scheduled(
        &mut self,
        patch_id: &str,
        reason: &str,
        current_tick: u32,
        trace: &mut Trace,
    ) -> Result<Value> {
        let pos = self
            .scheduled
            .iter()
            .position(|p| p.patch.patch_id == patch_id)
            .with_context(|| format!("no scheduled hotpatch {patch_id:?} to roll back"))?;
        let removed = self.scheduled.remove(pos);
        self.telemetry.rollbacks += 1;
        let msg = json!({
            "kind": "hotpatch_rollback",
            "patchId": removed.patch.patch_id,
            "version": removed.patch.version,
            "applyTick": removed.patch.apply_tick,
            "digest": removed.patch.digest,
            "reason": reason,
            "tick": current_tick,
        });
        self.pending_broadcasts.push_back(msg.clone());
        trace.note("hotpatch.rollback", "server", msg.clone());
        Ok(msg)
    }

    /// Apply all scheduled hot-patches whose `apply_tick == target_tick` to the authoritative `Run`.
    pub fn apply_due(
        &mut self,
        run: &mut Run,
        target_tick: u32,
        trace: &mut Trace,
    ) -> Result<Vec<AppliedPatchRecord>> {
        let mut due = Vec::new();
        let mut remaining = Vec::new();
        for p in self.scheduled.drain(..) {
            if p.patch.apply_tick == target_tick {
                due.push(p);
            } else {
                remaining.push(p);
            }
        }
        self.scheduled = remaining;
        let mut applied_now = Vec::new();
        for prepared in due {
            let before_digest = run.state.digest();
            if let Err(e) = apply_prepared_to_run(run, &prepared) {
                self.telemetry.rollbacks += 1;
                trace.note(
                    "hotpatch.rollback",
                    "server",
                    json!({
                        "patchId": prepared.patch.patch_id,
                        "version": prepared.patch.version,
                        "applyTick": target_tick,
                        "reason": e.to_string(),
                    }),
                );
                return Err(e);
            }
            let after_digest = run.state.digest();
            let rec = AppliedPatchRecord {
                patch_id: prepared.patch.patch_id.clone(),
                version: prepared.patch.version,
                apply_tick: prepared.patch.apply_tick,
                digest: prepared.patch.digest.clone(),
                script_sha256: prepared.script_sha256.clone(),
                tuning: prepared.patch.tuning.clone(),
                tables: prepared.patch.tables.clone(),
                description: prepared.patch.description.clone(),
                before_digest,
                after_digest: after_digest.clone(),
            };
            trace.note(
                "hotpatch.apply",
                "server",
                json!({
                    "patchId": rec.patch_id,
                    "version": rec.version,
                    "applyTick": rec.apply_tick,
                    "digest": rec.digest,
                    "afterDigest": after_digest,
                }),
            );
            self.applied.push(rec.clone());
            self.applied_prepared.push(prepared);
            self.telemetry.applied += 1;
            applied_now.push(rec);
        }
        Ok(applied_now)
    }

    /// Apply any patch targeting `target_tick` to a diagnostic replica (`confirmed` / `predicted`)
    /// so lockstep diagnostic replicas stay bit-identical to the authority.
    pub fn apply_for_replica(&self, run: &mut Run, target_tick: u32) -> Result<()> {
        for prepared in self
            .applied_prepared
            .iter()
            .chain(self.scheduled.iter())
            .filter(|p| p.patch.apply_tick == target_tick)
        {
            apply_prepared_to_run(run, prepared)?;
        }
        Ok(())
    }

    /// Record peer patch verification telemetry (`ok: true` or digest mismatch / rejection).
    #[allow(clippy::too_many_arguments)]
    pub fn record_peer_ack(
        &mut self,
        client: &str,
        patch_id: &str,
        version: u32,
        digest: &str,
        ok: bool,
        reason: Option<&str>,
        tick: u32,
        trace: &mut Trace,
    ) -> Value {
        if ok {
            self.telemetry.peer_acks += 1;
        } else {
            let entry = PeerRejection {
                client: client.to_owned(),
                patch_id: patch_id.to_owned(),
                version,
                digest: digest.to_owned(),
                reason: reason.unwrap_or("digest_mismatch").to_owned(),
                tick,
            };
            if self.telemetry.peer_rejections.len() < 256 {
                self.telemetry.peer_rejections.push(entry);
            }
            trace.note(
                "hotpatch.peerReject",
                client,
                json!({
                    "patchId": patch_id,
                    "version": version,
                    "digest": digest,
                    "reason": reason.unwrap_or("digest_mismatch"),
                }),
            );
        }
        json!({
            "recorded": true,
            "patchId": patch_id,
            "version": version,
            "ok": ok,
            "telemetry": self.telemetry,
        })
    }

    /// Baseline array of active applied patches and pending scheduled patches sent to
    /// late-joining or reconnecting peers in `sync` / `sync_projected`.
    pub fn baseline_entries(&self) -> Vec<Value> {
        let mut out = Vec::with_capacity(self.applied.len() + self.scheduled.len());
        for a in &self.applied {
            let mut item = json!({
                "patchId": a.patch_id,
                "version": a.version,
                "applyTick": a.apply_tick,
                "digest": a.digest,
                "status": "applied",
                "hasScript": a.script_sha256.is_some(),
                "scriptSha256": a.script_sha256,
                "tuning": a.tuning,
                "tables": a.tables,
            });
            if let Some(desc) = &a.description {
                item["description"] = json!(desc);
            }
            out.push(item);
        }
        for s in &self.scheduled {
            out.push(Self::wire_message(s, "scheduled"));
        }
        out
    }

    pub fn summary(&self) -> Value {
        json!({
            "applied": self.applied,
            "scheduled": self.scheduled.iter().map(|s| json!({
                "patchId": s.patch.patch_id,
                "version": s.patch.version,
                "applyTick": s.patch.apply_tick,
                "digest": s.patch.digest,
                "hasScript": s.cooked_bytecode.is_some(),
            })).collect::<Vec<_>>(),
            "telemetry": self.telemetry,
        })
    }

    pub fn to_checkpoint(&self) -> Option<HotPatchCheckpoint> {
        if self.applied.is_empty() && self.telemetry.scheduled == 0 && self.telemetry.rejected_invalid == 0 {
            return None;
        }
        let last_script = self
            .applied_prepared
            .iter()
            .rev()
            .find(|p| p.cooked_bytecode.is_some());
        Some(HotPatchCheckpoint {
            applied: self.applied.clone(),
            active_bytecode_b64: last_script
                .and_then(|p| p.cooked_bytecode.as_ref())
                .map(|b| STANDARD.encode(b)),
            active_script_source: last_script.and_then(|p| p.patch.script_source.clone()),
            telemetry: self.telemetry.clone(),
        })
    }

    pub fn restore_checkpoint(&mut self, run: &mut Run, cp: &HotPatchCheckpoint) -> Result<()> {
        self.applied = cp.applied.clone();
        self.telemetry = cp.telemetry.clone();
        if let Some(b64) = &cp.active_bytecode_b64 {
            let bytes = STANDARD
                .decode(b64)
                .context("invalid hotpatch bytecode in journal checkpoint")?;
            let mut next_project = run.template().clone();
            if let Some(src) = &cp.active_script_source {
                next_project
                    .scripts
                    .insert(next_project.game.rules.clone(), src.clone());
            }
            let prev_rev = run.revision_at("base").to_owned();
            let last_id = self
                .applied
                .last()
                .map_or("hotpatch", |a| a.patch_id.as_str());
            sim(run.reload_program(&next_project, &bytes, &prev_rev, last_id))?;
        }
        Ok(())
    }
}

/// A sealed build keeps the compiled program and only the names of its scripts,
/// so a new game script cannot be linked with the libraries and behaviors of
/// the build. The program of another build has them inside.
fn ensure_linkable(project: &world::Project) -> Result<()> {
    let Some(sdk) = project.game.play.as_ref().and_then(|p| p.sdk.as_ref()) else {
        return Ok(());
    };
    let used = sdk.libraries.values().chain(sdk.behaviors.values().map(|b| &b.script));
    for name in used {
        ensure!(
            project.scripts.get(name).is_some_and(|text| !text.trim().is_empty()),
            "scriptSource needs the script {name:?} as well, and the build of this room does not contain its source. Send the orders.psbc of a build of the changed game as scriptBytecodeB64"
        );
    }
    Ok(())
}

fn merge_json_table(dst: &mut Value, src: &Value) {
    if let (Some(dst_obj), Some(src_obj)) = (dst.as_object_mut(), src.as_object()) {
        for (k, v) in src_obj {
            if let Some(existing) = dst_obj.get_mut(k) {
                if existing.is_object() && v.is_object() {
                    merge_json_table(existing, v);
                    continue;
                }
            }
            dst_obj.insert(k.clone(), v.clone());
        }
    } else {
        *dst = src.clone();
    }
}

/// Apply one already-validated `PreparedPatch` atomically to `run`.
/// Rolls back state mutations if invariants fail.
pub(super) fn apply_prepared_to_run(run: &mut Run, prepared: &PreparedPatch) -> Result<()> {
    let saved_state = run.state.clone();
    let patch = &prepared.patch;

    // 1. Hot-swap Psychoscript bytecode via `Run::reload_program` (atomic on error!).
    if let Some(bytes) = &prepared.cooked_bytecode {
        let mut next_project = run.template().clone();
        if let Some(src) = &patch.script_source {
            next_project
                .scripts
                .insert(next_project.game.rules.clone(), src.clone());
        }
        let from_rev = run.revision_at("base").to_owned();
        let to_rev = format!("{}-v{}", patch.patch_id, patch.version);
        sim(run.reload_program(&next_project, bytes, &from_rev, &to_rev))?;
    }

    // 2. Apply runtime tuning overrides & non-structural table patches into `state.play`.
    if (!patch.tuning.is_empty() || !patch.tables.is_empty())
        && let Some(play) = run.state.play.as_mut()
    {
        if !patch.tuning.is_empty() {
            if let Some(stage) = run.nav.stage.as_deref() {
                for (k, v) in &patch.tuning {
                    if let Some(spec) = stage.param_specs.get(k)
                        && let Ok(parsed) = spec.parse_value(k, v)
                        && let Some(entry) = play.params.values.get_mut(k)
                    {
                        entry.value = parsed;
                        entry.source = world::params::ParamSource::Host;
                        entry.tick = run.state.tick;
                    }
                }
            }
            if !play.state.is_object() {
                play.state = json!({}).into();
            }
            let state_obj = play.state.as_object_mut().unwrap();
            let tuning_slot = state_obj
                .entry("tuning".to_owned())
                .or_insert_with(|| json!({}));
            if !tuning_slot.is_object() {
                *tuning_slot = json!({});
            }
            let tuning_obj = tuning_slot.as_object_mut().unwrap();
            for (k, v) in &patch.tuning {
                tuning_obj.insert(k.clone(), v.clone());
            }
        }

        if !patch.tables.is_empty() {
            if !play.state.is_object() {
                play.state = json!({}).into();
            }
            for (k, v) in &patch.tables {
                if let Some(rest) = k.strip_prefix("actors.")
                    && let Some((entity_id, comp_name)) = rest.split_once('.')
                    && let Some(sdk) = play.sdk.as_mut()
                    && let Some(member) = sdk.members.get_mut(entity_id)
                {
                    member.components.insert(comp_name.to_owned(), v.clone());
                    continue;
                }
                let state_obj = play.state.as_object_mut().unwrap();
                if let Some(existing) = state_obj.get_mut(k) {
                    merge_json_table(existing, v);
                } else {
                    state_obj.insert(k.clone(), v.clone());
                }
            }
        }
    }

    if let Err(e) = run.state.invariant() {
        run.state = saved_state;
        return Err(anyhow::Error::msg(e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{Network, Replica};
    use crate::testing::*;

    const BASE_SCRIPT: &str = r#"return {step(f){
        const mult = (f.state.tuning && f.state.tuning.scoreMult) || 1;
        const bonus = (f.state.rewards && f.state.rewards.bonus) || 0;
        const score = (f.state.score || 0) + mult + bonus;
        return {state: {...f.state, score, rulesVer: 1}};
    }}"#;

    const PATCHED_SCRIPT: &str = r#"return {step(f){
        const mult = (f.state.tuning && f.state.tuning.scoreMult) || 1;
        const bonus = (f.state.rewards && f.state.rewards.bonus) || 0;
        const score = (f.state.score || 0) + mult * 10 + bonus;
        return {state: {...f.state, score, rulesVer: 2}};
    }}"#;

    #[test]
    fn synchronized_hotpatch_application_invalid_rejection_standby_parity_and_late_joiner() {
        let source = scripted_source(BASE_SCRIPT);
        let cfg = scripted_config(&source, axis_seats(2));
        let mut host = Network::scripted("net_hotpatch", cfg, source);
        let hs = host.room.config.handshake();
        host.record(
            "network.join",
            json!({"client": "alice", "seat": 0, "handshake": hs}),
        )
        .unwrap();
        host.record("network.advance", json!({"ticks": 3, "settle": true}))
            .unwrap();
        assert_eq!(host.room.tick(), 3);
        let digest_before_invalid = host.room.server.run.state.digest();
        assert_eq!(
            host.room.server.run.state.play.as_ref().unwrap().state["score"],
            json!(3)
        );

        // 1. Invalid Psychoscript syntax is rejected atomically upfront with ZERO room mutation!
        let bad_patch = HotPatch {
            patch_id: "bad-syntax".into(),
            version: 1,
            apply_tick: 5,
            script_source: Some("return { step(f { BROKEN SYNTAX }}}".into()),
            script_bytecode_b64: None,
            tuning: BTreeMap::new(),
            tables: BTreeMap::new(),
            description: None,
            digest: String::new(),
        }
        .seal()
        .unwrap();
        assert!(
            host.room
                .apply(&scripted_source(BASE_SCRIPT), "network.hotpatch", &json!({"patch": bad_patch}))
                .is_err()
        );
        assert_eq!(host.room.server.run.state.digest(), digest_before_invalid);
        assert!(host.room.hotpatches.scheduled.is_empty());
        assert_eq!(host.room.hotpatches.telemetry.rejected_invalid, 1);

        // 2. Patch with applyTick <= currentTick is rejected atomically!
        let past_patch = HotPatch {
            patch_id: "too-late".into(),
            version: 1,
            apply_tick: 3,
            script_source: None,
            script_bytecode_b64: None,
            tuning: BTreeMap::from([("scoreMult".into(), json!(2))]),
            tables: BTreeMap::new(),
            description: None,
            digest: String::new(),
        }
        .seal()
        .unwrap();
        assert!(
            host.room
                .apply(&scripted_source(BASE_SCRIPT), "network.hotpatch", &json!({"patch": past_patch}))
                .is_err()
        );

        // 3. Valid hot-patch combining Psychoscript update + tuning override + table patch at applyTick=5!
        let valid_patch = HotPatch {
            patch_id: "balance-v1".into(),
            version: 1,
            apply_tick: 5,
            script_source: Some(PATCHED_SCRIPT.into()),
            script_bytecode_b64: None,
            tuning: BTreeMap::from([("scoreMult".into(), json!(2))]),
            tables: BTreeMap::from([("rewards".into(), json!({"bonus": 5}))]),
            description: Some("10x score multiplier + bonus table".into()),
            digest: String::new(),
        }
        .seal()
        .unwrap();
        let expected_digest = valid_patch.digest.clone();
        host.record("network.hotpatch", json!({"patch": valid_patch}))
            .unwrap();
        let broadcasts = host.room.hotpatches.drain_broadcasts();
        assert_eq!(broadcasts.len(), 1);
        assert_eq!(broadcasts[0]["kind"], "hotpatch");
        assert_eq!(broadcasts[0]["patchId"], "balance-v1");
        assert_eq!(broadcasts[0]["applyTick"], 5);
        assert_eq!(broadcasts[0]["digest"], expected_digest);

        // Tick 4 still runs v1 rules (score: 3 + 1 = 4, rulesVer: 1).
        host.record("network.advance", json!({"ticks": 1, "settle": true}))
            .unwrap();
        assert_eq!(
            host.room.server.run.state.play.as_ref().unwrap().state["rulesVer"],
            json!(1)
        );
        assert_eq!(
            host.room.server.run.state.play.as_ref().unwrap().state["score"],
            json!(4)
        );

        // Tick 5 applies the patch atomically BEFORE stepping tick 5!
        // Score becomes: 4 + (2 * 10) + 5 = 29, rulesVer = 2!
        let step5 = host
            .record("network.advance", json!({"ticks": 1, "settle": true}))
            .unwrap();
        assert_eq!(step5["converged"], true, "diagnostic replica must converge across hotpatch!");
        assert_eq!(
            host.room.server.run.state.play.as_ref().unwrap().state["rulesVer"],
            json!(2)
        );
        assert_eq!(
            host.room.server.run.state.play.as_ref().unwrap().state["score"],
            json!(29)
        );
        assert_eq!(host.room.hotpatches.applied.len(), 1);

        // 4. Standby replica replays the journal from op 0 and lands on the EXACT SAME world digest!
        let repl = host.replicate(0, 1 << 20).unwrap();
        let cfg_clone: Config = serde_json::from_value(repl["config"].clone()).unwrap();
        let mut standby = Replica::new(&host.id, cfg_clone, scripted_source(BASE_SCRIPT)).unwrap();
        standby.extend(&repl).unwrap();
        assert_eq!(
            standby.room.server.run.state.digest(),
            host.room.server.run.state.digest(),
            "standby replica MUST apply scheduled hotpatch at applyTick with identical digest"
        );
        assert_eq!(standby.room.hotpatches.applied.len(), 1);
        assert_eq!(standby.room.hotpatches.applied[0].digest, expected_digest);

        // 5. Late-joining peer receives active applied patches in its `sync` baseline!
        host.record(
            "network.join",
            json!({"client": "bob", "seat": 1, "handshake": hs}),
        )
        .unwrap();
        let bob_baseline = host.room.sync("bob", 1, None, None).unwrap();
        let baseline_patches = bob_baseline["hotpatches"]
            .as_array()
            .expect("late-joiner baseline must include active hotpatches");
        assert_eq!(baseline_patches.len(), 1);
        assert_eq!(baseline_patches[0]["patchId"], "balance-v1");
        assert_eq!(baseline_patches[0]["status"], "applied");
        assert_eq!(baseline_patches[0]["digest"], expected_digest);

        // 6. Peer digest rejection telemetry & rollback tracking work cleanly.
        let rej = host.room.hotpatches.record_peer_ack(
            "bob",
            "balance-v1",
            1,
            "bad-digest",
            false,
            Some("digest_mismatch"),
            5,
            &mut host.room.trace,
        );
        assert_eq!(rej["telemetry"]["peerRejections"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn scheduled_hotpatch_rollback_cancels_before_apply_tick_and_projected_baseline_includes_patches() {
        let source = scripted_source(BASE_SCRIPT);
        let mut cfg = scripted_config(&source, axis_seats(2));
        cfg.mode = ReplicationMode::Projected;
        cfg.diagnostics = DiagnosticsMode::Off;
        let mut room = Room::new(cfg, &source).unwrap();
        join(&mut room, &source, "alice", 0).unwrap();
        room.apply(&source, "network.advance", &json!({"ticks": 2}))
            .unwrap();

        let p_cancel = HotPatch {
            patch_id: "cancel-me".into(),
            version: 1,
            apply_tick: 5,
            script_source: Some(PATCHED_SCRIPT.into()),
            script_bytecode_b64: None,
            tuning: BTreeMap::from([("scoreMult".into(), json!(99))]),
            tables: BTreeMap::new(),
            description: None,
            digest: String::new(),
        }
        .seal()
        .unwrap();
        room.apply(&source, "network.hotpatch", &json!({"patch": p_cancel}))
            .unwrap();
        assert_eq!(room.hotpatches.scheduled.len(), 1);

        // Rollback before tick 5 -> cancelled cleanly, zero script/tuning change at tick 5!
        room.apply(
            &source,
            "network.hotpatch.rollback",
            &json!({"patchId": "cancel-me", "reason": "bad_canary"}),
        )
        .unwrap();
        assert_eq!(room.hotpatches.scheduled.len(), 0);
        assert_eq!(room.hotpatches.telemetry.rollbacks, 1);

        room.apply(&source, "network.advance", &json!({"ticks": 4}))
            .unwrap();
        assert_eq!(
            room.server.run.state.play.as_ref().unwrap().state["rulesVer"],
            json!(1),
            "rolled-back patch must NOT execute at its former applyTick"
        );

        // Schedule a real patch at tick 8 and verify late-joiner projected baseline includes it!
        let p_real = HotPatch {
            patch_id: "tuning-v2".into(),
            version: 2,
            apply_tick: 8,
            script_source: None,
            script_bytecode_b64: None,
            tuning: BTreeMap::from([("scoreMult".into(), json!(5))]),
            tables: BTreeMap::new(),
            description: None,
            digest: String::new(),
        }
        .seal()
        .unwrap();
        room.apply(&source, "network.hotpatch", &json!({"patch": p_real}))
            .unwrap();
        room.apply(&source, "network.advance", &json!({"ticks": 3}))
            .unwrap();
        join(&mut room, &source, "bob", 1).unwrap();
        let proj = room.sync_projected("bob", 1, None, None, None).unwrap();
        let patches = proj.json["hotpatches"].as_array().unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0]["patchId"], "tuning-v2");
        assert_eq!(patches[0]["status"], "applied");

        // A command that counts from the tick at which it arrives and leaves
        // out the version, as one sent to a running match does.
        let tick = room.tick();
        let short = json!({"patchId": "tuning-v3", "tuning": {"scoreMult": 7}});
        let done = room
            .apply(&source, "network.hotpatch", &json!({"patch": short, "delayTicks": 2}))
            .unwrap();
        assert_eq!(done["hotpatch"]["applyTick"], tick + 2);
        assert_eq!(done["hotpatch"]["version"], 3);
        for (args, reason) in [
            (json!({"patch": {"patchId": "never", "tuning": {"scoreMult": 1}}}), "delayTicks"),
            (json!({"patch": {"patchId": "never", "tuning": {"scoreMult": 1}, "applyTick": 90}, "delayTicks": 2}), "not both"),
            (json!({"patch": {"patchId": "never", "tuning": {"scoreMult": 1}}, "delayTicks": 0}), "at least 1"),
        ] {
            let refused = room.apply(&source, "network.hotpatch", &args).unwrap_err();
            assert!(refused.to_string().contains(reason), "{refused}");
        }
        assert_eq!(room.hotpatches.scheduled.len(), 1);
        room.apply(&source, "network.advance", &json!({"ticks": 2}))
            .unwrap();
        assert_eq!(
            room.server.run.state.play.as_ref().unwrap().state["tuning"]["scoreMult"],
            json!(7)
        );
    }

    fn sdk_script(mult: u32) -> String {
        format!(
            "return {{step(f){{f.state.score=(f.state.score||0)+useLibrary('scoring').points({mult});return {{}}}}}}"
        )
    }
    /// A game whose script uses a library while a behavior runs beside it.
    fn sdk_project(mult: u32) -> world::Project {
        let mut p = project::template("blank").unwrap();
        p.game.play.as_mut().unwrap().sdk = serde_json::from_value(json!({
            "version": 1,
            "libraries": {"scoring": "scoring"},
            "behaviors": {"count": {"script": "count", "state": {
                "type": "object", "properties": {"n": {"type": "integer", "default": 0}}}}},
        }))
        .unwrap();
        p.scene.entities.push(
            serde_json::from_value(json!({"id": "mover", "name": "Mover",
                "components": {"Transform": {}, "Driver": {"bindings": {"count": {"module": "count"}}}}}))
            .unwrap(),
        );
        p.scripts.insert("scoring".into(), "return {points(mult){return 3*mult}}".into());
        p.scripts.insert("count".into(), "return {onTick(c){c.state.n=c.state.n+1}}".into());
        p.scripts.insert(p.game.rules.clone(), sdk_script(mult));
        p
    }

    #[test]
    fn a_new_script_keeps_the_libraries_and_behaviors_of_an_sdk_game() {
        let project = sdk_project(1);
        let code = project::compile(&project).unwrap();
        let bytecode = STANDARD.encode(project::compile(&sdk_project(10)).unwrap());
        let sealed = project::strip_world(&project, std::path::Path::new(".")).unwrap();
        let play = |project: &world::Project, patch: Value| {
            let source = || Source { project: project.clone(), code: code.clone(), seal: "test-seal".into() };
            let config = scripted_config(&source(), axis_seats(1));
            let mut host = Network::scripted("net_sdk", config.clone(), source());
            let mut standby = Replica::new("net_sdk", config, source()).unwrap();
            let seen = |room: &Room| {
                let play = room.server.run.state.play.clone().unwrap();
                let count = play.sdk.unwrap().members["mover"].bindings["count"].state["n"].clone();
                (play.state["score"].clone(), count)
            };
            host.record("network.advance", json!({"ticks": 3, "settle": true})).unwrap();
            assert_eq!(seen(&host.room), (json!(9), json!(3)));
            let mut patch = patch;
            for (key, value) in [("patchId", json!("sdk")), ("version", json!(1)), ("applyTick", json!(5))] {
                patch[key] = value;
            }
            let before = host.room.server.run.state.digest();
            let scheduled = host.record("network.hotpatch", json!({"patch": patch}));
            assert_eq!(host.room.server.run.state.digest(), before);
            scheduled.map_err(|e| format!("{e:#}"))?;
            host.record("network.advance", json!({"ticks": 3, "settle": true})).unwrap();
            standby.extend(&host.replicate(0, usize::MAX).unwrap()).unwrap();
            assert_eq!(seen(&standby.room), seen(&host.room));
            Ok::<_, String>(seen(&host.room))
        };
        // Tick 4 scores 3, the two after it 30 each. The behavior goes on.
        let patched = Ok((json!(12 + 60), json!(6)));
        assert_eq!(play(&project, json!({"scriptSource": sdk_script(10)})), patched);
        // The build of a real room has no sources to link with.
        let refused = play(&sealed, json!({"scriptSource": sdk_script(10)})).unwrap_err();
        assert!(refused.contains("needs the script \"scoring\""), "{refused}");
        assert_eq!(play(&sealed, json!({"scriptBytecodeB64": bytecode})), patched);
        // A program that was compiled on its own cannot take over the match.
        let bare = STANDARD.encode(world::cook_rules(&sdk_script(10)).unwrap());
        let refused = play(&sealed, json!({"scriptBytecodeB64": bare})).unwrap_err();
        assert!(refused.contains("cannot take over"), "{refused}");
    }
}
