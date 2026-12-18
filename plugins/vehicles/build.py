"""Build Vehicles against the simulation-v2 header of a reviewed SDK."""
from pathlib import Path
import json
import sys

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parents[1]/"tools"))
import guestbuild
import parts
import drivetrain

GRANTS = {"time.tick", "body.mass", "body.read", "body.actuate", "components.read", "components.write",
          "scene.query", "weather.sample", "method.read", "method.write"}
LIMITS = dict(fuel=2_500_000, memoryPages=5, hostCalls=4096, outputs=3000)
N = 12


def field(t="f32", lo=None, hi=None, default=None, count=None):
    f = {"type": t}
    if lo is not None:
        f.update(min=lo, max=hi)
    if default is not None:
        f.update(default=default)
    if count is not None:
        f["count"] = count
    return f


def scalar(lo, hi, default):
    return field("f32", lo, hi, default)


def fields(**args):
    return {k: (field(v) if isinstance(v, str) else v) for k, v in args.items()}


def schema():
    mounts = [[x, 0.12, z, 0.365] for z in (-1.29, 1.29, -.43, .43, -2.15, 2.15) for x in (-0.865, 0.865)]
    roles = [[1, 1, 1, 0]]*2 + [[0, 1, 0.68, 1]]*(N-2)
    vehicle = fields(
        count=field("u32", 0, N, 4), sweep=field("bool", default=True),
        mask=field("u32", 1, 4294967295, 4294967295),
        mounts=field("vec4", -40, 40, mounts, N),
        struts=field("vec4", 0, 500000, [[0.48, 0.27, 36500, 3200]]*N, N),
        rubber=field("vec4", 0, 300, [[1.45, 1.13, 14, 17]]*N, N),
        roles=field("vec4", -4, 4, roles, N),
        antiRoll=field("f32", 0, 100000, [8500, 6500]+[4500]*(N//2-2), N//2),
        rebound=scalar(0, 5, 1.28), bumpStop=scalar(0, 10, 4),
        steerLimit=scalar(0, 1.25, 0.56), steerRate=scalar(0.01, 40, 2.2),
        speedFade=scalar(0, 300, 12), ackermann=scalar(0, 1, 0.9),
        motorTorque=scalar(0, 50000, 360), powerKW=scalar(0, 5000, 170),
        reduction=scalar(0.1, 100, 9.4), efficiency=scalar(0, 1, 0.93),
        rpmLimit=scalar(100, 50000, 14500), coupling=scalar(0, 500, 18),
        brakeTorque=scalar(0, 500000, 8100), parkTorque=scalar(0, 500000, 4400),
        traction=scalar(0, 1, 0.85), abs=scalar(0, 1, 0.95),
        terrain=field("vec2", 0, 4, [1, 0.015]), wetLoss=scalar(0, 1, 0.24),
        aero=field("vec2", 0, 25, [0.78, 0.24]),
        controls=field("vec4", -1, 1), ready="bool", rack="f32",
        contacts="u32", speed="f32", lateralSpeed="f32", yawRate="f32",
        motorRPM="f32", driveKW="f32", downforce="f32", drag="vec3",
        wheels=field("vec4", count=N), forces=field("vec4", count=N),
        slip=field("vec4", count=N), torques=field("vec4", count=N),
        points=field("vec3", count=N), normals=field("vec3", count=N),
        support=field("u32", count=N), material=field("u32", count=N),
        contactSpeed=field("vec3", count=N))
    road = fields(grip=scalar(0, 4, 1), rolling=scalar(0, 1, 0.015), belt=field("vec3", -150, 150),
                  reaction=field("bool", default=False), material="u32")
    controls = fields(target="entity", throttle=scalar(-1, 1, 0), steer=scalar(-1, 1, 0),
                      brake=scalar(0, 1, 0), park=scalar(0, 1, 0))
    status = {k: vehicle[k] for k in ("speed", "lateralSpeed", "yawRate", "rack", "contacts",
                                      "motorRPM", "driveKW", "downforce", "drag")}
    wheel = fields(state="vec4", force="vec4", slip="vec4", torque="vec4", point="vec3",
                   normal="vec3", support="u32", material="u32", contactSpeed="vec3")
    methods = dict(
        drive=dict(mode="command", params=controls, results=fields(accepted="bool")),
        reset=dict(mode="command", params=fields(target="entity"), results=fields(accepted="bool")),
        telemetry=dict(mode="query", params=fields(target="entity"), results=status),
        wheel=dict(mode="query", params=fields(target="entity", index=field("u32", 0, N-1)),
                   results=wheel))
    ack = fields(accepted="bool",code="u32",tick="u32")
    for method in methods.values():
        if method["mode"]=="command":
            method["results"]=ack
    def command(name,**kw):
        methods[name]=dict(mode="command",params=fields(**kw),results=ack)
    components=dict(Vehicle=dict(fields=vehicle), Road=dict(fields=road),
                    Parts=parts.schema(field,fields,N,methods,command))
    drivetrain.install(vehicle,components,methods,command,field,scalar,fields,N)
    components["Mass"]=dict(fields=fields(
        count=field("u32",0,N,0),base=field("vec4",-1000000,1000000),inertia=field("vec3",0,10**13),
        slots=field("u32",0,2*N-1,count=N),free=field("entity",count=N),
        solids=field("vec4",-1000000,1000000,count=N),moments=field("vec3",0,10**13,count=N),
        fixedProducts=field("vec3",-10**13,10**13),products=field("vec3",-10**13,10**13,count=N),
        current="vec4",currentInertia="vec3",currentPrincipal="vec3",
        currentOrientation="vec4",handoffEnergy="vec4",handoffTick="u32",mask="u32",updated="u32"))
    # A command reserves only its own budget. Mixed games can combine up to
    # 64 calls without reserving the high-water fleet solve for each query.
    bounds={"fleet":120_000,"setMedium":48_000,"budget":64_000,"setChannels":32_000,
            "telemetry":36_000,"part":36_000,"detach":40_000,"activate":40_000,"reset":40_000}
    for name,method in methods.items():
        method["fuel"]=bounds.get(name,24_000)
    return dict(systems=["prePhysics","postPhysics"], methods=methods, components=components,
                systemFuel=dict(prePhysics=LIMITS["fuel"],postPhysics=100_000))


def package_files():
    # No installer hooks. Only these text sources and the compiled guest ship.
    allowed={".json",".psy",".jsx",".css",".md",".mjs",".py"}
    result={"build.py","drivetrain.py","parts.py","vehicles.d.ts"}
    for directory in ("examples","tests","recipes","marine","flight"):
        for file in (ROOT/directory).rglob("*"):
            if file.is_file() and file.suffix in allowed and not file.name.startswith("."):
                result.add(file.relative_to(ROOT).as_posix())
    return sorted(result-{"tests/cases.json","examples/use.psy"})


def generate_types():
    with guestbuild.sandbox() as isolated:
        install(isolated)
        host=isolated.call("plugin.inspect",id="vehicles",sdk="typescript")["host"]
        return host["simulation"]["files"]["extensions.d.ts"]


def build(p):
    declarations=ROOT/"vehicles.d.ts"
    declarations.touch(exist_ok=True)
    guestbuild.package(
        p, ROOT, license_id="MIT",  name="vehicles", version="0.5.2", title="Vehicles",
        description="Compose wheeled, airborne, amphibious, hover and vacuum rigs with modular force, control and telemetry components.",
        features=["vehicle.suspension","vehicle.tires","vehicle.powertrain","vehicle.brakes",
                  "vehicle.assembly","vehicle.separation","vehicle.thrusters","vehicle.aerofoils","vehicle.hover",
                  "vehicle.propellers","vehicle.inputs","vehicle.telemetry","vehicle.events","vehicle.presentation"],
        simulation=schema(), grants=GRANTS, limits=LIMITS,files=package_files())
    types=generate_types()
    if declarations.read_text()!=types:
        declarations.write_text(types)
    return p.call("plugin.package.test",path=str(ROOT),allow={"vehicles":sorted(GRANTS)},examples=True)


def install(p):
    allow = {"vehicles": sorted(GRANTS)}
    params = dict(path=str(ROOT), base=p.base, allow=allow)
    p.call("plugin.package.install", dryRun=True, **params)
    return p.call("plugin.package.install", requestKey="install", **params)["revision"]


if __name__ == "__main__":
    with guestbuild.sandbox() as p:
        package=build(p)
        p.revision = install(p)
        print("Installed", p.revision)
        result=p.call("plugin.package.test", id="vehicles", examples=True)
        assert result["tests"]==package["tests"]
        print("Passed",result["tests"][0]["passed"],"tests and",result["examples"]["passed"],"examples")
        print("Source files",len(package_files()),"executable guest",len((ROOT/"lib/vehicles.wasm").read_bytes()),"bytes")
