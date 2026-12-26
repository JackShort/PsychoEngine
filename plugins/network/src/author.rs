//! Authoring plugin (`NetworkPlugin: AuthorPlugin`) registering all `network.*` commands.

use crate::NetworkPlugin;
use anyhow::Result;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry};
use serde_json::Value;
use std::sync::Arc;

struct CommandSpec {
    name: &'static str,
    grant: &'static str,
    effect: &'static str,
    signature: &'static str,
    result: &'static str,
    summary: &'static str,
}

const NETWORK_SPECS: &[CommandSpec] = &[
    CommandSpec {
        name: "network.services",
        grant: "execute",
        effect: "read",
        signature: "space? query?:object",
        result: "space provider configured:boolean pending:integer total:integer result:object",
        summary: "Inspect private local game services. Query kinds are summary, pending, operation, identity, lobby, lobbies, channel, leaders, save and conflict. No external provider, upload or background writes.",
    },
    CommandSpec {
        name: "network.enqueue",
        grant: "execute",
        effect: "network",
        signature: "space? operation change:object requestKey",
        result: "space provider operation kind status",
        summary: "Queue one local service write under a stable operation ID. Change kinds are identity, lobby, join, leave, close, publish, score, save and resolve. Use network.flush to apply it. Publish references a verified local network.export package.",
    },
    CommandSpec {
        name: "network.flush",
        grant: "execute",
        effect: "network",
        signature: "space? operation requestKey",
        result: "space provider operation kind status result:object",
        summary: "Apply one queued operation transactionally. A divergent save returns conflict with the operation ID. Inspect both versions through network.services before resolving.",
    },
    CommandSpec {
        name: "network.cancel",
        grant: "execute",
        effect: "network",
        signature: "space? operation requestKey",
        result: "space provider operation kind status",
        summary: "Cancel a pending service write. A committed operation cannot be cancelled.",
    },
    CommandSpec {
        name: "network.open",
        grant: "execute",
        effect: "network",
        signature: "build seed?:integer seats?:array snapshotTicks?:integer maxPrediction?:integer graceTicks?:integer lagTicks?:integer link?:object mode? diagnostics? diagnosticsSample?:integer relevancy?:object compactInputs?:boolean checkpointJournal?:boolean retainRecording?:boolean checkpointBytes?:integer checkpointOps?:integer requestKey",
        result: "network build revision tick:integer version:integer ownership:array handshake:object",
        summary: "Start a local authoritative server from a sealed build for up to 254 seats. Assign scripted control axes, entities and optional team per seat. Pass mode:'projected' for server-projected per-client relevancy, declarative visibility redaction, priority byte budgets, parent-before-child ordering and 0xB1 binary deltas; keep default mode:'lockstep' for deterministic rollback. Pass diagnostics:'off'|'sampled'|'all' to control host diagnostic replicas (defaults to off above 16 seats or in projected mode) and checkpointJournal:true for checkpointed ring journals past 8 MiB.",
    },
    CommandSpec {
        name: "network.join",
        grant: "execute",
        effect: "network",
        signature: "network client seat:integer handshake?:object link?:object interest?:object version?:integer requestKey",
        result: "network client seat:integer generation:integer ownership:array baseline:object",
        summary: "Reserve an available seat and verify a baseline in a new independent replica. Optionally filter replicated poses by interest.",
    },
    CommandSpec {
        name: "network.input",
        grant: "execute",
        effect: "network",
        signature: "network client tick?:integer sequence?:integer input?:object command?:object condition?:object delayTicks?:integer generation?:integer version?:integer requestKey",
        result: "network client sequence:integer requestedTick:integer pending:integer",
        summary: "Propose one owned axis map or order. Only the authority may commit it. A condition can test historical range within lagTicks.",
    },
    CommandSpec {
        name: "network.advance",
        grant: "execute",
        effect: "network",
        signature: "network ticks:integer settle?:boolean version?:integer requestKey",
        result: "network tick:integer confirmedTick:integer advanced:integer converged:boolean clients:array",
        summary: "Step the server and independent clients. Settle drains reliable packets without advancing the game clock.",
    },
    CommandSpec {
        name: "network.link",
        grant: "execute",
        effect: "network",
        signature: "network client link:object version?:integer requestKey",
        result: "network client link:object",
        summary: "Change seeded one-way latency, jitter and retry in ticks and loss probability in [0,1] for a client's two reliable channels.",
    },
    CommandSpec {
        name: "network.inject",
        grant: "execute",
        effect: "network",
        signature: "network client tick:integer entity field add:number version?:integer requestKey",
        result: "network client diagnostic:boolean targetTick:integer",
        summary: "Offset a private replica transform on one committed tick. This diagnostic intervention never modifies the authority or a project.",
    },
    CommandSpec {
        name: "network.disconnect",
        grant: "execute",
        effect: "network",
        signature: "network client version?:integer requestKey",
        result: "network client graceUntil:integer ack:integer",
        summary: "Release held controls and reserve the seat for a bounded reconnect window.",
    },
    CommandSpec {
        name: "network.reconnect",
        grant: "execute",
        effect: "network",
        signature: "network client handshake?:object link?:object interest?:object version?:integer requestKey",
        result: "network client generation:integer seat:integer baseline:object",
        summary: "Reconnect during grace, with a fresh baseline, a new invitation generation and no duplicate acknowledged input.",
    },
    CommandSpec {
        name: "network.hotpatch",
        grant: "execute",
        effect: "network",
        signature: "network patch:object delayTicks?:integer version?:integer requestKey",
        result: "network hotpatch:object",
        summary: "Schedule a live patch of the script, tuning or tables of a running room without disconnecting anyone. The patch has a patchId and any of scriptSource or scriptBytecodeB64, tuning and tables. It applies delayTicks after the command, or at the patch's own applyTick. An invalid patch changes nothing.",
    },
    CommandSpec {
        name: "network.hotpatch.rollback",
        grant: "execute",
        effect: "network",
        signature: "network patchId reason? version?:integer requestKey",
        result: "network hotpatch:object",
        summary: "Cancel a scheduled hot patch before its tick and tell the players. A patch that has applied stays.",
    },
    CommandSpec {
        name: "network.inspect",
        grant: "execute",
        effect: "read",
        signature: "network client? view? fields?:array",
        result: "network build revision tick:integer world:object ownership:array clients:array server:object clock?:any",
        summary: "Inspect server, confirmed or predicted state. Optional fields are JSON pointers. Examine ACKs, backlog, bytes, dropped packets and prediction errors.",
    },
    CommandSpec {
        name: "network.actors",
        grant: "execute",
        effect: "read",
        signature: "network client? view? entity? alpha?:number cursor? limit?:integer",
        result: "network tick:integer sampleTick:integer rows:array total:integer",
        summary: "Page authoritative, confirmed, predicted or replicated actors. Interpolate remote replicated poses with alpha from zero to one.",
    },
    CommandSpec {
        name: "network.history",
        grant: "execute",
        effect: "read",
        signature: "network client? kind? from?:integer to?:integer cursor? limit?:integer",
        result: "network tick:integer rows:array total:integer discarded:integer",
        summary: "Page packet, input, decision, replication, prediction, rollback, repair and event history over a half-open tick range.",
    },
    CommandSpec {
        name: "network.compare",
        grant: "execute",
        effect: "read",
        signature: "network client? from?:integer to?:integer",
        result: "network first?:any mismatches:integer confirmedTick:integer converged:boolean",
        summary: "Locate the first divergent committed tick before repair by system, entity, component and field. Prediction errors are tracked separately.",
    },
    CommandSpec {
        name: "network.query",
        grant: "execute",
        effect: "read",
        signature: "network tick:integer query:object",
        result: "network sampleTick:integer ageTicks:integer hits:array sampleDigest",
        summary: "Run a physics query against authoritative history within the lag compensation window, preserving the present world.",
    },
    CommandSpec {
        name: "network.recording",
        grant: "execute",
        effect: "read",
        signature: "network client? lossless?:boolean",
        result: "network recording:object recordingText? eventHash diagnostic:boolean",
        summary: "Export a committed server or client recording for verification, replay or film. Set lossless to keep exact JSON input tokens for recordingText.",
    },
    CommandSpec {
        name: "network.export",
        grant: "execute",
        effect: "export",
        signature: "network path effects?:object seatMenus?:array requestKey",
        result: "path build revision manifestSha256 files:integer bytes:integer verified:boolean seats:array requiresHost:boolean",
        summary: "Package the room's sealed browser player, controls, portable interface, audio and network runtime beneath dist. Map event names to label, cue and durationMs through effects. Optional seatMenus lists local activation node IDs per seat. Serve with network.listen.",
    },
    CommandSpec {
        name: "network.verify",
        grant: "execute",
        effect: "read",
        signature: "network path",
        result: "path build revision manifestSha256 files:integer bytes:integer verified:boolean requiresHost:boolean",
        summary: "Verify the multiplayer package, its sealed build, seat layout and every file against the local export receipt.",
    },
    CommandSpec {
        name: "network.listen",
        grant: "execute",
        effect: "network",
        signature: "network clients?:array ttlSeconds?:integer transport? package? presentation?:boolean bind? publicUrl? allowOrigins?:array relay? relayToken? lobby?:boolean joinCode? maxSpectators?:integer autoStartTicks?:integer minReady?:integer standby?:boolean datagram?:boolean datagramLoss?:integer requestKey",
        result: "network url wsUrl? room? listener invitations:object handshake:object expiresAt:integer presentation:boolean transport playable:boolean lobby?:boolean joinCode? shareUrl? maxSpectators?:integer roster?:object standbyToken? datagram?:object",
        summary: "Start a multiplayer listener for up to 254 seats. Choose http for loopback browser play, ws for direct LAN or reverse-proxied WebSocket with server push and 0xB1 binary deltas (optional bind, publicUrl, allowOrigins), relay for outbound NAT-friendly room relay (pass relay ws:// or wss:// URL), or tcp-json for native peers. Pass lobby:true (with optional joinCode, maxSpectators up to 32, autoStartTicks, minReady) for shareable join-code seat claiming, ready-up and read-only spectators without pre-minting invitations. Pass the path from network.export for a playable browser. Pass standby:true with ws or relay to get a standbyToken for network.standby. Pass datagram:true with ws to add a WebTransport datagram port for input and binary/JSON tick deltas; datagramLoss (0–90 percent) drops datagrams for diagnosis. Keep invitations, join codes and standby tokens private.",
    },
    CommandSpec {
        name: "network.standby",
        grant: "execute",
        effect: "network",
        signature: "host token transport? bind? publicUrl? allowOrigins?:array relay? relayToken? package? presentation?:boolean ttlSeconds?:integer takeoverSeconds?:integer datagram?:boolean datagramLoss?:integer requestKey",
        result: "network url wsUrl room? listener standby:boolean following takeoverSeconds:integer expiresAt:integer handshake:object standbyToken datagram?:object",
        summary: "Follow another host's room for host migration. Pass the room's wsUrl as host and its standbyToken as token. This project needs the same sealed build. The standby replays the journal (including checkpoints) on its own listener (ws or relay) and becomes the authority when the host has not answered for takeoverSeconds (2–120, default 5). Roster and migrate pushes carry optional WebTransport datagram metadata so browsers rebind UDP datagrams to the promoted host seamlessly.",
    },
    CommandSpec {
        name: "network.play",
        grant: "execute",
        effect: "network",
        signature: "network listener ticks:integer version?:integer requestKey",
        result: "network clock:object",
        summary: "Grant a live local listener 1–3600 ticks of host-paced simulation at 60 Hz. Returns immediately. Read clock on network.inspect to see the target and progress.",
    },
    CommandSpec {
        name: "network.pause",
        grant: "execute",
        effect: "network",
        signature: "network clock? version?:integer requestKey",
        result: "network clock?:any",
        summary: "Stop the active local clock between complete tick batches. Pass its clock ID to avoid stopping a replacement. Resume with network.play or use network.advance.",
    },
    CommandSpec {
        name: "network.close",
        grant: "execute",
        effect: "network",
        signature: "network version?:integer requestKey",
        result: "network closed:boolean tick:integer",
        summary: "End local multiplayer and its browser listener. Existing diagnostics remain readable.",
    },
];

/// Build all dynamic [`CommandDef`] entries owned by [`NetworkPlugin`].
pub fn command_defs() -> Vec<CommandDef> {
    NETWORK_SPECS
        .iter()
        .map(|spec| {
            let op = spec.name;
            CommandDef {
                name: spec.name,
                domain: "network",
                grant: spec.grant,
                effect: spec.effect,
                signature: spec.signature,
                result: spec.result,
                summary: spec.summary,
                handler: Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
                    crate::dispatch(ctx.db()?, ctx.session()?, op, args)
                }),
            }
        })
        .collect()
}

/// Register all `network.*` commands into a [`CommandRegistry`].
pub fn register_network_commands(reg: &mut CommandRegistry) -> Result<()> {
    for def in command_defs() {
        reg.register(def)?;
    }
    Ok(())
}

impl AuthorPlugin for NetworkPlugin {
    fn id(&self) -> world::plugin::PluginId {
        "network"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_network_commands(reg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::service::{GRANTS, Service};
    use serde_json::json;
    use std::collections::BTreeSet;

    #[test]
    fn network_plugin_exposes_all_27_commands_with_valid_metadata() {
        assert_eq!(NetworkPlugin.id(), "network");
        let defs = command_defs();
        assert_eq!(defs.len(), 27);

        let mut names = BTreeSet::new();
        let mut mcp_names = BTreeSet::new();
        for def in &defs {
            assert!(def.name.starts_with("network."), "unexpected command {}", def.name);
            assert_eq!(def.domain, "network");
            assert!(GRANTS.contains(&def.grant), "unknown grant {} on {}", def.grant, def.name);
            assert!(!def.effect.is_empty());
            assert!(!def.summary.trim().is_empty());
            assert!(names.insert(def.name), "duplicate command {}", def.name);
            assert!(
                mcp_names.insert(def.name.replace('.', "_")),
                "duplicate MCP tool name for {}",
                def.name
            );
        }

        // Before Wave 5A wiring deletes the static rows from engine::registry::COMMANDS,
        // verify byte-for-byte parity with every static network.* command in registry.rs.
        // After wiring removes them, verify CommandRegistry::register succeeds cleanly.
        let static_net: Vec<_> = engine::registry::COMMANDS
            .iter()
            .filter(|c| c.name.starts_with("network."))
            .collect();
        if static_net.is_empty() {
            let mut reg = CommandRegistry::new();
            NetworkPlugin
                .register_commands(&mut reg)
                .expect("NetworkPlugin commands should register cleanly");
            assert_eq!(reg.len(), 27);
        } else {
            assert_eq!(static_net.len(), defs.len());
            for (builtin, def) in static_net.iter().zip(defs.iter()) {
                assert_eq!(def.name, builtin.name);
                assert_eq!(def.grant, builtin.grant);
                assert_eq!(def.effect, builtin.effect);
                assert_eq!(def.signature, builtin.signature);
                assert_eq!(def.result, builtin.result);
                assert_eq!(def.summary, builtin.summary);
            }
        }
    }

    #[test]
    fn network_plugin_handler_requires_active_session_and_delegates_to_dispatch() {
        let svc = Service::local();
        let ctx = AuthorCtx::new(&svc, None);
        let defs = command_defs();
        let services_def = defs
            .iter()
            .find(|d| d.name == "network.services")
            .expect("network.services command");
        let err = (services_def.handler)(&ctx, &json!({})).expect_err("sessionless call must fail");
        let msg = engine::error::message("network.services", &err);
        assert_eq!(msg["code"], "session_required");
    }
}
