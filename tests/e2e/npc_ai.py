"""End-to-end CLI, MCP, and Psychoscript verification for Area 2 NPC AI:
declarative policies (`npc.policy.*`, `Policy` component, auto-trace),
scored spatial queries (`type: "spots"`, `npc.spots`), and entity-owned
claimable spots / 3D navmesh squad slots (`Spot` component, `claimSpot`)."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def exercise(binary, temp):
    project = temp / "npc-ai"
    env = dict(os.environ, ENGINE_STATE=str(temp / "sessions"))
    env.pop("ENGINE_SOCKET", None)
    session = None

    def call(op, **args):
        if session:
            args["session"] = session
        proc = subprocess.run(
            [binary, op, json.dumps(args)],
            text=True,
            capture_output=True,
            env=env,
            timeout=120,
        )
        assert not proc.returncode, (op, proc.stdout[:1200], proc.stderr[:500])
        return json.loads(proc.stdout)

    # Verify schema discovery & TypeScript declarations include Area 2 surfaces (global ops, no session).
    types = call("sdk.types")["declarations"]
    for sym in ["claimSpot", "releaseSpot", "SpotsQuery", "NpcPolicyCursor"]:
        assert sym in types, f"missing {sym} in sdk.types"
    assert call("schema.describe", name="Policy")["name"] == "Policy"
    assert call("schema.describe", name="Spot")["name"] == "Spot"

    created = call("project.create", template="blank", path=str(project), requestKey="new")
    session = call("session.open", project=str(project), requestKey="open")["session"]

    game_script = r"""
    return {
      step(f) {
        const actors = {}
        const npc = {}
        const watcher = f.npc.agents.watcher
        if (f.tick === 1) {
          f.request("bestCover", {
            type: "spots",
            actor: "watcher",
            from: {kind: "spots", tags: ["cover"], unclaimed: true},
            criteria: [
              {kind: "reachable", filter: true},
              {kind: "coverFrom", from: "enemy", filter: true, weight: 2.0},
              {kind: "exposure", max: 4.0, weight: 1.5}
            ]
          })
          // Move squad leader so child formation slot follows its live world transform!
          actors.leader = {translation: [2, 0.9, 1]}
          npc.claims = [{agent: "watcher", spot: "slot_left"}]
        }
        if (f.tick === 2 && f.results.bestCover?.candidates?.length) {
          npc.releases = [{agent: "watcher", spot: "slot_left"}]
          npc.claims = [{agent: "watcher", spot: f.results.bestCover.candidates[0].id}]
          // Hide enemy so tick 3+ triggers chase -> search once minTicks elapses.
          actors.enemy = {visible: false}
        }
        return {
          actors,
          npc,
          state: {
            mode: watcher.policy.mode,
            reason: watcher.policy.reason,
            coverPick: f.results.bestCover?.candidates?.[0]?.id ?? f.state.coverPick ?? null,
            claimed: watcher.claims.map(c => c.spot),
            slotPos: f.npc.spots.slot_left.position
          }
        }
      }
    }
    """

    base = created["revision"]
    patched = call(
        "scene.patch",
        base=base,
        requestKey="setup",
        ops=[
            {
                "op": "game.set",
                "field": "play",
                "value": {
                    "sdk": {"version": 1},
                    "navigation": {"bounds": [-8, -8, 8, 8], "cell": 0.5},
                    "npc": {
                        "profiles": {"sentry": {"range": 16, "fov": 120}},
                        "agents": {},
                        "facts": {"alert": {"type": "boolean"}},
                        "ambient": 0.1,
                        "lights": {
                            "lamp": {
                                "origin": [-4, 2, -2],
                                "radius": 4.0,
                                "intensity": 4.0,
                                "shadows": False,
                            }
                        },
                        "traceDepth": 8,
                    },
                },
            },
            {
                "op": "npc.policy.set",
                "id": "guard_policy",
                "value": {
                    "entry": "patrol",
                    "modes": {
                        "patrol": {},
                        "chase": {"minTicks": 2, "cooldown": 2},
                        "search": {"timeout": 2},
                    },
                    "transitions": [
                        {
                            "from": "patrol",
                            "to": "chase",
                            "when": [{"sensor": "hasVisible"}],
                            "reason": "enemy_sighted",
                        },
                        {
                            "from": "chase",
                            "to": "search",
                            "when": [{"sensor": "hasVisible", "value": False}],
                            "reason": "lost_enemy",
                        },
                        {"from": "search", "to": "patrol", "onTimeout": True},
                    ],
                },
            },
            {
                "op": "create",
                "id": "watcher",
                "at": [-2, 0.9, 0],
                "components": {
                    "Driver": {},
                    "Body": {
                        "kind": "kinematic",
                        "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6},
                    },
                    "Policy": {
                        "policy": "guard_policy",
                        "profile": "sentry",
                        "targets": ["enemy"],
                        "team": "blue",
                    },
                },
            },
            {
                "op": "create",
                "id": "leader",
                "at": [0, 0.9, 1],
                "components": {
                    "Driver": {},
                    "Body": {
                        "kind": "kinematic",
                        "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6},
                    },
                },
            },
            {
                "op": "create",
                "id": "slot_left",
                "parent": "leader",
                "at": [-1.5, -0.9, 1.0],
                "components": {
                    "Spot": {"tags": ["formation"], "snapToNav": True, "leaseTicks": 5}
                },
            },
            {
                "op": "create",
                "id": "enemy",
                "at": [0, 0.9, -4],
                "components": {
                    "Driver": {},
                    "Body": {
                        "kind": "kinematic",
                        "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6},
                    },
                },
            },
            {
                "op": "create",
                "id": "wall",
                "at": [-2.5, 1.5, -1],
                "components": {
                    "Body": {
                        "kind": "static",
                        "shape": {"type": "box", "halfExtents": [0.3, 1.5, 3.0]},
                    }
                },
            },
            {
                "op": "create",
                "id": "cover_dark",
                "at": [-4, 0, 1],
                "components": {"Spot": {"tags": ["cover"], "snapToNav": True}},
            },
            {
                "op": "create",
                "id": "cover_lit",
                "at": [-4, 0, -2],
                "components": {"Spot": {"tags": ["cover"], "snapToNav": True}},
            },
            {"op": "script.set", "id": "game", "source": game_script},
        ],
    )
    revision = patched["revision"]
    assert call("project.validate")["verdict"] == "pass"

    # Authoring inspection via CLI
    pol = call("npc.policy.inspect", id="guard_policy")
    assert pol["verdict"] == "ok" and pol["policies"][0]["boundAgents"] == ["watcher"]
    spots_query = {
        "type": "spots",
        "actor": "watcher",
        "from": {"kind": "spots", "tags": ["cover"], "unclaimed": True, "includeOwned": False},
        "criteria": [
            {"kind": "reachable", "filter": True},
            {"kind": "coverFrom", "from": "enemy", "filter": True, "weight": 2.0},
            {"kind": "exposure", "max": 4.0, "weight": 1.5},
        ],
    }
    offline = call("npc.spots", query=spots_query)
    assert offline["source"] == "authored"
    assert offline["candidates"][0]["id"] == "cover_dark"

    # Run 5 ticks with snapshot + restore + recording replay verification!
    run = call("run.start", revision=revision, seat=0, requestKey="start")["run"]
    call("run.step", run=run, expectedTick=0, ticks=2, requestKey="step1")
    snap = call("run.snapshot", run=run, expectedTick=2, requestKey="snap")["snapshot"]
    res_end = call("run.step", run=run, expectedTick=2, ticks=3, requestKey="step2")

    final_state = call("play.inspect", run=run)["state"]
    assert final_state["coverPick"] == "cover_dark"
    assert final_state["claimed"] == ["cover_dark"]
    assert final_state["mode"] == "patrol"  # chase -> search (tick 3) -> patrol on timeout (tick 5)
    # Child formation slot followed live moving leader ([2, 0.9, 1] + [-1.5, -0.9, 1.0] -> [0.5, 0, 2]).
    slot_pos = final_state["slotPos"]
    assert abs(slot_pos[0] - 0.5) < 0.35 and abs(slot_pos[2] - 2.0) < 0.35, slot_pos

    # Live npc.spots excludes claimed cover_dark when includeOwned=false
    live = call("npc.spots", run=run, query=spots_query)
    assert live["source"] == "live" and live["tick"] == 5
    assert live["candidates"][0]["id"] == "cover_lit"

    # Auto-generated traces in play.actors
    actor_npc = call("play.actors", run=run, id="watcher", fields=["npc"])["rows"][0]["npc"]
    selected = [t["selected"] for t in actor_npc["traces"]]
    assert selected == ["chase", "chase", "search", "search", "patrol"], selected

    # Snapshot restore and recording replay match bit-for-bit
    call("run.restore", run=run, expectedTick=5, snapshot=snap, requestKey="restore")
    assert (
        call("run.step", run=run, expectedTick=2, ticks=3, requestKey="repeat")["digest"]
        == res_end["digest"]
    )
    ledger = call("run.recording", run=run)["recording"]
    replay = call("run.start", recording=ledger, revision=revision, requestKey="replay")["run"]
    assert (
        call("play.actors", run=replay, id="watcher", fields=["npc"])["rows"][0]["npc"]
        == actor_npc
    )

    # MCP verification for the `npc` toolset domain
    with subprocess.Popen(
        [binary, "mcp", "--tools", "npc"],
        env=env,
        text=True,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as proc:
        def rpc(method, params, idx=None):
            msg = dict(jsonrpc="2.0", method=method, params=params)
            if idx is not None:
                msg["id"] = idx
            print(json.dumps(msg), file=proc.stdin, flush=True)
            if idx is not None:
                return json.loads(proc.stdout.readline())["result"]

        rpc(
            "initialize",
            {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "npc-ai", "version": "1"},
            },
            1,
        )
        rpc("notifications/initialized", {})
        mcp_pol = rpc(
            "tools/call",
            {"name": "npc_policy_inspect", "arguments": {"session": session, "id": "guard_policy"}},
            2,
        )
        assert mcp_pol["structuredContent"]["verdict"] == "ok"
        mcp_spots = rpc(
            "tools/call",
            {"name": "npc_spots", "arguments": {"session": session, "run": run, "query": spots_query}},
            3,
        )
        assert mcp_spots["structuredContent"]["candidates"][0]["id"] == "cover_lit"
        proc.stdin.close()
        assert proc.wait(15) == 0

    return {
        "selected": selected,
        "coverPick": final_state["coverPick"],
        "liveTop": live["candidates"][0]["id"],
        "snapshot": True,
        "replay": True,
        "mcp": True,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release/engine")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(dir=ROOT / "target", prefix="npc-ai-") as folder:
        print(json.dumps(exercise(args.engine.resolve(), Path(folder)), indent=2))
