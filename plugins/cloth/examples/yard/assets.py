"""Editable port assets. No gameplay or project names are compiled into the solver."""
import math
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'cook'))
from fabric import prepare
from example import curved, sheet, cape, net


def sail(threshold=72, tension=.018, automatic=False, panels=2, rows=8):
    cloth = curved(panels, rows, threshold, duration=3)
    # UVs cross the stitch so the two independently mapped print fragments
    # stitch together exactly when intact.
    for i, (x, y, _) in enumerate(cloth["positions"]):
        cloth["uv"][i] = [x+.5, -y]
        cloth["positions"][i] = [x*3.15, y*2.5, .14*(1.-4*x*x)]
    cloth["groups"]["yard"] = [v for v in cloth["ids"] if v.endswith("_0")]
    anchors = [dict(id="yard", group="yard", transfer="auto" if automatic else "script")]
    for side, v in ((-1, f"p0_{rows}"), (1, f"s{panels}_{rows}")):
        anchors.append(dict(id="clewPort" if side<0 else "clewStarboard",
                            vertices=[v], local=[side*(1.575+tension), -2.5, 0],
                            transfer="auto" if automatic else "script"))
    return prepare(cloth, material=dict(preset="canvas", density=.66, damping=2.4, bend=.22),
                   attachments=anchors, fabric=dict(kind=2, motif=2, width=3.15, height=2.5,
                       tint=[.85, .72, .49],trim=[.032, .12, .16],climate=[0,0,1.5],
                       terrain=False, transfer=1 if automatic else 0))


def mantle(rig=None):
    def fit(u, v):
        z = .32*v*v - .07*(2*u-1)**2 + .047*math.sin(5*math.pi*u)
        return [(u-.5)*(.78+.71*v), -1.82*v+.057*v*v*math.sin(3*math.pi*u), z]
    cloth = sheet(6, 6, warp=fit)
    cloth["uv"] = [[u, 1-v] for u, v in cloth["uv"]]
    pins=[dict(id="collar",vertices=cloth["groups"]["rail"][1:]),
          dict(id="clasp",vertices=["0_0"])]
    if rig:
        # The bind neck is 0.46 m above the root. The clasp socket is
        # authored at the upper-left cloth node in the character asset.
        pins[0].update(bone="neck",target="rider",transform=dict(offset=[0,.138,.38]))
        pins[1].update(socket="clasp",target="rider",local=[0,0,0])
    options=dict(kind=1,motif=1,width=.78,height=1.82,offset=[0,.598,.38],
                 collideOwner=True,supports=["foot",None],terrain=False,
                 tint=[.48,.022,.036],trim=[.94,.58,.16],climate=[0,0,1.5])
    solver=dict(continuous=True)
    if rig:
        # Lay the rest mesh over the full rump envelope before gravity acts.
        # Skeletal anchors still use their exact local joint coordinates.
        options.update(supports=["saddle",None],wind=[-.22,0,-2.4],climate=[0,0,0],
                       orientation=[-math.sin(.20),0,0,math.cos(.20)])
        solver.update(contactBudget=128)
    return prepare(cloth, material=dict(preset="wool", density=.34, thickness=.058, bend=.18),
                   attachments=pins,rig=rig,poses=bool(rig),
                   fabric=options,solver=solver)


def banner(width=1.15, height=1.6, color=(.75,.012,.037), motif=1):
    cloth = sheet(3, 4, width, height)
    return prepare(cloth, material=dict(preset="linen"), attachments=[dict(id="head",group="rail")],
                   fabric=dict(width=width,height=height,motif=motif,tint=list(color),
                               trim=[.96,.62,.18],climate=[0,0,0],wind=[1.25,0,2.5],terrain=False))


def curtain():
    def fold(u, v):
        return [1.7*(u-.5),-2.45*v,.095*math.sin(u*6.*math.pi)]
    return prepare(sheet(7, 3, warp=fold), material=dict(preset="silk"),
                   attachments=[dict(id="rail",group="rail")],
                   fabric=dict(width=1.7,height=2.45,tint=[.18,.15,.54],climate=[0,0,.5]))


def mesh_net():
    return prepare(net(),material=dict(preset="elastic"),
                   attachments=[dict(id="rope",group="rail")],
                   fabric=dict(width=1,height=1,climate=[0,0,0],terrain=False),
                   solver=dict(continuous=True))


def cloak(triangles=98):
    return prepare(cape(),simulation=dict(triangles=triangles),material=dict(preset="wool"),
                   attachments=[dict(id="neck",group="collar"),dict(id="clasp",group="clasp")],
                   fabric=dict(kind=1,motif=1,width=.64,height=1.65,tint=[.61,.018,.042],terrain=False))
