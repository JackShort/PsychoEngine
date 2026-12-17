"""Compare the compiled authoring guest with a clean, installed Ocean package.

Use python3 -B cook/installed.py [OCEAN_DIRECTORY]. This is an optional author
test. The launcher and runtime guest come from the public, pinned SDK.
"""
from pathlib import Path
import hashlib
import json
import math
import subprocess
import sys

TOOL = Path(__file__).resolve().parents[1]
REPOSITORY = TOOL.parents[1]
ROOT = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else TOOL
sys.path.insert(0, str(ROOT / 'tests'))
from support import project
from hydro_proof import COLUMNS, HEIGHTS, measurements
from spectral import reference_variance


def call(method, **args):
    return json.loads(subprocess.check_output([
        'node', REPOSITORY / 'tools/cookcheck.mjs', TOOL, method,
        json.dumps(args, separators=(',', ':'))]))


def check(p, proposal):
    probe = proposal['files']['plan']['probe']
    result = p.call('plugin.run', **probe)['report']
    for item in result['methods']:
        assert item['result'].get('accepted', True), item
    sample = result['methods'][-1]['result']
    assert math.isfinite(sample['height'])
    return dict(plan=proposal['hashes']['plan'], heightM=sample['height'],
                peakPre=max(f['prePhysics']['fuel'] for f in result['hooks']))


def verify(p):
    discovered = call('describe')['report']
    source = json.loads((ROOT / 'plugin.json').read_text())
    spec = source['wasm']['manifest']['simulation']
    for key, desc in discovered['fields'].items():
        if key in spec['methods']:
            assert desc == spec['methods'][key]['params']
        else:
            for field, rules in desc.items():
                assert rules == spec['components'][key]['fields'][field]
    results = {}
    for name in discovered['presets']:
        docs = call('create', preset=name)
        row = results[name] = check(p, docs)
        estimate = docs['report']['spectrum']
        speed = estimate['windSpeedMps']
        fetch = docs['files']['source']['sea']['fetch']
        oracle = reference_variance(speed, fetch) if speed > .05 else 0.
        row['varianceM2'] = estimate['windVarianceM2']
        row['quadratureErrorM2'] = abs(row['varianceM2']-oracle)
        assert row['quadratureErrorM2'] < max(1e-8, oracle*1e-5), row
    assert results['still']['heightM'] == 0
    source = call('create', preset='still')['files']['source']
    hull = dict(id='skiff', center=[0, 0, 0], massKg=8800,
                halfExtents=[2.75, 1, 1.1], velocity=[0, 0, 0],
                hull=dict(columns=COLUMNS, heights=HEIGHTS, ballast=.38))
    edited = call('edit', source=source, ops=[dict(op='add', path='/hulls/-', value=hull)])
    results['custom'] = check(p, edited)
    probe = edited['files']['plan']['probe']
    probe['case'].update(ticks=1, gravity=[0, -9.81, 0], calls=probe['case']['calls'][:1])
    _, observed = measurements(p.call('plugin.run', **probe)['report'], 'skiff')
    trim = edited['report']['hulls'][0]
    error = dict(volumeM3=abs(trim['displacementAtOriginM3']-observed['displacement']),
                 centerM=math.dist(trim['centerAtOriginM'], observed['center']),
                 forceN=math.dist(trim['forcesAtOriginN']+[0]*4, observed['load']))
    assert error['volumeM3'] < 1e-5 and error['centerM'] < 1e-5 and error['forceN'] < .05, error
    return dict(package=source_version(), cases=results, uprightError=error)


def source_version():
    return dict(version=json.loads((ROOT/'plugin.json').read_text())['version'],
                authoringWasm=hashlib.sha256((TOOL/'bin/cook.wasm').read_bytes()).hexdigest())


if __name__ == '__main__':
    with project() as instance:
        print(json.dumps(verify(instance), indent=2, allow_nan=False))
