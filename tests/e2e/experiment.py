"""Exercise compiled game experiments across process, journal and worker boundaries."""

import argparse
import json
from pathlib import Path
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, workplace


# A checked guest fault is deliberate. Every other variant runs this same module.
PROGRAM = """@derive(std.Json)
pub struct State { pub score: i64 = 3i64, pub steps: u32 = 0u32 }
@derive(std.Json)
pub struct Memory { pub points: i64 = 0i64 }
pub fn step(mut s: State, mut f: pe.Frame) {
    let mem = f.read<str, Memory>("hero", "Memory") ?? Memory {}
    s.steps += 1u32
    s.score += mem.points
    if f.input("boost") > 0.0f32 { s.score += 10i64 }
    if f.input("mistake") > 0.0f32 {
        let array = [1i64]
        s.score += array[f.tick.to_u64()]
    }
    f.set_translation("hero", [s.steps.to_f32(), 0.5f32, 0.0f32])
}
"""


# A timer and the step mutate the same typed value. Whole-value replacement
# must preserve the timer's writes on the next tick and through a replay.
CALLBACK = """@derive(std.Json)
pub struct State { pub writes: u32 = 0u32, pub n: u32 = 0u32 }
pub fn on_timer(mut s: State, mut f: pe.Frame, t: pe.Timer) {
    if f.data<u32>(t.data) == .Some(1u32) { s.writes += 1u32 }
}
pub fn step(mut s: State, mut f: pe.Frame) {
    if f.tick == 1u32 {
        f.schedule("remember", 1u32, 1u32)
        s = State { writes: 0u32, n: 1u32 }
        return
    }
    if f.tick == 2u32 && s.writes != 1u32 { s.n = 200u32; return }
    if f.tick == 3u32 { s = State { writes: s.writes, n: 103u32 }; return }
    s.n += 1u32
}
"""

OPTICS = """@derive(std.Json)
pub struct State { pub light: f32 = 0.0f32, pub height: f32 = 0.0f32 }
@derive(std.Json)
pub struct Air { pub type: str, pub point: [f32; 3], pub to: [f32; 3] }
@derive(std.Json)
pub struct Line { pub transmittance: f32 }
@derive(std.Json)
pub struct Terrain { pub type: str, pub point: [f32; 2] }
@derive(std.Json)
pub struct Ground { pub height: f32 }
pub fn step(mut s: State, mut f: pe.Frame) {
    let line = Air { type: "atmosphere", point: [-10.0f32, 1.0f32, 0.0f32], to: [10.0f32, 1.0f32, 0.0f32] }
    if f.scene<Air, Line>(line) is .Some(hit) { s.light = hit.transmittance }
    if f.scene<Terrain, Ground>(Terrain { type: "terrain", point: [2.0f32, -5.0f32] }) is .Some(hit) {
        s.height = hit.height
    }
}
"""


SCENE = """@derive(std.Json)
pub struct State {
    pub rays: u32 = 0u32
    pub hidden: u32 = 0u32
    pub distance: f32 = 0.0f32
    pub preview: f32 = 0.0f32
    pub sample: str = ""
    pub height: f32 = 0.0f32
    pub clock: f32 = 0.0f32
    pub dry: bool = false
    pub route: str = ""
    pub crossing: str = ""
    pub center: str = ""
    pub checked: bool = false
    pub spots: u32 = 0u32
}
@derive(std.Json)
pub struct Track { pub type: str, pub from: [f32; 3], pub to: [f32; 3] }
@derive(std.Json)
pub struct Route { pub status: str, pub ticket: Option<std.json.Value> }
@derive(std.Json)
pub struct Check { pub type: str, pub ticket: std.json.Value }
@derive(std.Json)
pub struct Checked { pub valid: bool }
@derive(std.Json)
pub struct Pond { pub type: str, pub point: [f32; 3] }
@derive(std.Json)
pub struct Surface { pub kind: str, pub height: f32, pub seconds: f32 }
@derive(std.Json)
pub struct Move { pub displacement: [f32; 3] }
@derive(std.Json)
pub struct Predict { pub type: str, pub actor: str, pub value: Move }
@derive(std.Json)
pub struct Moved { pub translation: [f32; 3] }
@derive(std.Json)
pub struct Sphere { pub type: str, pub radius: f32 }
@derive(std.Json)
pub struct Cast { pub type: str, pub shape: Sphere, pub translation: [f32; 3], pub displacement: [f32; 3] }
@derive(std.Json)
pub struct Impact { pub id: str, pub distance: f32 }
@derive(std.Json)
pub struct Ring { pub kind: str, pub minRadius: f32, pub maxRadius: f32, pub rings: u32, pub spokes: u32, pub snapToNav: bool }
@derive(std.Json)
pub struct Candidates { pub type: str, pub origin: [f32; 3], pub from: Ring }
@derive(std.Json)
pub struct Ranked { pub returned: u32 }
pub fn step(mut s: State, mut f: pe.Frame) {
    let ray = pe.Ray { origin: [-2.0f32, -1.5f32, 0.0f32], direction: [1.0f32, 0.0f32, 0.0f32], distance: 4.0f32, terrain: false }
    s.rays = f.ray(ray).len().to_u32()
    ray.mask = 0u32
    s.hidden = f.ray(ray).len().to_u32()
    let cast = Cast { type: "sweep", shape: Sphere { type: "sphere", radius: 0.1f32 },
        translation: ray.origin, displacement: [4.0f32, 0.0f32, 0.0f32] }
    if f.scene<Cast, Vec<Impact>>(cast) is .Some(hits) && !hits.is_empty() && hits[0u64].id == "hero" {
        s.distance = hits[0u64].distance
    }
    let movement = Predict { type: "previewMove", actor: "hero", value: Move { displacement: [1.0f32, 0.0f32, 0.0f32] } }
    if f.scene<Predict, Moved>(movement) is .Some(m) { s.preview = m.translation[0u64] }
    let wet = Pond { type: "water", point: [0.0f32, 0.0f32, 0.0f32] }
    if f.scene<Pond, Surface>(wet) is .Some(w) {
        s.sample = w.kind.clone()
        s.height = w.height
        s.clock = w.seconds
    }
    let dry = Pond { type: "water", point: [0.0f32, 0.0f32, 12.0f32] }
    s.dry = f.scene<Pond, Option<Surface>>(dry) is .Some(.None)
    let submerged = Track { type: "route", from: [-4.25f32, -2.0f32, 0.25f32], to: [4.25f32, -2.0f32, 0.25f32] }
    if f.scene<Track, Route>(submerged) is .Some(r) { s.center = r.status.clone() }
    let crossing = Track { type: "route", from: [-4.25f32, -2.0f32, -8.25f32], to: [4.25f32, -2.0f32, 8.25f32] }
    if f.scene<Track, Route>(crossing) is .Some(r) { s.crossing = r.status.clone() }
    let track = Track { type: "route", from: [-4.25f32, -2.0f32, 8.25f32], to: [4.25f32, -2.0f32, 8.25f32] }
    if f.scene<Track, Route>(track) is .Some(r) {
        s.route = r.status.clone()
        if r.ticket is .Some(ticket) {
            let check = Check { type: "routeCheck", ticket: ticket.clone() }
            if f.scene<Check, Checked>(check) is .Some(c) { s.checked = c.valid }
        }
    }
    let ring = Ring { kind: "navRing", minRadius: 2.0f32, maxRadius: 4.0f32, rings: 1u32, spokes: 4u32, snapToNav: false }
    let points = Candidates { type: "spots", origin: [0.0f32, 0.0f32, 0.0f32], from: ring }
    if f.scene<Candidates, Ranked>(points) is .Some(answer) { s.spots = answer.returned }
}
"""


def open_game(engine, folder, resident):
    project = folder / "project"
    client = Client(engine, folder / "state")
    client.env["ENGINE_RESIDENT"] = "1" if resident else "0"
    client("project.create", template="blank", id="experiments", path=str(project), requestKey="create")
    memory = dict(type="object", properties={"points": dict(type="integer", default=0)})
    game = dict(
        schema=1, id="experiments", name="Experiments", scene="main", seed=11,
        tickLimit=36000, rules="game", environment={}, terrain=dict(form="flat"),
        play=dict(physics=dict(gravity=[0, 0, 0]), sdk=dict(version=1, components={"Memory": memory})),
    )
    camera = dict(Transform=dict(translation=[0, 3, 8]), Camera=dict(target=[0, 0, 0], fov=50))
    hero = dict(
        Transform=dict(translation=[0, 0.5, 0]), Visual=dict(kind="sphere"),
        Driver=dict(components={"Memory": dict(points=5)}, data=dict(label="Héro")),
        Body=dict(kind="kinematic", shape=dict(type="sphere", radius=0.4), layer=2, mask=4, terrain=False),
    )
    scene = dict(schema=1, scene="main", entities=[
        dict(id="cam", name="Cam", components=camera),
        dict(id="hero", name="Hero", components=hero),
    ])
    (project / "game.json").write_text(json.dumps(game), encoding="utf-8")
    (project / "scenes/main.scene.json").write_text(json.dumps(scene), encoding="utf-8")
    (project / "scripts/game.venom").write_text(PROGRAM, encoding="utf-8")
    client.session = client("session.open", project=str(project), branch="main", requestKey="open")["session"]
    revision = client("session.attach")["revision"]
    return client, client("run.start", revision=revision, seat=0, requestKey="start")["run"]


def verify(engine, folder, resident=False):
    client, base = open_game(engine, folder, resident)

    def put(op, key, expected, who=base, **args):
        # A sweep starts from a tick that it names itself and leaves the run as it is.
        if op != "sweep":
            args["expectedTick"] = expected
        result = client("run." + op, run=who, requestKey=key, **args)
        assert not result.get("error"), result
        return result

    def advance(key, at, count, who=base):
        result = put("step", key, at, who, ticks=count)
        assert result["tick"] == at + count, result
        return result["digest"]

    def digest(who=base):
        return client("run.inspect", run=who)["digest"]

    def play(who=base):
        return client("play.inspect", run=who)

    def invalid_edit(who, tick, key, changes, message):
        before = digest(who)
        try:
            put("intervene", key, tick, who, changes=changes)
        except RuntimeError as error:
            assert "invalid_request" in str(error) and message in str(error), error
        else:
            raise AssertionError(f"Expected rejection of {key}")
        assert digest(who) == before

    assert play()["state"] == dict(score=3, steps=0)
    zero = put("fork", "fork0", 0, tick=0, experiment=True)["run"]
    invalid_edit(zero, 0, "bad-state", {"state": dict(score="a", steps=40)}, "score")
    put("intervene", "edit0", 0, zero, changes={
        "state": dict(score=30, steps=20),
        "components": {"hero": {"Memory": dict(points=11)}},
    })
    advance("after-initial-edit", 0, 1, zero)
    assert play(zero)["state"] == dict(score=41, steps=21)

    pristine = advance("first-two", 0, 2)
    assert play()["state"] == dict(score=13, steps=2)
    branch = put("fork", "fork2", 2, tick=2, experiment=True)["run"]
    assert digest(branch) == pristine
    invalid_edit(branch, 2, "bad-name", {"actors": {"absent": {"visible": False}}}, "absent")
    edit = put("intervene", "apply", 2, branch, changes={
        "state": dict(score=100, steps=22),
        "components": {"hero": {"Memory": dict(points=9)}},
        "weather": dict(rain=1, durationTicks=4, linear=True),
        "freeze": dict(systems=["weather", "scripts"], actors=["hero"]),
    })
    assert edit["intervention"]["before"] == pristine
    assert edit["intervention"]["after"] == edit["digest"]
    advance("hold", 2, 3, branch)
    held = play(branch)
    assert held["state"] == dict(score=100, steps=22) and held["weather"]["rain"] == 0
    unlock = put("intervene", "thaw", 5, branch, changes={"freeze": {}})
    end = advance("after", 5, 4, branch)
    thawed = play(branch)
    assert thawed["state"] == dict(score=136, steps=26) and thawed["weather"]["rain"] == 1
    assert client("run.interventions", run=branch)["total"] == 2
    put("seek", "rewind", 9, branch, tick=1)
    assert advance("reapply-edit", 1, 1, branch) == edit["digest"]
    assert advance("reapply-thaw", 2, 3, branch) == unlock["digest"]
    assert advance("replay-end", 5, 4, branch) == end
    assert digest() == pristine

    probes = [
        dict(name="score", field="/state/score", test="ge", value=100),
        dict(name="pts", entity="hero", field="/components/Memory/points"),
        dict(name="rain", field="/weather/rain"),
        dict(name="x", entity="hero", field="/translation/0"),
        dict(name="label", entity="hero", field="/data/label", reduce="length"),
        dict(name="missing", field="/state/not_a_field"),
        dict(name="none", entity="gone", field="/translation"),
        dict(name="g", field="/gravity", reduce="magnitude"),
    ]
    results = client("run.measure", run=branch, probes=probes, raw=True, start=2, limit=4)
    summary = results["summary"]
    assert summary["score"]["firstMatchTick"] == 2 and summary["score"]["max"]["value"] == 136
    assert summary["pts"]["last"]["value"] == 9
    assert summary["missing"]["missingField"] == summary["none"]["absentEntity"] == 10
    assert summary["label"]["last"]["value"] == 4
    assert results["next"] == 6 and len(results["rows"]) == 4
    assert digest(branch) == end

    variants = [
        dict(name="one", ticks=4),
        dict(name="fault", ticks=4, inputs=[dict(tick=3, id="bad", input={"mistake": 1})]),
        dict(name="edit", ticks=4, interventions=[dict(changes={"state": dict(score=100, steps=10)})]),
        dict(name="two", ticks=4, seed=47),
        dict(name="bad-input", ticks=2, inputs=[dict(tick=1, id="late", input={"boost": 1})]),
        dict(name="boost", ticks=4, inputs=[
            dict(tick=3, id="bonus", input={"boost": 1}), dict(tick=4, id="release", input={}),
        ]),
        dict(name="held", ticks=4, inputs=[dict(tick=3, id="bonus", input={"boost": 1})]),
    ]

    def sweep(key, workers, persist=False):
        result = put("sweep", key, 2, workers=workers, persist=persist, variants=variants, probes=probes, **{"from": 0})
        assert result["execution"]["workers"] == workers, result["execution"]
        assert [row["name"] for row in result["variants"]] == [row["name"] for row in variants]
        print(key, result["execution"])
        return result

    serial = sweep("serial", 1)
    parallel = sweep("parallel", 4, True)
    assert serial["failed"] == parallel["failed"] == 1
    rows = parallel["variants"]
    assert rows[1]["status"] == "paused" and rows[1]["failure"]["lastValidTick"] == 2
    assert "bounds_check" in rows[1]["failure"]["message"]
    assert rows[4]["status"] == "failed" and "invalid_input_tick" in rows[4]["error"]
    for expected, row in zip(serial["variants"], rows):
        assert expected == {key: value for key, value in row.items() if key != "run"}, row
        if row["status"] == "completed":
            assert digest(row["run"]) == row["digest"]
    assert [rows[i]["summary"]["score"]["last"]["value"] for i in (0, 2, 5, 6)] == [33, 120, 43, 73]
    assert sweep("again", 4)["variants"] == serial["variants"]
    assert digest() == pristine

    job = dict(workers=4, persist=True, variants=variants, probes=probes, background=True, **{"from": 0})
    ticket = put("sweep", "queued", 2, **job)
    assert ticket["mode"] == "job" and ticket["state"] == "queued" and ticket["base"]["digest"] == pristine, ticket
    assert ticket["id"] == put("sweep", "queued", 2, **job)["id"]
    done = client("job.wait", job=ticket["id"], timeoutMs=120000)
    assert done["state"] == "succeeded", done
    dispatched = done["result"]
    assert dispatched["mode"] == "job" and dispatched["execution"]["workers"] == 4, dispatched
    assert len(dispatched["variants"]) == len(variants)
    assert set(dispatched["persisted"]).isdisjoint(parallel["persisted"])
    for expected, row in zip(serial["variants"], dispatched["variants"]):
        assert expected == {key: value for key, value in row.items() if key != "run"}, row
        if row["status"] == "completed":
            assert digest(row["run"]) == row["digest"]
    assert digest() == pristine
    print("queued", dispatched["execution"], "persisted", dispatched["persisted"])

    # Five full-length variants exceed the automatic worker threshold.
    extensive = [dict(name=f"long-{n}", ticks=36000) for n in range(5)]
    slow = put("sweep", "long", 2, workers=4, persist=True, variants=extensive, probes=probes)
    assert slow["mode"] == "job" and slow["work"] == 180000, slow
    deadline = time.monotonic() + 90
    try:
        while True:
            now = client("job.wait", job=slow["id"], timeoutMs=200)
            assert now["state"] in {"queued", "running"}, now
            progress = now.get("progress", {})
            if progress.get("phase") == "sweep":
                assert progress["total"] == 5 and progress["done"] < 5
                break
            assert time.monotonic() < deadline, now
    finally:
        client("job.cancel", job=slow["id"], requestKey="cancel")
    cancelled = client("job.wait", job=slow["id"], timeoutMs=60000)
    assert cancelled["state"] == "cancelled" and not cancelled.get("result"), cancelled
    assert digest() == pristine
    assert sweep("retry-after-cancellation", 4)["variants"] == serial["variants"]


    stop = put("until", "until", 2, maxTicks=7, filter={"condition": dict(field="/state/score", test="ge", value=29)})
    assert stop["status"] == "matched" and stop["advanced"] == 4 and stop["tick"] == 6
    assert stop["digest"] == rows[0]["digest"]

    first_rev = client("session.attach")["revision"]
    replacement = client("scene.patch", base=first_rev, ops=[dict(op="script.set", id="game", source=CALLBACK)],
                         requestKey="callback-code")["revision"]
    callbacks = client("run.start", revision=replacement, seat=0, requestKey="callback-run")["run"]
    advance("callback-timer", 0, 2, callbacks)
    assert play(callbacks)["state"] == dict(writes=1, n=2)
    saved = client("run.recording", run=callbacks)["recording"]
    final = advance("callback-final", 2, 2, callbacks)
    assert play(callbacks)["state"] == dict(writes=1, n=104)
    restored = client("run.start", revision=replacement, seat=0, recording=saved, requestKey="callback-restore")["run"]
    assert advance("callback-replay", 2, 2, restored) == final
    assert play(restored)["state"] == dict(writes=1, n=104)
    print("Verified timer writes, replacement and replay", final)

    # Queue the old script after the branch head has changed. The worker must
    # instantiate the selected run's revision and publish only once.
    old_rev = put("sweep", "historical", 6, background=True, variants=[dict(name="old", ticks=1)],
                  probes=probes, persist=True)
    historical = client("job.wait", job=old_rev["id"], timeoutMs=120000)
    assert historical["state"] == "succeeded", historical
    prior = historical["result"]
    assert prior["base"]["revision"] == first_rev
    assert play(prior["persisted"][0])["state"] == dict(score=38, steps=7)

    # Persist variants on opposite sides of one live migration. A fresh
    # process must recover the correct program and digest for each child.
    changed = CALLBACK.replace("s.n += 1u32", "s.n += 11u32")
    edited = client("scene.patch", base=replacement, ops=[dict(op="script.set", id="game", source=changed)],
                    requestKey="edited-code")["revision"]
    migrated = client("run.start", revision=replacement, seat=0, requestKey="migrated-run")["run"]
    advance("migration-before", 0, 2, migrated)
    put("reload", "migrate", 2, migrated, revision=edited)
    after = advance("migration-after", 2, 2, migrated)
    assert play(migrated)["state"] == dict(writes=1, n=114)
    schedule = put("sweep", "epochs", 4, migrated, background=True, workers=2, persist=True,
                   variants=[dict(name="before", tick=1, ticks=3), dict(name="after", tick=3, ticks=1)],
                   probes=[dict(field="/state/n")])
    done = client("job.wait", job=schedule["id"], timeoutMs=120000)
    assert done["state"] == "succeeded", done
    rows = done["result"]["variants"]
    assert [row["digest"] for row in rows] == [final, after], rows
    for row, n in zip(rows, (104, 114)):
        assert digest(row["run"]) == row["digest"]
        assert play(row["run"])["state"] == dict(writes=1, n=n)
    assert digest(migrated) == after
    print("Verified queued worker hydration across live program changes")

    environment = dict(fog=1.8, wind=-1.25, clouds=0.75, rain=0.25, sun=[-0.4, 0.8, 0.3], sunStrength=4,
                       dayCycle=3, atmosphere=dict(
                           sight=True, snow=0.6, optics=dict(orbitPeriodS=80), volumes=[
                               dict(id="bank", kind="mist", center=[0, 1, 0], radii=[7, 4, 5], density=0.15,
                                    velocity=[0.25, -0.05, 0], seed=203),
                               dict(id="cumulus", kind="cloud", center=[2, 2, 1], radii=[5, 2, 7], density=0.25,
                                    velocity=[0, 0.13, -0.21], seed=910),
                           ]))
    optics_rev = client("scene.patch", base=edited, ops=[
        dict(op="script.set", id="game", source=OPTICS),
        dict(op="game.set", field="environment", value=environment),
        dict(op="game.set", field="terrain", value=dict(form="flat", elevation=2.5)),
    ], requestKey="optics-code")["revision"]
    optics = client("run.start", revision=optics_rev, seat=0, requestKey="optics-run")["run"]
    advance("optics", 0, 85, optics)
    report = client("play.inspect", run=optics, sightLines=[
        {"from": [-10, 1, 0], "to": [10, 1, 0]},
        {"from": [0, 1, 0], "to": [0, 1, 0]},
    ])
    lines = report["air"]["lines"]
    assert [line["index"] for line in lines] == [0, 1] and len(report["air"]["volumes"]) == 2
    assert abs(lines[0]["transmittance"] - 0.0947585254907608) < 1e-8
    assert lines[1]["transmittance"] == 1 and report["air"]["affectsSight"]
    assert lines[0]["transmittance"] == report["state"]["light"] and report["state"]["height"] == 2.5
    print("Verified old-revision sweep, physical atmosphere and SDK terrain queries")

    settings = dict(physics=dict(gravity=[0, 0, 0]), sdk=dict(version=1, components={
        "Memory": dict(type="object", properties={"points": dict(type="integer", default=0)}),
    }), navigation=dict(bounds=[-6, -12, 6, 12], cell=0.5), npc=dict(profiles=dict(observer={})))
    stream = dict(id="river", kind="river", points=[[-20, -0.42, 0], [20, -0.42, 0]], width=12, speed=0.056)
    rev = client("scene.patch", base=optics_rev, ops=[
        dict(op="game.set", field="environment", value={}),
        dict(op="game.set", field="play", value=settings),
        dict(op="script.set", id="game", source=SCENE),
        dict(op="terrain.configure", value=dict(form="flat", elevation=-2, water="dry")),
        dict(op="water.configure", value=dict(bodies=[stream])),
    ], requestKey="scene-asks")["revision"]
    probe = client("run.start", revision=rev, seat=0, requestKey="scene-probe")["run"]
    last = advance("scene-step", 0, 3, probe)
    state = play(probe)["state"]
    print("Queried live scene", state)
    assert state["rays"] == 1 and state["hidden"] == 0
    assert abs(state["distance"] - 1.5) < 1e-5 and state["preview"] == 1
    assert state["dry"] and state["sample"] == "river" and abs(state["height"] + 0.42) < 0.05
    assert abs(state["clock"] - 2 / 60) < 1e-6
    assert state["crossing"] == state["center"] == "blocked"
    assert state["route"] == "ready" and state["checked"] and state["spots"] == 4
    assert digest(probe) == last

    print("Passed guest edits, freeze, journal replay, probes, inline and detached workers, cancellation, persistence and retry")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--folder", type=Path)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--resident", action="store_true")
    options = parser.parse_args()
    with workplace(options.folder, "world-experiments-") as output:
        verify(options.engine.resolve(), output, options.resident)
