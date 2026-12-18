"""Compile Ocean against the pinned public SDK, link WGSL and test its package."""
import argparse
from pathlib import Path
import sys
ROOT = Path(__file__).resolve().parent
sys.path.insert(0,str(ROOT.parents[1]/"tools"))
import guestbuild
from hydro import components

PERMISSIONS = {
    "body.actuate","body.read","body.mesh","channel.write","components.read","components.write",
    "method.read","method.write","terrain.sample","time.tick","transform.read",
    "weather.sample","world.seed",
    "gpu.frame","gpu.storage","gpu.compute","gpu.render","gpu.channels","gpu.terrain",
    "gpu.particles","gpu.scene","water.surface","water.render"
}


def field(t, lo=None, hi=None, default=None):
    value = {"type": t}
    if lo is not None:
        value.update(min=lo,max=hi)
    if default is not None:
        value["default"] = default
    return value


def fields(**d):
    return {key:field(value) if isinstance(value,str) else value for key,value in d.items()}


def command(**params):
    return dict(mode="command", params=fields(**params), results=fields(accepted="bool"))


def simulation():
    from spectrum import MODE_BYTES
    sources = field("u32",0,511)
    setup = dict(level=field("f32",-9000,9000),wind=field("vec2",-50,50),
                 fetch=field("f32",1,10_000_000), current=field("vec2",-80,80),
                 swellA=field("vec4",-192,192),swellB=field("vec4",-192,192),
                 seed=field("u32",0,16_777_215),sources=sources,
                 weather=field("f32",0,1),foamLife=field("f32",0.05,10))
    sample = fields(height="f32",normal="vec3",velocity="vec3",foam="f32",wet="bool")
    point = fields(point=field("vec3",-10000,10000))
    methods = dict(
        configure=command(**setup),
        sources=command(enabled=sources),
        airflow=command(enabled="bool",mean=field("vec3",-256,256),gust=field("vec3",-256,256),
                        rain=field("f32",-1,1,-1),sourceTick="u32",responseTicks=field("u32",0,3600)),
        flow=dict(mode="query",results=fields(active="bool",tick="u32",receivedTick="u32",
                  sourceTick="u32",mean="vec3",gust="vec3",requested="vec3",wind="vec3",
                  clipped="bool",responseTicks="u32",rain="f32",rainApplied="bool",verticalApplied="bool",gustApplied="bool")),
        ripple=command(point=field("vec2",-10000,10000),amplitude=field("f32",-3,3),
                       radius=field("f32",0.1,16)),
        surface=dict(mode="query",params=point,results=sample),
        sample=dict(mode="query",params=point,results=dict(sample,
                    **fields(depth="f32",waterDepth="f32",seconds="f32"))),
        status=dict(mode="query",results=fields(tick="u32",wind="vec2",level="f32",fetch="f32",
                    current="vec2",swellA="vec4",swellB="vec4",seed="u32",sources="u32",
                    hulls="u32",rocks="u32",impulses="u32",rain="f32")))
    # The upper shoaling band can evaluate the spectral sum twice per
    # column. Keep the full hook allowance separate from gameplay requests.
    for name, method in methods.items():
        method["fuel"] = dict(configure=140_000,surface=80_000,sample=80_000).get(name,12_000)
    rock = dict(fields=fields(radius=field("f32",0.05,32,1),
                              top=field("f32",-100,100,1)))
    return dict(systems=["prePhysics","postPhysics"],
                systemFuel=dict(prePhysics=2_900_000,postPhysics=20_000),stateBytes=4096,methods=methods,
                components=dict(components,Rock=rock),channels=dict(
                    sea=dict(maxBytes=46*16),modes=dict(maxBytes=MODE_BYTES)))


def payload():
    return guestbuild.guest_payload(ROOT)


def install(p, base):
    return p.call("plugin.install",base=base,requestKey="ocean-load",**payload())["revision"]



def build(p, *, write_files=True):
    import spectrum, coast, spray, optics
    packets = dict(resources={"sea":dict(kind="buffer",format="vec4f",bytes=46*16,channel="sea")})
    gpu = guestbuild.graph(packets, spectrum.graph(), coast.graph(), optics.graph(), spray.graph())
    sim = simulation()
    sim["providers"] = {
        "water.surface":dict(version=1,method="surface",outside="builtin"),
        "water.render":{"version":1,"pass":"surfaceDraw"}}
    # Include editable shader sources in addition to the linked runtime WGSL.
    # Keep source and regression fixtures together in each pinned archive.
    files = {src.name for src in ROOT.glob("*.py")}
    if (ROOT / "ocean.d.ts").is_file():
        files.add("ocean.d.ts")
    for directory in ("examples", "shaders", "tests"):
        for src in (ROOT / directory).rglob("*"):
            if src.is_file() and src.suffix in {
                    ".py", ".md", ".rs", ".psy", ".mjs", ".json", ".wgsl"}:
                files.add(src.relative_to(ROOT).as_posix())
    return guestbuild.package(p,ROOT, license_id="MIT", name="ocean",title="Ocean",version="0.5.3",
        description="Directional wind seas and independent swells with distributed flotation, "
                    "shallow-water interaction, persistent foam, spray and WebGPU rendering.",
        features=["water.spectral","water.hydrodynamics","water.shore","water.spray"],
        simulation=sim, grants=PERMISSIONS, providers=sim["providers"], files=sorted(files),
        limits=dict(fuel=2_900_000,memoryPages=2,hostCalls=1280,outputs=512),
        gpu=gpu,write_files=write_files)


def declarations(p):
    """Inspect an installed package in a fresh public SDK project."""
    release = p.call("plugin.package.inspect", path=str(ROOT))["release"]
    assert sorted(release["permissions"]) == sorted(PERMISSIONS)
    p.call("plugin.package.install", base=p.base, id="ocean", path=str(ROOT),
           version=release["version"], sha256=release["sha256"],
           allow={"ocean": sorted(PERMISSIONS)}, requestKey="check-types")
    sdk = p.call("plugin.inspect", id="ocean", sdk="typescript")["host"]["simulation"]
    return sdk["files"]["extensions.d.ts"].encode()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    flags = parser.add_mutually_exclusive_group()
    flags.add_argument("--types", action="store_true", help="Regenerate TypeScript from the installed schema")
    flags.add_argument("--check-types", action="store_true", help="Inspect the installed package without rebuilding")
    options = parser.parse_args()
    declarations_path = ROOT / "ocean.d.ts"
    if options.types:
        with guestbuild.sandbox() as p:
            build(p)
            declarations_path.write_bytes(declarations(p))
    with guestbuild.sandbox() as p:
        if not options.check_types:
            build(p)
        expected = declarations(p)
        if not declarations_path.is_file() or declarations_path.read_bytes() != expected:
            raise RuntimeError("Stale declarations. Regenerate with python3 -B build.py --types")
        print("Verified installed ocean.d.ts", guestbuild.sha(expected))
