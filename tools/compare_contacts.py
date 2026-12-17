"""Pair two tests/motion_contacts.py audits on the same fixed-tick route.
The optional presentation input references local frames. Share only the summary.
"""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
import re


def check(flag, reason):
    if not flag:
        raise ValueError(reason)


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def validate_measurements(receipt, poses):
    """Independently reconstruct the browser's nearest-rank statistics."""
    anchors, previous = {}, {}
    distances = {'sole': ([], []), 'slide': ([], []), 'toe': ([], [])}
    drift = []
    count = 0
    for pose in poses:
        if pose['cut']:
            anchors.clear()
            previous.clear()
        for contact in pose['contacts']:
            if not contact['contact'] or contact['weight'] < .999:
                continue
            check(contact['solved'], 'Unsolved planted foot')
            key = tuple(contact[k] for k in ('node','support','since'))
            goal = contact['anchor']
            feet = (contact['rawSole'], contact['worldSole'])
            check(all(len(v) == 3 and all(map(math.isfinite, v)) for v in (*feet, goal)),
                  'Invalid contact coordinates')
            if key not in anchors:
                count += 1
                anchors[key] = goal
            drift.append(math.dist(anchors[key], goal))
            last = previous.get(key)
            for slot, foot in enumerate(feet):
                distances['sole'][slot].append(math.dist(foot, goal))
                if last and last[0] + 1 == pose['tick']:
                    distances['slide'][slot].append(math.dist(foot, last[1][slot]))
            previous[key] = pose['tick'], feet
            toe = contact.get('toe')
            if toe and toe['weight'] >= .999:
                distances['toe'][0].append(toe['rawAngle'])
                distances['toe'][1].append(toe['angle'])

    def match(values, reported):
        if not values:
            check(reported is None, 'Unexpected nonempty statistic')
            return
        n = len(values)
        values.sort()
        check(reported and reported['n'] == n, 'Sample count differs from pose trace')
        for name, fraction in [('p50',.5), ('p95',.95), ('max',1)]:
            value = values[math.ceil(n * fraction) - 1]
            check(math.isfinite(value) and math.isclose(value, reported[name], abs_tol=1e-12),
                  f'{name} differs from pose trace')

    check(receipt['anchors'] == count and receipt['full'] == len(drift), 'Contact counts differ')
    match(drift, receipt['anchorTravel'])
    for group, pair in distances.items():
        for label, values in zip(('raw','solved'), pair):
            match(values, receipt[group][label])


def read_audit(directory, profile):
    folder = (directory / profile).resolve(strict=True)
    receipt = json.loads((folder / 'receipt.json').read_bytes())
    check(receipt['schema'] == 1 and receipt['profile'] == profile, 'Incorrect audit profile')
    check(receipt['replay']['identical'] and receipt['replay']['before'] ==
          receipt['replay']['restored'] == receipt['replay']['after'], 'Unstable checkpoint')
    path = folder / 'poses.json'
    check(digest(path) == receipt['poses'], 'Poses were modified')
    poses = json.loads(path.read_bytes())
    check(len(poses) == receipt['ticks'] == receipt['submitted'] > 0, 'Missing submissions')
    check(receipt['solved'] == receipt['full'] > 0, 'Missing fully weighted contacts')
    identity = []
    changes = []
    for tick, pose in enumerate(poses, 1):
        check(pose['tick'] == tick and pose['submitted'], 'Pose tick skipped')
        check(len(pose['xyz']) == 3 and all(map(math.isfinite, pose['xyz'])), 'Invalid root position')
        check(math.isfinite(pose['pelvis']), 'Invalid pelvis drop')
        identity.append((tick, pose['level'], pose['cut'], pose['xyz']))
        if tick > 1 and not pose['cut']:
            changes.append(abs(pose['pelvis'] - poses[tick-2]['pelvis']))
    replay = receipt['replay']
    check(1 <= replay['mid'] <= len(poses) and replay['checkpoint'] == poses[replay['mid']-1]['digest']
          and replay['after'] == poses[-1]['digest'], 'Pose trace and checkpoint disagree')
    check(receipt['cuts'] == [p['tick'] for p in poses if p['cut']], 'Incorrect cut schedule')
    validate_measurements(receipt, poses)
    assets = []
    for frame in receipt['frames']:
        tick = frame['tick']
        check(1 <= tick <= len(poses) and frame['file'] == f'frame-{tick}.png', 'Invalid frame')
        path = folder / frame['file']
        check(not path.is_symlink() and digest(path) == frame['sha256'], 'Frame hash mismatch')
        check(all(poses[tick-1][key] == frame[key] for key in ('clip','level','digest')),
              'Presentation and pose differ')
        assets.append(dict(build=receipt['build'], profile=profile, case=f'tick-{tick}',
                           path=str(path), sha256=frame['sha256'], tick=tick,
                           note=f"{frame['level']} · {frame['clip']}"))
    summary = {key: receipt[key] for key in (
        'build','manifest','player','route','entity','input','browser','profile','horizon',
        'outcomeTick','ticks','cuts','levels','native','browserReplay','replay','clips','submitted',
        'poses','full','solved','anchors','anchorTravel','sole','slide','toe')}
    summary['pelvisChangeMetres'] = dict(steps=len(changes), max=max(changes, default=0),
                                        over80mm=sum(d > .08 for d in changes))
    return summary, identity, assets


def compare(first, second, game, profiles):
    check(re.fullmatch('[a-z0-9][a-z0-9-]*', game), 'Invalid game identifier')
    check(profiles and len(profiles) == len(set(profiles)), 'Choose distinct profiles')
    report = dict(schema=1, game=game, profiles={})
    review = dict(schema=1, title='Foot contacts', games=[], assets=[], requirements=[])
    shape = None
    for profile in profiles:
        check(profile in ('standard','compact'), 'Unknown player profile')
        a, path, baseline = read_audit(first, profile)
        b, other, candidate = read_audit(second, profile)
        for key in ('player','route','input','entity','horizon','outcomeTick','ticks','browser'):
            check(a[key] == b[key], f'Different {key}')
        check(a['build'] != b['build'], 'Supply two different game builds')
        check(path == other, 'Root positions, levels or cuts changed')
        ticks = [asset['tick'] for asset in baseline]
        check(ticks and len(ticks) == len(set(ticks)) and ticks == [asset['tick'] for asset in candidate],
              'Frame schedules differ')
        pair = (a['build'], b['build'], a['input'], a['entity'], path, ticks)
        if shape is None:
            shape = pair
        else:
            check(shape == pair, 'Different project, root or sampling schedule across profiles')
        report['profiles'][profile] = dict(baseline=a, candidate=b, matchingRoots=len(path),
                                           frameTicks=ticks)
        for label, frames in [('Baseline',baseline),('Candidate',candidate)]:
            review['requirements'].append(dict(game=game, source='image', profile=profile,
                                                build=frames[0]['build'], cases=[f['case'] for f in frames]))
            for frame in frames:
                frame.update(game=game, note=f"{label} · {frame['note']}")
                review['assets'].append(frame)
    start = review['assets'][0]['case']
    review['games'].append(dict(id=game, title=game.replace('-',' ').title(), start=start, compare=start,
                                focus='Compare the same tick and display profile across both builds. Check the stance and ground contact.'))
    return report, review


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('baseline', type=Path)
    p.add_argument('candidate', type=Path)
    p.add_argument('game')
    p.add_argument('--presentation', type=Path)
    p.add_argument('--profile', choices=['standard','compact'], action='append')
    args = p.parse_args()
    report, review = compare(args.baseline, args.candidate, args.game, args.profile or ['standard','compact'])
    if args.presentation:
        args.presentation.write_text(json.dumps(review, indent=2)+'\n')
    print(json.dumps(report, indent=2, allow_nan=False))


if __name__ == '__main__':
    main()
