"""Check benchmark.py receipts offline, independent of sessions and local game data."""
from pathlib import Path
import argparse
import json
import hashlib
import gzip
import math
from benchmark import aggregate, write


def require(ok, why):
    if not ok:
        raise ValueError(why)


def verify_row(folder, entry, name, request, settings):
    filename = name+'.json.gz'
    path = folder/filename
    require(entry['raw'] == filename and not path.is_symlink(), f'{name} unexpected path')
    raw = gzip.decompress(path.read_bytes())
    require(hashlib.sha256(raw).hexdigest() == entry['sha256'], f'{name} changed evidence')
    data = json.loads(raw)
    require(data['request'] == request and data['seal'] == settings['seal'], f'{name} wrong request or game')
    profile, stage, _ = name.split('-')
    op = 'gi.cost' if stage == 'gi' else 'profile.measure'
    require(data['operation'] == op and data['build'] == settings['build'], f'{name} wrong source')
    require(entry['profile'] == profile == data['profile'] and entry['stage'] == stage, f'{name} wrong profile')
    conditions = {k:data.get(k) for k in ('platform','browser','adapter','build','seal','module','profile',
                                           'settings','viewport','harness','profileHarness','costHarness')}
    require(conditions == entry['conditions'], f'{name} device or settings mismatch')
    checks = data.get('checks', [])
    failures = [c['assert'] for c in checks if not c.get('pass')]
    require(entry['misses'] == failures and entry['checks'] == checks, f'{name} checks disagree')
    require(entry['verdict'] == data['verdict'] and entry['shot'] == request.get('shot'), f'{name} verdict differs')
    metrics = data.get('metrics') or {}
    require(entry['metrics'] == metrics and entry['summary'] == data.get('summary'), f'{name} metrics disagree')
    require(all(not isinstance(v, (int,float)) or math.isfinite(v) for v in metrics.values()),
            f'{name} non-finite metric')
    if stage == 'cold':
        keys = {'wire','firstMs','profile','simulation.progress'}
        keys.update(c['assert'] for c in checks
                    if c['assert'].startswith('counts.') or c['assert'] in ('player.errors','scale'))
        passed = {c['assert'] for c in checks if c.get('pass')}
        ok = keys <= passed and not data.get('errors') and not data.get('external')
    else:
        ok = data['verdict'] == 'pass'
        require(not ok or bool(checks) and not failures, f'{name} lacks passing checks')
    require(entry['qualified'] == ok, f'{name} qualification differs')
    return dict(name=name, sha256=entry['sha256'], qualified=ok, misses=failures,
                shot=request.get('shot'), scale=request.get('scale'), metrics=metrics)
def audit(folder):
    result = json.loads((folder/'summary.json').read_bytes())
    run = json.loads((folder/'run.json').read_bytes())
    settings, rows = result['settings'], result['runs']
    require(run['settings'] == settings and run['trial'] == result['trial'], 'Benchmark pin mismatch')
    require(rows == json.loads((folder/'samples.json').read_bytes()), 'Different samples in report and journal')
    profiles = settings['profiles']
    require(len(set(profiles)) == len(profiles) and set(profiles) <= {'standard','compact'}, 'Profile list')
    shots = settings['shots']
    require(len(set(shots)) == len(shots), 'Repeated shots')
    summaries, totals = [], {}
    for profile in profiles:
        args = dict(profile=profile, build=settings['build'])
        if settings['scale'] is not None:
            args['scale'] = settings['scale']
        scale = 0
        for stage in ('cold','warm','gi'):
            count = len(shots) if stage == 'gi' else settings[stage]
            for i in range(count):
                name = f'{profile}-{stage}-{i+1:02d}'
                require(len(summaries) < len(rows) and rows[len(summaries)]['name'] == name, f'Expected {name}')
                entry = rows[len(summaries)]
                if stage == 'gi':
                    request = dict(args, shot=shots[i], pairs=settings['pairs'], scale=scale or args.get('scale') or 1)
                else:
                    request = dict(args, warm=stage=='warm', seconds=settings['seconds'] if stage=='warm' else 3)
                summaries.append(verify_row(folder, entry, name, request, settings))
                if stage == 'warm':
                    scale = max(scale,entry['metrics'].get('maxScale') or 0)
        groups = aggregate(profile, rows)
        require(groups == result['profiles'][profile], f'{profile} wrong aggregate')
        totals[profile] = {name:dict(count=v['count'], failures=v['failures'], matched=v['matched'],
                                     qualified=v['qualified']) for name,v in groups.items()}
    require(len(summaries) == len(rows), 'Unexpected additional readings')
    full = min(settings['cold'], settings['warm']) >= 5 and settings['seconds'] >= 60 and bool(shots)
    passed = full and all(g['qualified'] for stats in totals.values() for g in stats.values())
    require(full == result['fullProtocol'] and passed == result['measuredChecksPass'], 'Verdict differs')
    proof = dict(schema=1, build=settings['build'], seal=settings['seal'], fullProtocol=full,
                 measuredChecksPass=passed, profiles=totals, samples=summaries)
    if rows:
        first = rows[0]['conditions']
        proof['environment'] = {k:first[k] for k in ('browser','platform','adapter','module')}
    return proof


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('folder', type=Path)
    p.add_argument('--out', type=Path, help='Optional comparison record without local project paths or sessions')
    args = p.parse_args()
    proof = audit(args.folder)
    if args.out:
        write(args.out, proof)
    print(f"Verified {len(proof['samples'])} measurements for {proof['build']}.")
    print('All measured limits passed.' if proof['measuredChecksPass'] else 'Incomplete protocol or missed limits.')
    for name, results in proof['profiles'].items():
        for phase, values in results.items():
            print(f"{name} {phase}  {values['count']-len(values['failures'])}/{values['count']}  "
                  f"matched={values['matched']}  {values['failures'] or ''}")


if __name__ == '__main__':
    main()
