"""Compare height-aware neighbour queries against independent geometry."""
from common import actor, project, request, results, run
import math
import random


def layouts():
    # Tuples contain world centre, vertical half extent and group.
    # Group one uses upright footprints. Group two measures 3D distance.
    yield "unequal", 1., [([0, .2, 0], .2, 1), ([.6, 2, 0], 2., 1)]
    yield "separate", 1., [([0, .2, 0], .2, 1), ([.6, 2.6, 0], 2., 1)]
    yield "mixed", 1., [([0, .25, 0], 2., 1), ([.7, 3.4, 0], 2., 1),
                        ([12, 6, 0], .25, 2)]
    yield "gap", 2., [([0, 4.2, 0], .31, 2), ([.1, 5.6, 0], .3, 2)]
    yield "precision", 1., [([0, .5, 0], 10., 1), ([.00045, 17., 0], 10., 1),
                            ([.00012, 17., 0], 10., 1)]
    yield "ties", 1.5, [([0, 1., 0], 1., 1), ([1., 1., 0], .28, 1),
                        ([-1., 1.5, 0], .74, 1), ([0, 1.7, 1.], .5, 1)]
    for seed in range(18):
        rng = random.Random(1001 + seed)
        members = []
        for i in range(8):
            half = rng.uniform(.2, 2.7)
            point = [rng.uniform(-1., 1.), half + rng.uniform(-1.6, 2.),
                     rng.uniform(-1., 1.)]
            group = (1, 2, 1 + i % 2)[seed % 3]
            members.append((point, half, group))
        yield "seed-" + str(seed), (1., 1.9, 3.)[seed % 3], members


def observer(index, position, half, group, moving=False):
    body = actor(index, position, group=group, owner=2, monitor=1,
                 footprint=[.12, half], radius=.1,
                 kind="dynamic" if moving else "kinematic")
    body["body"]["sensor"] = True
    return body


def traces(p, actors, config, ticks):
    calls = config + [request(t, "trace", id=i + 1)
                      for t in range(2, ticks + 1) for i in range(len(actors))]
    forward = run(p, ticks, calls, actors)
    reverse = run(p, ticks, calls, actors[::-1])
    for key in ("entities", "stateDigest", "methods"):
        assert forward[key] == reverse[key], key
    replies = results(forward)
    assert all(r["accepted"] for r in replies[:len(config)])
    return forward["entities"], replies[len(config):]


def stationary(p, label, radius, members):
    actors = [observer(i, *params) for i, params in enumerate(members, 1)]
    config = [request(1, "configure", group=g, volume=g == 2,
                      radii=[.1, radius, .87, 1.25])
              for g in sorted({member[2] for member in members})]
    entities, replies = traces(p, actors, config, 2)
    assert len(replies) == len(members)
    for i, (a, half, g) in enumerate(members, 1):
        visible = []
        for j, (b, other, _) in enumerate(members, 1):
            if i == j or (g == 1 and abs(a[1] - b[1]) > half + other):
                continue
            d = math.dist(a, b) if g == 2 else math.hypot(a[0] - b[0], a[2] - b[2])
            if d <= radius:
                visible.append((d, j))
        visible.sort()
        near = [j for _, j in visible] + [0] * (8 - len(visible))
        gap = visible[0][0] - .24 if visible else 0.
        report = replies[i - 1]
        bound = entities[f"m{i:03}"]["components"]["Member"]
        assert report["id"] == bound["id"] == i
        assert report["neighbours"] == near, (label, i, near, report)
        assert bound["tick"] == 2
        expected = [near[0], len(visible), gap, 0]
        assert math.dist(bound["social"], expected) < 2e-6, (label, i, expected, bound)


def relative_motion(p):
    # Opposing signs in the diagonals distinguish ground projection from 3D.
    cases = [
        ([0, .54, 0], [0, -.5, 0], True),
        ([0, .36, 0], [0, .5, 0], True),
        ([.21, .41, 0], [-.28, .53, 0], True),
        ([.12, .50, .03], [.12, -.51, .04], True),
        ([.4, .6, .03], [-.25, .8, 0], False),
        ([.4, .6, .03], [.25, -.8, 0], False),
    ]
    samples = 0
    for delta, speed, volume in cases:
        actors = []
        for i, factor in enumerate((-.5, .5), 1):
            position = [factor * delta[0], 4 + factor * delta[1], factor * delta[2]]
            body = observer(i, position, .65, 1, moving=True)
            body["body"]["velocity"] = [factor * v for v in speed]
            actors.append(body)
        config = [request(1, "configure", group=1, volume=volume, radii=[.1, 2., .87, 1.25])]
        _, frames = traces(p, actors, config, 12)
        assert len(frames) == 22
        axes = (0, 1, 2) if volume else (0, 2)
        for a, b in zip(frames[::2], frames[1::2]):
            assert a["tick"] == b["tick"]
            assert a["neighbours"][0] == 2 and b["neighbours"][0] == 1
            d = [b["position"][k] - a["position"][k] for k in axes]
            v = [b["velocity"][k] - a["velocity"][k] for k in axes]
            assert math.hypot(*v) > .05
            closing = sum(x * y for x, y in zip(d, v)) < 0
            expected = int(closing and math.hypot(*d) - .24 < .38)
            assert a["conflicts"] == b["conflicts"] == expected, (a, b)
            samples += 1
    return samples


def pressure(p, per_level, levels, pitch=2.4):
    actors = []
    for floor in range(levels):
        for i in range(per_level):
            point = [(i % 4) * .56, .45 + (floor - (levels // 2 if pitch != 2.4 else 0)) * pitch, (i // 4) * .56]
            body = observer(len(actors) + 1, point, .45, 1)
            body["components"]["Member"]["footprint"] = [.14, .45]
            actors.append(body)
    config = [request(1, "configure", group=1, radii=[.1, 2.6, .87, 1.25])]
    a = run(p, 3, config, actors)
    b = run(p, 3, config, actors[::-1])
    for key in ("entities", "stateDigest", "methods"):
        assert a[key] == b[key]
    for i, actor in enumerate(actors):
        members = a["entities"][actor["id"]]["components"]["Member"]
        peer, count, gap, conflicts = members["social"]
        assert peer and (int(peer) - 1) // per_level == i // per_level
        assert count == min(8, per_level - 1) and abs(gap - .28) < 2e-6
        assert conflicts == 0
    peak = max(row["postPhysics"]["fuel"] for row in a["hooks"])
    assert peak <= 3_800_000
    return peak


def verify(p):
    checks = 0
    for name, radius, members in layouts():
        stationary(p, name, radius, members)
        checks += len(members)
    moving = relative_motion(p)
    print(checks, "stationary samples and", moving, "moving pairs")
    for per_level, levels in ((2, 1), (2, 16), (4, 16), (8, 16), (8, 32), (16, 16), (16, 1)):
        peak = pressure(p, per_level, levels)
        print(levels, "levels of", per_level, "members, peak post-physics fuel", peak)
    # Adjacent occupied bands and negative floor coordinates must survive folding.
    for pitch in (1., 57.6):
        pressure(p, 8, 8, pitch)


if __name__ == "__main__":
    with project() as p:
        verify(p)

