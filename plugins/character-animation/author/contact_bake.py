"""Refine an in-place solved take with sparse local rotation keys over moving support planes."""
from dataclasses import dataclass
from hashlib import sha256
from json import dumps
from math import dist, hypot, isfinite, sqrt
from .profiles import joint_index
from .bake import bake


def _add(a, b):
    return [x + y for x, y in zip(a, b)]


def _sub(a, b):
    return [x - y for x, y in zip(a, b)]


def _scale(v, k):
    return [x * k for x in v]


def _avg(a, b):
    return [(x + y) * .5 for x, y in zip(a, b)]


def _dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def _vec(a, n, where):
    if not isinstance(a, (tuple, list)) or len(a) != n or any(
            type(x) not in (int, float) or not isfinite(x) for x in a):
        raise ValueError(f'{where} requires {n} finite numbers')
    return list(a)


def _unit(v, where='direction'):
    length = hypot(*v)
    if length < 1e-10:
        raise ValueError(f'degenerate {where}')
    return _scale(v, 1 / length)


def _inv(q):
    return [-q[0], -q[1], -q[2], q[3]]


def _mul(a, b):
    x, y, z, w = a
    l, m, n, k = b
    return _unit([w*l+x*k+y*n-z*m, w*m+y*k+z*l-x*n, w*n+z*k+x*m-y*l, w*k-x*l-y*m-z*n])


def _turn(a, b):
    x, y, z = _unit(a)
    u, v, w = _unit(b)
    return _unit([y*w-z*v, z*u-x*w, x*v-y*u, 1+x*u+y*v+z*w], 'half-turn')


def _rot(q, p):
    x, y, z, w = q
    a, b, c = p
    u, v, r = (y*c-z*b)*2, (z*a-x*c)*2, (x*b-y*a)*2
    return [a+u*w+y*r-z*v, b+v*w+z*u-x*r, c+r*w+x*v-y*u]


def _mid(a, b):
    return _unit(_add(a, b) if _dot(a, b) >= 0 else _sub(a, b), 'rotation')


def _plane(value):
    value = _vec(value, 4, 'support plane')
    length = hypot(*value[:3])
    if length < 1e-8:
        raise ValueError('support plane has no normal')
    return _scale(value, 1 / length)


def _chain(profile, effector):
    rig = profile['rig']
    idx = profile['effectors'].get(effector)
    if idx is None:
        raise ValueError(f'unknown effector {effector!r}')
    path = 'effectors.' + effector
    chain = rig['chains'][joint_index(idx, rig['count'], path)]
    if chain[3] != 1:
        raise ValueError(f'{path} must be a support')
    chain = tuple(joint_index(i, len(profile['joints']), path) for i in chain[:3])
    a, b, c = chain
    if not (a < b < c and rig['bind'][c][3] == b+1 and rig['bind'][b][3] == a+1):
        raise ValueError(f'{path} must be a direct two-link chain')
    return chain


def footprint(profile, frame, effector, vertices):
    """Convert rigid, fitted model-space points to a terminal joint's local metres."""
    j = _chain(profile, effector)[2]
    p = _vec(frame['positions'][j][:3], 3, 'terminal joint')
    q = _unit(_vec(frame['rotations'][j], 4, 'terminal rotation'))
    points = [_rot(_inv(q), _sub(_vec(v, 3, 'vertex'), p)) for v in vertices]
    if not 1 <= len(points) <= 256:
        raise ValueError('supply 1..256 points on the rigid sole or its convex envelope')
    return points


@dataclass
class _Sample:
    at: float
    pos: list
    rot: list
    plane: list


def _sample(frame, plane, ids):
    p, q = {}, {}
    for j in ids:
        p[j] = _vec(frame['positions'][j][:3], 3, 'position')
        q[j] = _unit(_vec(frame['rotations'][j], 4, 'rotation'), 'rotation')
    return _Sample(frame['tick'], p, q, _plane(plane))


def _tween(parents, ids, x, y):
    # Interpolate each local channel first, then accumulate along the chain.
    g, r = {}, {}
    for n in ids:
        j = parents[n]
        if j < 0:
            g[n] = _avg(x.pos[n], y.pos[n])
            r[n] = _mid(x.rot[n], y.rot[n])
        else:
            a = _inv(x.rot[j])
            b = _inv(y.rot[j])
            offset = _avg(_rot(a, _sub(x.pos[n], x.pos[j])), _rot(b, _sub(y.pos[n], y.pos[j])))
            g[n] = _add(g[j], _rot(r[j], offset))
            r[n] = _mul(r[j], _mid(_mul(a, x.rot[n]), _mul(b, y.rot[n])))
    return _Sample((x.at+y.at)*.5, g, r, _plane(_avg(x.plane, y.plane)))


def _clearance(row, j, points):
    # Rotate a single plane normal into the local rigid frame.
    normal = row.plane[:3]
    local = _rot(_inv(row.rot[j]), normal)
    return row.plane[3] + _dot(normal, row.pos[j]) + min(local[0]*x+local[1]*y+local[2]*z for x,y,z in points)


def _lift(profile, chain, row, lift, max_shift):
    """Smallest normal-only correction, preserving both segment lengths and terminal orientation."""
    a, b, c = chain
    A, B, C = (row.pos[j] for j in chain)
    arm, leg = _sub(B, A), _sub(C, B)
    x, y = hypot(*arm), hypot(*leg)
    target = _add(C, _scale(row.plane[:3], lift))
    delta = _sub(target, A)
    reach = hypot(*delta)
    rig = profile['rig']
    low, high = rig['limits'][b][:2]
    if reach < max(1e-8, abs(x-y), low-1e-7) or reach > min(x+y, high+1e-7):
        return 'reachLimit'
    axis = _unit(delta)
    guide = _sub(rig['bind'][c][:3], rig['bind'][a][:3])
    if hypot(*guide) > 1e-8 and _dot(axis, _unit(guide)) < rig['limits'][a][2]-1e-7:
        return 'swingLimit'
    d = (x*x-y*y+reach*reach)/(2*reach)
    side = _sub(arm, _scale(axis, _dot(arm, axis)))
    if hypot(*side) < 1e-7:
        return 'ambiguousBend'
    bent = _add(_scale(axis, d), _scale(_unit(side), sqrt(max(0, x*x-d*d))))
    shin = _sub(delta, bent)
    if max(dist(arm, bent), lift) > max_shift:
        return 'correctionLimit'
    qa = _mul(_turn(arm, bent), row.rot[a])
    qb = _mul(_turn(leg, shin), row.rot[b])
    row.rot[a], row.rot[b] = qa, qb
    row.pos[b], row.pos[c] = _add(A, bent), target
    return 'corrected'


def _refine(profile, frames, name, shape, parents, tolerance, max_shift, depth, budget):
    chain = _chain(profile, name)
    a, b, c = chain
    ids = [c]
    while parents[ids[-1]] >= 0:
        ids.append(parents[ids[-1]])
    ids.reverse()
    points = [_vec(p, 3, 'sole point') for p in shape['points']]
    if not 1 <= len(points) <= 256:
        raise ValueError(f'{name}.points requires 1..256 samples')
    planes = shape['planes']
    if len(planes) != len(frames):
        raise ValueError(f'{name}.planes needs one plane per frame')
    original = [_sample(f, plane, ids) for f, plane in zip(frames, planes)]
    if any(_dot(l.plane[:3], r.plane[:3]) <= 0 for l, r in zip(original, original[1:])):
        raise ValueError(f'{name}.planes changes direction by at least a right angle in one key')
    additions, events = [], []

    def clearance(v):
        return _clearance(v, c, points)

    def midpoint(l, r):
        return _tween(parents, ids, l, r)

    def split(l, r, left):
        if not left:
            return
        mid = midpoint(l, r)
        before = clearance(mid)
        if before >= -tolerance:
            if min(clearance(l), clearance(r)) >= tolerance:
                return
            if min(clearance(midpoint(l, mid)), clearance(midpoint(mid, r))) >= -tolerance:
                return
        if len(additions)*3 >= budget:
            raise ValueError(f'{name} exceeds the supplementary rotation key budget')
        start = [mid.pos[k] for k in chain]
        status = _lift(profile, chain, mid, 2e-6-before, max_shift) if before < -tolerance else 'subdivide'
        if status in ('corrected', 'subdivide'):
            additions.append(mid)
        events.append(dict(tick=mid.at, status=status, beforeM=before, afterM=clearance(mid),
            kneeM=dist(start[1], mid.pos[b]), terminalM=dist(start[2], mid.pos[c]),
            lengthErrorM=max(abs(dist(mid.pos[j], mid.pos[k])-dist(start[i], start[i+1]))
                             for i, (j, k) in enumerate(((a, b), (b, c))))))
        if status in ('corrected', 'subdivide'):
            split(l, mid, left-1)
            split(mid, r, left-1)

    for l, r in zip(original, original[1:]):
        split(l, r, depth)
    corrections = {k: [] for k in chain}
    for mid in sorted(additions, key=lambda v: v.at):
        for j in chain:
            i = parents[j]
            corrections[j].append((mid.at, _mul(_inv(mid.rot[i]), mid.rot[j]) if i >= 0 else mid.rot[j]))
    # Check the final local interpolation independently at uniform dyadic times.
    # Refusing a correction and exhausting depth can both leave a residual.
    extras = {v.at:v for v in additions}
    def inside(left, right, levels, corrected):
        if levels:
            tick = (left.at + right.at) * .5
            mid = extras.get(tick) if corrected else None
            if mid is None:
                mid = midpoint(left, right)
            yield from inside(left, mid, levels-1, corrected)
            yield mid
            yield from inside(mid, right, levels-1, corrected)
    def evaluate(corrected):
        result = dict(samples=0, belowTolerance=0, minimumM=None, tick=None)
        def observe(v):
            low = clearance(v)
            result['samples'] += 1
            if low < -tolerance:
                result['belowTolerance'] += 1
            if result['minimumM'] is None or low < result['minimumM']:
                result.update(minimumM=low, tick=v.at)
        observe(original[0])
        for left, right in zip(original, original[1:]):
            for v in inside(left, right, depth+1, corrected):
                observe(v)
            observe(right)
        return result
    return corrections, dict(supplementalKeys=len(additions)*3, events=events,
        subdivisions=2**(depth+1), predictedBefore=evaluate(False), predictedAfter=evaluate(True),
        minimumInputM=min(clearance(v) for v in original),
        unresolved=[e for e in events if e['status'] not in ('corrected', 'subdivide')])


def bake_contacts(profile, frames, *, supports, tolerance=.000125, max_shift=.016,
                  depth=4, budget=4098, **options):
    """Return ordinary clip settings plus receipts. Distances use fitted metres.

    An effector maps to points in terminal-local metres and to one model-space
    [nx,ny,nz,d] support plane per key. Signed distance is dot(n, p) + d.
    Planes are relative to the untravelled model, before optional root travel.
    This targets rigid contact pieces and continuous supports. Check the
    resulting mesh in the SDK, especially at corners and support changes.
    """
    if not isinstance(supports, dict) or not supports:
        raise ValueError('declare at least one support')
    if type(depth) is not int or not 1 <= depth <= 5:
        raise ValueError('require 1..5 refinement levels')
    if type(budget) is not int or budget < 0 or budget % 3:
        raise ValueError('rotation key budget must be a nonnegative multiple of three')
    if not all(type(x) in (float, int) and isfinite(x) and x > 0 for x in (max_shift, tolerance)):
        raise ValueError('distances must be finite and positive')
    if len(frames) < 2 or any(type(f.get('tick')) not in (int, float) or not isfinite(f['tick']) for f in frames):
        raise ValueError('provide at least two finite tick times')
    names = profile['joints']
    parents = [joint_index(row[3], i+1, f'bind[{i}].parent')-1
               for i, row in enumerate(profile['rig']['bind'][:len(names)])]
    owned = set()
    for name in supports:
        chain = _chain(profile, name)
        if owned.intersection(chain):
            raise ValueError('support chains overlap')
        owned.update(chain)
    for name in supports:
        a = _chain(profile, name)[0]
        parent = parents[a]
        while parent >= 0:
            if parent in owned:
                raise ValueError('supports must be independent branches')
            parent = parents[parent]
    settings, audit = bake(profile, frames, **options)
    fps = audit['sampleRate']
    channel = {row['node']:row for row in settings['animations'][0]['channels'] if row['path']=='rotation'}
    receipts = {}
    total = 0
    for name in sorted(supports):
        fresh, detail = _refine(profile, frames, name, supports[name], parents, tolerance, max_shift, depth, budget-total)
        receipts[name] = detail
        total += detail['supplementalKeys']
        for j, extra in fresh.items():
            if not extra:
                continue
            track = channel[names[j]]
            pairs = list(zip(track['times'], track['values']))
            pairs.extend(((at-frames[0]['tick'])/fps, q) for at,q in extra)
            times, values = [], []
            for time,q in sorted(pairs):
                if times and time <= times[-1]:
                    raise ValueError('excessive key density')
                if values and _dot(values[-1], q) < 0:
                    q = _scale(q,-1)
                times.append(time)
                values.append(q)
            track.update(times=times, values=values)
    audit.update(algorithm='local-trs-contact-v1', baseSHA256=audit['sha256'],
        supplementalKeys=total, keys=audit['keys']+total, supports=receipts,
        toleranceM=tolerance, correctionLimitM=max_shift, depth=depth,
        sha256=sha256(dumps(settings,sort_keys=True,separators=(',',':')).encode()).hexdigest())
    return settings, audit
