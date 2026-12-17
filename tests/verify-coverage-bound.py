"""Verify a finite bound on fallback using terminal faces and a cap from
the immediate children. Audit all selected triangles on the observed cut.

Run on a local sealed app. Neither the sampler nor the renderer reads this file.
The verifier uses double-precision projected triangle edges, independently of
the cooker's section graphs, convex hulls, coverage masks and set cover.
"""

import argparse
import hashlib
import json
import math
import struct
from collections import defaultdict
from pathlib import Path


def require(condition, message):
    if not condition:
        raise ValueError(message)


def geometry(app, certificate, *, normalize=True, candidates=None):
    info = json.loads((app / "scenery.json").read_text())
    groups = [g for g in info["prototypeHierarchy"]
              if g["slot"] == certificate["slot"] and g["piece"] == certificate["piece"]]
    require(len(groups) == 1, "Expected the certified static hierarchy")
    group = groups[0]
    nodes, roots = group["nodes"], group["roots"]
    root = certificate["root"]
    require(0 <= root < roots <= len(nodes), "Invalid root number")
    pages = {}
    points = {}
    fingerprint = hashlib.sha256()

    def face_ids(node, *, attributes=False):
        page_id, first, size = node["geometry"]
        if page_id not in pages:
            page = next(p for p in info["pages"] if p["id"] == page_id)
            path = (app / "scenery" / (page["name"] + ".mesh")).resolve()
            require(path.parent == (app / "scenery").resolve(), "Expected a local mesh page")
            data = path.read_bytes()
            tag, number, nv, ni, _ = struct.unpack_from("<5I", data)
            require(tag == 0x41525431 and number == page_id, "Unknown geometry format")
            require(20 + nv * 32 + ni * 4 <= len(data), "Truncated mesh")
            pages[page_id] = data, nv, ni
        data, nv, ni = pages[page_id]
        require(0 <= first and size > 0 and size % 3 == 0 and first + size <= ni,
                "Invalid geometry range")

        for at in range(first, first + size, 3):
            vertices = struct.unpack_from("<3I", data, 20 + nv * 32 + at * 4)
            require(max(vertices) < nv, "Vertex outside page")
            if attributes:
                yield tuple(data[20 + v * 32:52 + v * 32] for v in vertices)
                continue
            ids = []
            for v in vertices:
                raw = data[20 + v * 32:32 + v * 32]
                fingerprint.update(raw)
                ids.append(points.setdefault(raw, len(points)))
            yield tuple(ids)

    owners = list(range(roots)) + [None] * (len(nodes) - roots)
    base, fine, local = [], [], set()
    for i, node in enumerate(nodes):
        owner = owners[i]
        require(owner is not None, "Unreachable node")
        first, count = node["children"]
        for j in range(first, first + count):
            require(roots <= j < len(nodes) and j > i and owners[j] is None, "Invalid ownership")
            owners[j] = owner
        if i < roots:
            base.extend(face_ids(node))
        if not count:
            for triangle in face_ids(node):
                if owner == root:
                    local.add(len(fine))
                fine.append(triangle)
    require(fingerprint.hexdigest() == certificate["positionsSha256"],
            "The source or ordinary cut differs from the certified build")
    first, count = nodes[root]["children"]
    child_count = sum(n["geometry"][2] for n in nodes[first:first + count])
    capacity = (child_count - nodes[root]["geometry"][2]) // 3
    require(capacity == certificate["available"], "The child index allowance changed")
    # Replay the actual optional spans separately from the historical
    # immediate-child constraint. Every selected triangle must still come
    # from its own branch. No duplicate positions can bypass the count.
    spans = group.get("support") or [[0, 0] for _ in range(roots)]
    require(len(spans) == roots, "Invalid support record count")
    leaves = [set() for _ in range(roots)]
    levels = [set() for _ in range(roots)]
    budgets = [-n["geometry"][2] for n in nodes[:roots]]
    for i, node in enumerate(nodes[roots:], start=roots):
        owner = owners[i]
        if node["children"][1] > 0:
            levels[owner].update(face_ids(node, attributes=True))
        else:
            leaves[owner].update(face_ids(node, attributes=True))
            budgets[owner] += node["geometry"][2]
    if candidates is not None:
        # Repeated corners and material seams are a single geometric possibility.
        # Enumerate every actual non-root triangle, even if a particular packing
        # would rule out that face for other reasons. This gives a lower bound.
        unique = set()
        for group in leaves + levels:
            for raw in group:
                require(all(v[:12] in points for v in raw), "Candidate outside certified geometry")
                ids = tuple(sorted(points[v[:12]] for v in raw))
                if len(set(ids)) == 3:
                    unique.add(ids)
        candidates.extend(sorted(unique))
    selected = []
    nonterminal = 0
    chosen = {tuple(sorted(f)) for f in base}
    expected = nodes[0]["geometry"][1] + 3 * len(base)
    for owner, (start, count) in enumerate(spans):
        require(0 <= count <= budgets[owner], "Support exceeds the terminal allocation")
        first, children = nodes[owner]["children"]
        if children:
            split = sum(n["geometry"][2] for n in nodes[first:first + children])
            size = nodes[owner]["geometry"][2]
            require(size <= split and size + count <= split + split // 4,
                    "Support exceeds the first split allocation")
        if count == 0:
            require(start == 0, "Invalid empty support")
            continue
        require(start == expected, "Discontinuous support ranges")
        expected += count
        node = {"geometry": [0, start, count]}
        for raw in face_ids(node, attributes=True):
            # Compare all packed bytes in winding order, including UVs,
            # normals, tint and material. Reproject only positions below.
            if raw not in leaves[owner]:
                require(raw in levels[owner], "Unsupported face or changed vertex attributes")
                nonterminal += 1
            require(all(v[:12] in points for v in raw), "Vertex outside certified geometry")
            face = tuple(points[v[:12]] for v in raw)
            key = tuple(sorted(face))
            require(key not in chosen, "Repeated triangle geometry")
            chosen.add(key)
            selected.append(face)
    actual = {
        "selected": len(selected),
        "intermediateOnly": nonterminal,
        "branchSelected": spans[root][1] // 3,
        "terminalAllowance": len(local) - nodes[root]["geometry"][2] // 3,
    }
    coordinates = [struct.unpack("<3f", raw) for raw in points]
    if not normalize:
        return coordinates, base, fine, local, capacity, selected, actual
    center = [(min(axis) + max(axis)) / 2 for axis in zip(*coordinates)]
    radius = max(math.dist(p, center) for p in coordinates)
    require(0 < radius < math.inf, "Invalid model radius")
    normalized = [tuple((x - y) / radius for x, y in zip(p, center)) for p in coordinates]
    return normalized, base, fine, local, capacity, selected, actual


def project(points, stack, turn, px, py):
    # Center the specified ray at (0, 0). The sampler uses 128 rows and
    # 4096 columns. All calculations here use binary64.
    require(1 <= stack <= 2048 and 0 <= turn < 48, "Invalid direction")
    require(0 <= px < 4096 and 0 <= py < 128, "Invalid subpixel")
    phi = stack * 2.399963229728653
    u, v = math.sin(phi), math.cos(phi)
    h = stack * (math.sqrt(2) - 1) % 1
    horizontal = math.sqrt(1 - h * h)
    q = (turn + stack * 0.2749172176354 % 1) / 24 - 1
    theta = math.pi * 0.5 * (1 + 0.08 * q + 0.92 * q ** 3)
    c, s = math.cos(theta), math.sin(theta)
    xx, xy, xz = (4096 * 0.492 * k for k in
                  (v * c - h * u * s, horizontal * s, -u * c - h * v * s))
    yx, yy, yz = (128 * 0.492 * k for k in (u * horizontal, h, v * horizontal))
    x0 = 2047.5 - px
    y0 = 63 + stack * (math.sqrt(3) - 1) % 1 - py
    return [(x * xx + y * xy + z * xz + x0, x * yx + y * yy + z * yz + y0)
            for x, y, z in points]


def crossings(points, triangles):
    # Point containment includes edges. Require the center to be in the
    # strict interior of its two source faces and on no other face.
    hits = []

    for i, (a, b, c) in enumerate(triangles):
        ax, ay = points[a]
        bx, by = points[b]
        cx, cy = points[c]
        if min(ay, by, cy) > 0 or max(ay, by, cy) < 0:
            continue
        if min(ax, bx, cx) > 0 or max(ax, bx, cx) < 0:
            continue
        edges = (ax * by - ay * bx, bx * cy - by * cx, cx * ay - cy * ax)
        if min(edges) > 1e-10 or max(edges) < -1e-10:
            hits.append(i)
        elif min(edges) >= -1e-10 or max(edges) <= 1e-10:
            raise ValueError("Ambiguous edge crossing")
    return hits


def protected(points, triangles, radius, *, columns=32):
    # Inspect every fine sample within the certified margin. One row has
    # the same spacing as 32 columns in sections or one in camera views.
    # Accumulate exact integer
    # ranges along each row using direct edge intersections.
    half = columns * radius
    full = (1 << (2 * half + 1)) - 1
    rows = [0] * (2 * radius + 1)
    for a, b, c in triangles:
        p, q, r = points[a], points[b], points[c]
        if min(p[1], q[1], r[1]) > radius or max(p[1], q[1], r[1]) < -radius:
            continue
        if min(p[0], q[0], r[0]) > half or max(p[0], q[0], r[0]) < -half:
            continue
        p, q, r = sorted((p, q, r), key=lambda t: t[1])
        for y in range(max(-radius, math.ceil(p[1])), min(radius + 1, math.ceil(r[1]))):
            if rows[radius + y] == full:
                continue

            u, v = (p, q) if y < q[1] else (q, r)
            x = p[0] + (r[0] - p[0]) * (y - p[1]) / (r[1] - p[1])
            z = u[0] + (v[0] - u[0]) * (y - u[1]) / (v[1] - u[1])
            left = max(-half, math.ceil(min(x, z)))
            right = min(half + 1, math.ceil(max(x, z)))
            if left < right:
                rows[radius + y] |= ((1 << (right - left)) - 1) << (left + half)
    return all(row == full for row in rows)


def perspective_cases(app, certificate, cases, *, bound=None):
    """Replay individual screen samples independently in binary64."""
    candidates = [] if bound is not None else None
    points, base, fine, _, _, selected, _ = geometry(
        app, certificate, normalize=False, candidates=candidates)
    gaps = []
    rows = []
    for q in cases:
        u, v = q["pixel"]
        inset = q["inset"]
        require(0 <= u < 512 and 0 <= v < 320 and 5 < inset <= 64, "Invalid test pixel")
        ox = q["center"][0] - (u + 0.5)
        oy = q["center"][1] - (v + 0.5)
        image = []
        for p in points:
            d = tuple(x - y for x, y in zip(p, q["eye"]))
            x, y, z = (sum(a * b for a, b in zip(d, q[k]))
                       for k in ("right", "up", "forward"))
            require(z > 0, "Perspective test expects positive depth")
            f = q["focalPixels"] / z
            image.append((ox + x * f, oy - y * f))
        require(not crossings(image, base), "Point now covered by ordinary roots")
        require(protected(image, fine, inset - 1, columns=1),
                "Point lost its reference interior margin")
        require(not protected(image, fine, inset, columns=1),
                "Reference interior margin changed")
        rows.append({"series": q["series"], "index": q["index"], "pixel": [u, v],
                     "inset": inset, "terminalHits": len(crossings(image, fine)),
                     "supportHits": len(crossings(image, selected))})
        if candidates is not None and not rows[-1]["supportHits"]:
            choices = set(crossings(image, candidates))
            require(choices, "No source face can supply this sample")
            gaps.append(choices)
    if bound is not None:
        # Every ray in a pairwise disjoint subset needs a different source
        # face. This witness is valid even when the greedily found subset
        # is not the largest one. Never provide face IDs to the cooker.
        used, lower_bound = set(), 0
        for candidates_for_ray in sorted(gaps, key=len):
            if used.isdisjoint(candidates_for_ray):
                used.update(candidates_for_ray)
                lower_bound += 1
        bound.update(sourceTriangles=len(candidates), missed=len(gaps),
                     sourceOptionsPerMiss=list(map(len, gaps)),
                     distinctOptions=len(set().union(*gaps)),
                     minimumNewFaces=lower_bound, pairwiseDisjoint=lower_bound == len(gaps))
    return rows


def verify(app, certificate):
    points, base, fine, local, capacity, selected, actual = geometry(app, certificate)
    margin = certificate["margin"]
    require(1 <= margin <= 8, "Unsupported margin")
    columns = ["faceA", "faceB", "stack", "turn", "column", "row"]
    require(certificate["columns"] == columns, "Unsupported ray record")
    adjacent = defaultdict(set)
    keys = set()
    missing = 0
    for a, b, stack, turn, x, y in certificate["rays"]:
        require(a < b and {a, b} <= local and b not in adjacent[a], "Invalid face pair")
        require(margin <= y < 128 - margin and 32 * margin <= x < 4096 - 32 * margin,
                "Margin exceeds the probe domain")
        key = stack, turn, x, y
        require(key not in keys, "Repeated ray")
        keys.add(key)
        image = project(points, *key)
        require(not crossings(image, base), f"Covered by regular cut at {key}")
        require(crossings(image, fine) == [a, b], f"Wrong source pair at {key}")
        require(protected(image, fine, margin), f"Unprotected ray at {key}")
        missing += not crossings(image, selected)
        adjacent[a].add(b)
        adjacent[b].add(a)

    # In a clique with k faces, any two omitted faces leave the ray
    # corresponding to that pair uncovered. Thus k-1 faces are necessary.
    used, minimum = set(), 0
    sizes = []
    for i, links in adjacent.items():
        if i in used:
            continue
        component = links | {i}

        require(all(adjacent[v] | {v} == component for v in component),
                "The pairs do not form disjoint complete graphs")
        used.update(component)
        minimum += len(component) - 1
        sizes.append(len(component))
    require(minimum == certificate["required"] and minimum > capacity, "Incorrect bound")
    return {
        "rays": len(keys),
        "groupsBySize": {k: sizes.count(k) for k in sorted(set(sizes))},
        "ifLimitedToImmediateChildrenAndLeafFaces": {
            "required": minimum,
            "available": capacity,
            "atLeastUncovered": minimum - capacity,
        },
        "observed": {
            **actual,
            "uncovered": missing,
        },
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("--require-hit", action="store_true",
                        help="Fail on any remaining missed ray, including requested perspective samples.")
    parser.add_argument("--certificate", type=Path, default=(
        Path(__file__).resolve().parents[1] / "docs/evidence/g10-ray-pairs.json"))
    parser.add_argument("--held-out", type=Path, help="Replay the screen samples in a mixed support report.")
    parser.add_argument("--regression", type=Path, help="Replay a separate set of known perspective misses.")
    options = parser.parse_args()
    certificate = json.loads(options.certificate.read_text())
    result = verify(options.app, certificate)
    if options.held_out:
        shots = json.loads(options.held_out.read_text())["software"]["unseen"]["cases"]
        result["perspective"] = perspective_cases(options.app, certificate, shots)
    if options.regression:
        regression = json.loads(options.regression.read_text())
        require((regression["version"], regression["width"], regression["height"]) == (1, 512, 320),
                "Unknown regression format")
        shots = regression["cases"]
        require(0 < len(shots) <= 1024, "Invalid regression sample count")
        bound = {}
        replay = perspective_cases(options.app, certificate, shots, bound=bound)
        result["regression"] = [dict(row, track=shot["track"]) for shot, row in zip(shots, replay)]
        result["regressionBound"] = bound
    print(json.dumps(result, indent=2))
    if options.require_hit:
        if result["observed"]["uncovered"]:
            raise SystemExit("The active fallback missed a certified ray.")
        if any(r["supportHits"] == 0 for r in result.get("perspective", [])):
            raise SystemExit("The active fallback missed a perspective sample.")
        if any(r["supportHits"] == 0 for r in result.get("regression", [])):
            raise SystemExit("The active fallback missed a regression sample.")
