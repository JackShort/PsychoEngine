"""Public Hull component for the Ocean simulation-v2 guest.

Use a dynamic box or closed convex solid with local +X along the bow and +Y up. Dimensions are in
metres, independent of visual scale. Set bowMinusZ for bodies facing -Z
with +X right. Columns and material coefficients remain in the solver frame. Keep Body.buoyancy=0. The solver visits
the first four enabled dynamic or kinematic Hull bodies in stable ID order.
Kinematics publish contact without receiving forces. Emissions use contact
during integration and the final body pose at the end of the same tick.

Each of up to twelve disjoint displacement columns
is [local x, keel y, local z, horizontal area in m²]. Areas below 1e-8 m² are
unused. Set the corresponding height to the sealed height in m, or zero to
use the full box height. All areas zero selects an automatically clipped convex shape or the default
tapered hull on a primitive. See README for Piece and geometry statuses.

Ballast is the vertical offset in m of the effective submerged weight below
the actor origin. The sentinel -1 gives 0.52 half-heights for the default
hull, zero for custom geometry. Set it to zero for a body already authored
relative to its centre of mass. Drag coefficients are along local X,Y,Z.
Lift coefficients are for the X-Y planing plane and X-Z lateral plane.
Damping is a fraction of critical heave damping, friction and spin are rates
in 1/s, and wake multiplies the waterline emission strength.

Outputs are overwritten by prePhysics. Displacement is in m³, center is
world-space centre of buoyancy, immersion is the displaced volume fraction,
load is hydrostatic N per column. All force vectors are world N and moment
is total world N·m about the mass pivot, including the ballast couple.
For unusually stiff or light hulls the solver softens excess pressure and
uses implicit angular damping. Buoyancy is limited to twelve times weight.
Hard impacts can also reach the host limit of 1e8 N or N·m per component.
The reported forces include these bounds. This column model approximates
water entry and wave forcing without modeling flooding or structural damage.
"""


def scalar(lo, hi, default):
    return {"type": "f32", "min": lo, "max": hi, "default": default}


components = {
    "Hull": {
        "fields": {
            "bowMinusZ": {"type": "bool", "default": False},
            "columns": {"type": "vec4", "count": 12, "min": -1000, "max": 1000},
            "heights": {"type": "f32", "count": 12, "min": 0, "max": 1000},
            "density": scalar(1, 2000, 1025),
            "drag": {"type": "vec3", "min": 0, "max": 8, "default": [0.13, 1.10, 1.05]},
            "lift": {"type": "vec2", "min": 0, "max": 4, "default": [0.18, 0.52]},
            "damping": scalar(0, 3, 0.60),
            "friction": scalar(0, 8, 0.04),
            "spin": scalar(0, 8, 0.24),
            "ballast": scalar(-1, 1000, -1),
            "wake": scalar(0, 8, 1),
            "displacement": {"type": "f32"},
            "center": {"type": "vec3"},
            "immersion": {"type": "f32"},
            "load": {"type": "f32", "count": 12},
            "buoyancy": {"type": "vec3"},
            "dragForce": {"type": "vec3"},
            "liftForce": {"type": "vec3"},
            "moment": {"type": "vec3"},
            "geometry": {"type":"u32"},
            "capacity": {"type":"f32"},
            "sectionArea": {"type":"f32"},
            "contactFrame": {"type":"vec3","count":3},
        }
    }
}

# Local centroid and full displaced volume are independent of the mass frame.
# model 0 follows the closed convex solid. model 1 is explicit preparation.
components["Piece"]=dict(fields={
    "model":{"type":"u32","min":0,"max":1,"default":0},
    "column":{"type":"vec4","min":-1000,"max":1e9},
    "halfExtents":{"type":"vec3","min":0,"max":1000},
    "density":scalar(1,2000,1025),
    "drag":{"type":"vec3","min":0,"max":8,"default":[0.85,1.02,0.85]},
    "damping":scalar(0,3,0.45),
    "spin":scalar(0,8,0.45),
    "friction":scalar(0,8,0.08),
    **{k:components["Hull"]["fields"][k]for k in (
        "geometry","displacement","capacity","sectionArea","center",
        "buoyancy","dragForce","moment")}
})

# Optional input only on a prepared compound. Single pieces and exact
# compounds carry none of the fixed-size per-part data.
components["PieceParts"]=dict(fields={
    "count":{"type":"u32","max":16},
    "orientations":{"type":"quat","count":16},
    "columns":{"type":"vec4","count":16,"min":-1000,"max":1e9},
    "halfExtents":{"type":"vec3","count":16,"min":0,"max":1000},
})
