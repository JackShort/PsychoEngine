"""ER-161. Add --strict for upstream holdWrecks with shared loose bodies disabled."""

import sys
from engine_fixture import fixture


SCRIPT = r"""@derive(std.Json)
pub struct State {
    pub seen: u32 = 0u32
    pub frame: u32 = 0u32
    pub moving: u32 = 0u32
    pub paused: bool = false
    pub busy: bool = false
}
@derive(std.Json)
struct Target { target: str }
@derive(std.Json)
struct Blow { target: str, point: [f32; 3], radius: f32, damage: f32 }
@derive(std.Json)
struct Inspect { paused: bool }
@derive(std.Json)
struct Clock { paused: bool, tick: u32 }
@derive(std.Json)
struct Condition { moving: u32 }
@derive(std.Json)
struct Page { after: u32 }
@derive(std.Json)
struct Notices { through: u32 }
@derive(std.Json)
struct Answer { accepted: bool, code: u32 }
@derive(std.Json)
struct Lens { eye: [f32; 3], target: [f32; 3], fov: f32 }

pub fn step(mut s: State, mut f: pe.Frame) {
    let stone = f.plugin("destruction")
    let building = Target { target: "office" }
    if f.tick == 1u32 {
        stone.call(mut f, "hit", "strike", Blow {
            target: "office", point: [0.0f32, 17.0f32, 7.0f32], radius: 7.0f32, damage: 275.0f32
        })
    }
    if f.tick == 9u32 { stone.call(mut f, "fall", "collapse", building) }
    if f.input("moveX") == 0.0f32 {
        if f.tick == 23u32 { stone.call(mut f, "inspect", "pauseWrecks", Inspect { paused: true }) }
        if f.tick == 91u32 { stone.call(mut f, "rejected", "repair", building) }
        if f.tick == 92u32 {
            if f.result<Answer>("rejected") is .Some(reply) { s.busy = !reply.accepted && reply.code == 10u32 }
        }
        if f.tick == 264u32 { stone.call(mut f, "resume", "pauseWrecks", Inspect { paused: false }) }
    }
    if stone.query<Page, Notices>(mut f, "breaks", Page { after: s.seen }) is .Some(news) {
        s.seen = news.through
    }
    if stone.query<Target, Condition>(mut f, "condition", building) is .Some(status) {
        s.moving = status.moving
    }
    if stone.query<Page, Clock>(mut f, "wreckClock", Page { after: 0u32 }) is .Some(now) {
        s.frame = now.tick
        s.paused = now.paused
    }
    f.ui(s)
    let camera_x = (f.tick.to_f32() - 143.0f32) * 0.125f32
    f.camera(Lens { eye: [camera_x, 15.0f32, 36.0f32], target: [0.0f32, 10.0f32, 0.0f32], fov: 52.0f32 })
}
"""


def prepare(p, source=SCRIPT, *, strict=False):
    """Build the original solid and its fracture table through public authoring operations."""
    initial = p.call("session.attach")["revision"]
    mesh = [f"v {16*(i&1)-8} {24*((i>>1)&1)} {16*(i>>2)-8}\n" for i in range(8)]
    for a, b, c, d in [(0, 4, 6, 2), (1, 3, 7, 5), (0, 1, 5, 4), (2, 6, 7, 3), (0, 2, 3, 1), (4, 5, 7, 6)]:
        mesh.extend((f"f {a+1} {b+1} {c+1}\n", f"f {a+1} {c+1} {d+1}\n"))
    solid = p.root / "assets/in/office.obj"
    solid.parent.mkdir(exist_ok=True, parents=True)
    solid.write_text("".join(mesh))
    imported = p.call("asset.import", base=initial, id="office", path="assets/in/office.obj",
                      license="CC0-1.0", author="PsychoEngine test", distribute=True, requestKey="import")
    scene = p.call("scene.patch", base=imported["revision"], requestKey="display", ops=[
        dict(op="create", id="office", at=[0, 0, 0], components={
            "Visual": dict(kind="model", asset="office", size=[1, 1, 1]),
            "Body": dict(kind="static", shape=dict(type="box", halfExtents=[8, 12, 8])),
        }),
        dict(op="terrain.configure", value=dict(form="flat", elevation=0, water="dry")),
        dict(op="game.set", field="rules", value="game"),
        dict(op="game.set", field="play", value=dict(controls=dict(move=True))),
    ])
    cut = p.call("destruction.breakable", base=scene["revision"], requestKey="cut", asset="office", into="office.broken",
                 recipe=dict(size=[4, 4, 4], rubble=0.5, pattern=dict(type="masonry")), health=1000)
    assert cut["details"]["entities"] == ["office"], cut
    assert cut["details"]["report"]["pieces"] > 8, cut
    if strict:
        source = (source.replace("Inspect { paused:", "Inspect { on:")
                  .replace('"pauseWrecks"', '"holdWrecks"'))
    revision = p.call("scene.patch", base=cut["revision"], requestKey="program",
                      ops=[dict(op="script.set", id="game", source=source)])["revision"]
    if strict:
        revision = p.call("destruction.configure", base=revision, value={"looseBodies": 0},
                          requestKey="shared-world")["revision"]
    return revision


def verify(p, revision, browser=False):
    def start(name):
        return p.call("run.start", revision=revision, seed=7, seat=0, requestKey=name)["run"]

    def step(who, before, after):
        result = p.call("run.step", run=who, expectedTick=before, ticks=after-before,
                        requestKey=f"{who}-{after}")
        assert result["tick"] == after and not result.get("error"), result
        return p.call("play.inspect", run=who)

    held, direct = start("held"), start("direct")
    p.call("run.input", run=direct, expectedTick=0, command=dict(id="continuous", tick=1, input=dict(moveX=1)),
           requestKey="continuous")
    first = step(held, 0, 30)
    middle = step(held, 30, 143)
    last = step(held, 143, 263)
    for view in first, middle, last:
        state = view["state"]
        assert state["paused"] and state["moving"] > 0 and state["frame"] == 22, state
        assert state["seen"] == first["state"]["seen"] > 0, state
    assert last["state"]["busy"], last["state"]
    assert first["camera"]["eye"][0] < middle["camera"]["eye"][0] < last["camera"]["eye"][0]
    resumed = step(held, 263, 341)["state"]
    uninterrupted = step(direct, 0, 100)["state"]
    for key in ["seen", "moving", "frame", "paused"]:
        assert resumed[key] == uninterrupted[key], (resumed, uninterrupted)
    assert not resumed["paused"] and resumed["seen"] > first["state"]["seen"], resumed
    print("Held the live collapse for 241 ticks while the camera crossed the building", last["state"])
    print("Resumed at the uninterrupted battle clock", resumed)
    if browser:
        p.export(revision)
        print(p.compare(held))
        print(p.node("destruction_pause.mjs", p.base, p.temp / "recording.json"))


if __name__ == "__main__":
    strict = "--strict" in sys.argv
    if strict:
        sys.argv.remove("--strict")
    with fixture("destruction-pause") as (project, browser):
        verify(project, prepare(project, strict=strict), browser)
