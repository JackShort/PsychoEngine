"""Build the simulation-v2 Vegetation package using the public SDK."""
from pathlib import Path
import sys
ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1] / "tools"))
import guestbuild

PERMISSIONS = {
    "time.tick", "transform.read", "world.seed", "components.read", "components.write",
    "method.read", "method.write", "terrain.sample", "weather.sample"
}


def number(lo=0, hi=1, default=None, kind="f32"):
    item = dict(type=kind, min=lo, max=hi)
    if default is not None:
        item["default"] = default
    return item


def uint(hi, lo=0):
    return number(lo, hi, kind="u32")


def fields(**kw):
    return {name: ({"type": value} if isinstance(value, str) else value)
            for name, value in kw.items()}


def query(params, **results):
    return dict(mode="query", params=params, results=fields(**results))


def command(params, **results):
    return dict(mode="command", params=params, results=fields(**results))


def simulation():
    plots = fields(guild=uint(4), initial=number(default=.55), exposure=number(default=1),
                   fertility=number(default=.82), irrigation=number(0, 40),
                   species="u32", stable="u32", profile=uint(16), patch="bool",
                   ageDays="u32", flowering=number(), removed="bool", biome=uint(4), size=number(), leaves=number(),
                   tint="vec3", water=number(), light=number(), health=number())
    area = fields(center=number(-10000, 10000, kind="vec2"), radius=number(.01, 10000),
                  amount=number())
    vector = number(-256, 256, kind="vec3")
    days = number(0,364,kind="vec2")
    color = number(0,4,kind="vec3")
    edit = dict(affected="u32",effectiveTick="u32",ids=dict(type="u32",count=16),truncated="bool")
    methods = {
        "species": command(fields(slot=uint(16,1),species=uint(4294967295,5),guild=uint(4,1),
                       matureDays=uint(365000,1),heightM=number(.02,120),radiusM=number(.01,30),
                       winterCover=number(),leafOn=days,leafOff=days,flower=days,
                       sizeAtQuarters=number(.05,1,kind="vec4"),summerColor=color,fallColor=color),
                       accepted="bool",effectiveTick="u32"),
        "page": query(fields(offset=uint(128)),tick="u32",total="u32",count="u32",next="u32",
              **{k:dict(type=v,count=32) for k,v in dict(plots="entity",stable="u32",species="u32",
               removed="bool",ageDays="u32",size="f32",leaves="f32",flowering="f32",health="f32",tint="vec3").items()}),
        "progress": query({},tick="u32",seed="u32",elapsedDays="u32",interval="u32",days="u32",paused="bool",
                      nextUpdate="u32",visits="u32",deferred="u32",visitLimit="u32",plotLimit="u32",
                      speciesLimit="u32",profiles="u32",removed="u32",dormant="u32",dormantLimit="u32"),
        "phenotype": query(fields(plot="entity"),found="bool",tick="u32",stable="u32",patch="bool",
                       profile="u32",guild="u32",species="u32",ageDays="u32",normalizedAge="f32",
                       flowering="f32",nextDay="u32",seedBank="vec4",removed="bool",event="u32"),
        "remove": command(fields(plot="entity",event=uint(4294967295,1)),accepted="bool",
                      stable="u32",effectiveTick="u32",event="u32"),
        "airflow": command(fields(enabled="bool", mean=vector, gust=vector,
                            sourceTick="u32", responseTicks=uint(3600)), accepted="bool"),
        "flow": query({}, ready="bool", active="bool", tick="u32", sourceTick="u32",
                      receivedTick="u32", responseTicks="u32", mean="vec3", gust="vec3",
                      requested="vec3", wind="vec3", clipped="bool"),
        "climate": command(fields(mean=number(-60, 60), amplitude=number(0, 50),
                           rain=number(0, 100), waterTable=number(-10000, 10000),
                           solar=number(0, 2), weather=number()), accepted="bool"),
        "calendar": command(fields(day=uint(364), interval=uint(3600, 1), days=uint(7)),
                            accepted="bool",effectiveTick="u32"),
        "disturb": command(area, **edit),
        "sow": command(dict(area, guild=uint(4, 1)), **edit),
        "status": query({}, tick="u32", day="u32", year="u32", season="u32", steps="u32",
                        plots="u32", living="u32", losses="u32", recruits="u32", edits="u32",
                        meanWater="f32", meanCover="f32"),
        "plant": query(fields(plot="entity"), found="bool", age="u32", height="f32",
                       radius="f32", competition="f32", snow="f32", humus="f32",
                       seedBank="vec4", recoveryDays="f32", species="u32", biome="u32",
                       water="f32", health="f32", light="f32", size="f32", leaves="f32"),
        "site": query(fields(point=number(-10000, 10000, kind="vec2")),
                      ground="bool", biome="u32", height="f32", slope="f32",
                      temperature="f32", rain="f32", sun="f32", soil="f32", flood="f32",
                      scores="vec4"),
        "survey": query(fields(points=dict(number(-10000, 10000, kind="vec2"), count=16)),
                        biomes=dict(type="u32", count=16), scores=dict(type="vec4", count=16))
    }
    for name, row in methods.items():
        row["fuel"] = {"flow":3000,"airflow":3000,"climate":3000,"calendar":3000,"species":4500,
            "page":38000,"status":9500,"progress":4100,"plant":11500,"phenotype":11500,"site":6500,
            "survey":33000,"sow":31000,"disturb":55000,"remove":20000}[name]
    return dict(systems=["postPhysics"],systemFuel={"postPhysics":1500000},stateBytes=28696, components={"Plot": {"fields": plots}},
                methods=methods)


def build(p, *, write_files=True):
    data = ["build.py"] + sorted(
        path.relative_to(ROOT).as_posix()
        for part in ("api", "authoring", "runtime", "presets", "examples", "tests")
        for path in (ROOT / part).glob("*")
        if path.suffix in {".json", ".psy", ".py", ".ts", ".mjs", ".md"}
    )
    return guestbuild.package(
        p, ROOT, license_id="MIT",  name="vegetation", title="Vegetation", version="0.6.3",
        description="Grow and prepare layered plants, place communities by habitat and "
                    "optionally simulate canopy competition, seasonal change and regrowth.",
        files=data,
        features=["vegetation.species", "vegetation.population", "vegetation.biomes", "vegetation.ecology", "vegetation.seasons",
                  "vegetation.regeneration"],
        simulation=simulation(), grants=PERMISSIONS,
        limits=dict(fuel=1500000, memoryPages=2, hostCalls=3456, outputs=1536),
        write_files=write_files)


if __name__ == "__main__":
    with guestbuild.sandbox() as project:
        build(project)
