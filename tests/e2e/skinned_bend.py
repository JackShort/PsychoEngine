"""A dense skinned tube with two joints and a clip that bends it.

The tube stands on its first joint. The second joint, a third of the way
up, turns the upper part toward +Z over the first half second of the clip
and holds it there. Weights blend over a band
around that joint, so the bend is smooth and the dominant joint changes
along one ring. A negative turn bends it toward -Z, and the second joint
can have another name. Written for tests/e2e/clustered_geometry.py.
"""
from math import sin, cos, pi
import json
import struct


def smooth(t):
    t = min(1., max(0., t))
    return t*t*(3-2*t)


def bend(path, height=3.2, radius=.32, around=64, along=120, lift=1.1, turn=1, joint="elbow"):
    data = bytearray()
    views, accessors = [], []

    def view(raw, target=None):
        data.extend(bytes((-len(data)) % 4))
        entry = dict(buffer=0, byteOffset=len(data), byteLength=len(raw))
        if target:
            entry["target"] = target
        views.append(entry)
        data.extend(raw)
        return len(views)-1

    def accessor(rows, code, component, kind, bounds=False, target=None):
        count = len(rows[0])
        pack = struct.Struct("<" + str(count) + code).pack
        meta = dict(bufferView=view(b"".join(pack(*row) for row in rows), target), componentType=component,
                    count=len(rows), type=kind)
        if bounds:
            meta.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
        accessors.append(meta)
        return len(accessors)-1

    points, normals, uv, joints, weights, ids = [], [], [], [], [], []
    for j in range(along+1):
        v = j/along
        y = v*height
        w = smooth((y-lift+.25)/.5)
        for i in range(around+1):
            u = i/around
            a = 2*pi*u
            points.append((radius*cos(a), y, radius*sin(a)))
            normals.append((cos(a), 0., sin(a)))
            uv.append((u*2, v*4))
            joints.append((0, 1, 0, 0))
            weights.append((1-w, w, 0., 0.))
            if i and j:
                d = j*(around+1)+i
                b = d-around-2
                ids.extend([(b,), (d,), (b+1,), (d,), (b,), (d-1,)])
    primitive = dict(material=0, indices=accessor(ids, "H", 5123, "SCALAR", target=34963), attributes=dict(
        POSITION=accessor(points, "f", 5126, "VEC3", True), NORMAL=accessor(normals, "f", 5126, "VEC3"),
        TEXCOORD_0=accessor(uv, "f", 5126, "VEC2"), JOINTS_0=accessor(joints, "H", 5123, "VEC4"),
        WEIGHTS_0=accessor(weights, "f", 5126, "VEC4")))
    # Column-major inverse binds: identity, and a lift down to the joint.
    inverse = [(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1),
               (1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, -lift, 0, 1)]
    binds = accessor(inverse, "f", 5126, "MAT4")
    # Bent a right angle toward +Z after half a second, then held there
    # for ten minutes.
    times = [0., .5, 600.]
    bent = (sin(turn*pi/4), 0., 0., cos(turn*pi/4))
    turns = [(0., 0., 0., 1.), bent, bent]
    accessors_time = accessor([(t,) for t in times], "f", 5126, "SCALAR", True)
    accessors_turn = accessor(turns, "f", 5126, "VEC4")
    model = dict(
        asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0, 1])],
        nodes=[dict(mesh=0, skin=0), dict(name="base", children=[2]), dict(name=joint, translation=[0, lift, 0])],
        meshes=[dict(primitives=[primitive])], skins=[dict(joints=[1, 2], inverseBindMatrices=binds)],
        animations=[dict(name="bend", samplers=[dict(input=accessors_time, output=accessors_turn, interpolation="LINEAR")],
                         channels=[dict(sampler=0, target=dict(node=2, path="rotation"))])],
        materials=[dict(name="enamel", pbrMetallicRoughness=dict(metallicFactor=0., roughnessFactor=.5,
                                                                 baseColorFactor=[.62, .58, .21, 1]))],
        bufferViews=views, accessors=accessors, buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",", ":")).encode()
    blob += b" "*((-len(blob)) % 4)
    data.extend(bytes((-len(data)) % 4))
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28+len(blob)+len(data), len(blob), b"JSON")
                     + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)
