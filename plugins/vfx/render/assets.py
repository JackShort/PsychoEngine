"""Immutable project geometry and flipbook inputs for GPU ABI 1.

Nothing here reads files or executes project code. Supply an authorized,
session-bound callable to use the public models.mesh API.
"""
import base64
import hashlib
import math
import struct


MAX_TRIANGLES = 256
MAX_TEXELS = 512 * 512


def _resource(raw, fmt):
    return dict(kind="buffer", format=fmt, bytes=len(raw),
                data=base64.b64encode(raw).decode("ascii"))


def project_mesh(call, asset, *, revision=None, piece=0, material=(1., 1., 1., .28)):
    """Read one pinned piece from both LODs. Returns geometry plus provenance.

    Ship only with the rights to redistribute the incorporated geometry.
    """
    options = {} if revision is None else {"revision": revision}
    header = call("models.mesh", id=asset, piece=piece, **options)
    if (header["version"] != 1 or header["asset"] != asset or header["piece"] != piece or
            revision is not None and header["revision"] != revision):
        raise ValueError("expected models.mesh version 1 for requested asset")
    binding = dict(id=asset, revision=header["revision"], piece=piece, pin=header["pin"])

    def rows(lod, table, maximum):
        params = dict(**binding, lod=lod, table=table, limit=256)
        found = []
        total = None
        cursors = set()
        while True:
            page = call("models.mesh", **params)
            if total is None:
                total = page["total"]
            if (page["pin"] != header["pin"] or page["meshId"] != header["meshId"] or
                    page["asset"] != asset or page["revision"] != binding["revision"] or
                    page["table"] != table or page["piece"] != piece or page["lod"] != lod or
                    page["start"] != len(found) or page["total"] != total or
                    type(total) is not int or not 0 <= total <= maximum or
                    not isinstance(page["rows"], list) or len(page["rows"]) > params["limit"] or
                    len(found) + len(page["rows"]) > total):
                raise ValueError(f"changed model or {lod} {table} exceeds {maximum}")
            found.extend(page["rows"])
            if not page["truncated"]:
                if len(found) != page["total"]:
                    raise ValueError("incomplete VFX mesh page")
                return found
            if (not page["rows"] or len(found) == total or
                    not isinstance(page["cursor"], str) or not page["cursor"] or
                    page["cursor"] in cursors):
                raise ValueError("invalid VFX mesh continuation")
            cursors.add(page["cursor"])
            params["cursor"] = page["cursor"]

    out = dict(material=list(material), provenance={
        key: header[key] for key in ("asset", "revision", "digest", "meshId", "pin", "piece")
    })
    for lod in ("fine", "coarse"):
        tris = rows(lod, "triangles", MAX_TRIANGLES)
        vertices = rows(lod, "vertices", MAX_TRIANGLES * 3)
        stream = []
        for tri in tris:
            if len(tri["indices"]) != 3 or len(tri["streamIndices"]) != 3:
                raise ValueError("expected triangular VFX geometry")
            for j, i in enumerate(tri["indices"]):
                if (type(i) is not int or not 0 <= i < len(vertices) or vertices[i]["index"] != i or
                        vertices[i]["streamIndex"] != tri["streamIndices"][j]):
                    raise ValueError("mismatched VFX triangle and vertex streams")
                stream.append(vertices[i]["restPosition"])
        out[lod] = stream
    geometry_buffer(out)  # validate before returning a portable record
    return out


def _gem():
    # An asymmetric double pyramid with a bevel around the girdle.
    rim = [(.58, 0., .04), (.18, -.06, .48), (-.49, .05, .2), (-.12, 0., -.38)]
    ring = [(x * .8, .17, z * .8) for x, y, z in rim]
    top, base = (.21, .94, .02), (-.11, -.67, -.16)
    near, far = [], []
    for i in range(4):
        j = (i + 1) % 4
        near.extend([top,ring[j],ring[i], ring[i],ring[j],rim[j],
                     rim[j],rim[i],ring[i], base,rim[i],rim[j]])
        far.extend([top,rim[j],rim[i], base,rim[i],rim[j]])
    return dict(fine=near, coarse=far, material=[1.,1.,1.,.19])


def _scalar(value, limit):
    # The bounded comparison also excludes NaN/Inf and huge integer literals.
    return type(value) in (int, float) and abs(value) <= limit


def geometry_buffer(source=None):
    geometry = _gem() if source is None else source
    if not isinstance(geometry, dict) or set(geometry) - {"fine", "coarse", "material", "provenance"}:
        raise ValueError("expected VFX geometry")
    fine = geometry.get("fine", [])
    coarse = geometry.get("coarse", fine)
    material = geometry.get("material", [1., 1., 1., .28])
    if (not isinstance(material, (tuple, list)) or len(material) != 4 or
            not all(_scalar(v, 16.) and v >= 0 for v in material) or
            material[3] > 1):
        raise ValueError("expected linear nonnegative RGB and roughness in [0,1]")
    for stream in (fine, coarse):
        if (not isinstance(stream, (tuple, list)) or
                not 0 < len(stream) <= MAX_TRIANGLES * 3 or len(stream) % 3):
            raise ValueError(f"VFX stream requires 1..{MAX_TRIANGLES} triangles")
        for point in stream:
            if (not isinstance(point, (tuple, list)) or len(point) != 3 or
                    not all(_scalar(v, 1.e7) for v in point)):
                raise ValueError("expected finite VFX geometry positions")
    all_points = list(fine) + list(coarse)
    center = [(min(xs) + max(xs)) * .5 for xs in zip(*all_points)]
    diameter = 2. * max(math.dist(v, center) for v in all_points)
    if diameter < 1.e-7:
        raise ValueError("zero VFX geometry radius")
    raw = bytearray(struct.pack("<4f", *material))
    for xyz in all_points:
        local = [(v - c) / diameter for v, c in zip(xyz, center)]
        raw.extend(struct.pack("<4f", *local, 1.))
    return dict(resource=_resource(raw, "vec4f"), sha256=hashlib.sha256(raw).hexdigest(),
                fine=len(fine), coarse=len(coarse), vertices=max(len(fine),len(coarse)),
                center=center, diameter=diameter, provenance=geometry.get("provenance"))


def atlas_buffer(atlas=None):
    """Validate and pin one row-major, padded, straight-alpha RGBA8 sheet."""
    if atlas is None:
        return dict(resource=_resource(bytes(32), "u32"), frames=0)
    keys = {"columns", "rows", "frames", "tileWidth", "tileHeight", "padding", "rgba",
            "fps", "colorSpace", "loop", "interpolate", "sourceDigest"}
    if not isinstance(atlas, dict) or set(atlas) != keys:
        raise ValueError("expected atlas " + ", ".join(sorted(keys)))
    w, h, cols, rows, count, padding = (atlas[k] for k in
        ("tileWidth", "tileHeight", "columns", "rows", "frames", "padding"))
    if (not all(type(k) is int for k in (w,h,cols,rows,count,padding)) or
            min(w,h,cols,rows,count) <= 0 or not 0 <= 2 * padding < min(w,h) or
            count > cols * rows or w * h * cols * rows > MAX_TEXELS):
        raise ValueError("VFX atlas dimensions, count or padding are invalid")
    rgba = atlas["rgba"]
    if isinstance(rgba, str):
        if len(rgba) != ((w*h*cols*rows*4 + 2) // 3) * 4:
            raise ValueError("wrong base64 size for the VFX atlas")
        rgba = base64.b64decode(rgba, validate=True)
    if not isinstance(rgba,(bytes,bytearray)) or len(rgba) != w*h*cols*rows*4:
        raise ValueError("expected straight-alpha RGBA8 data for the full VFX atlas")
    if (atlas["colorSpace"] not in ("srgb","linear") or
            not _scalar(atlas["fps"],480.) or atlas["fps"] < 0 or
            not all(type(atlas[k]) is bool for k in ("loop","interpolate"))):
        raise ValueError("invalid VFX atlas sampling controls")
    digest = atlas["sourceDigest"]
    if (not isinstance(digest,str) or len(digest) != 64 or
            any(c not in "0123456789abcdef" for c in digest)):
        raise ValueError("expected a 64-hex VFX atlas source digest")
    flags = int(atlas["colorSpace"] == "srgb") | int(atlas["loop"]) * 2 | int(atlas["interpolate"]) * 4
    raw = struct.pack("<6IfI", w, h, cols, rows, count, padding, atlas["fps"], flags) + rgba
    return dict(resource=_resource(raw, "u32"), frames=count, sourceDigest=digest,
                sha256=hashlib.sha256(raw).hexdigest())
