"""Compare executable authoring plans with installed guest calls and original recipes.

Use python3 -B cook/installed.py [FLUIDS_DIRECTORY] with a public SDK.
"""
from pathlib import Path
import hashlib
import json
import subprocess
import sys

TOOL = Path(__file__).resolve().parents[1]
REPOSITORY = TOOL.parents[1]
ROOT = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else TOOL
sys.path.insert(0, str(ROOT / 'tests'))
import lab


def tool(method, **args):
    return json.loads(subprocess.check_output([
        'node', REPOSITORY/'tools/cookcheck.mjs', TOOL, method,
        json.dumps(args, separators=(',', ':'))]))


def run(p):
    lab.open_package(p)
    report = {}
    desc = tool('describe')['report']
    manifest = json.loads((ROOT/'plugin.json').read_text())['wasm']['manifest']
    for key, fields in desc['fields'].items():
        assert fields == manifest['simulation']['methods'][key]['params'], key
    assert desc['materials'] == lab.recipe('materials')
    for name in desc['presets']:
        reply = tool('create', preset=name, entities=['baffle'])
        plan = reply['files']['plan']
        source = reply['files']['source']
        assert source == lab.recipe(name)
        reference = lab.plan(p, source, name)
        assert reference['ok'] and plan['ok']
        for key in ('regions', 'issues', 'ids', 'calls', 'version'):
            assert plan[key] == reference[key], (name, key)
        for key in ('cells', 'particles', 'work', 'stateBytes', 'channelBytes', 'fieldBytes', 'lightBytes', 'lightCapacity', 'project', 'gpu', 'passes'):
            assert plan['allocation'][key] == reference['allocation'][key], (name, key)
        if 'probe' in plan:
            probe = plan['probe']
        else:
            assert name == 'fire' and plan['requiredEntities'] == ['baffle']
            body = dict(kind='kinematic', terrain=False, shape=dict(type='box', halfExtents=[.63,.31,.72]))
            probe = dict(id='fluids', case=dict(ticks=3, seed=41,
                         entities=[dict(id='baffle', at=[-1.27,1.55,0], body=body)],
                         calls=[dict(tick=1, **c) for c in plan['calls']]))
        trial = p.call('plugin.run', **probe)['report']
        assert trial['tick'] == 3
        assert all(item['result'].get('accepted', True) for item in trial['methods'])
        assert len(plan['calls']) == len(trial['methods'])
        peak = max(h['postPhysics']['fuel'] for h in trial['hooks'])
        report[name] = dict(source=reply['hashes']['source'], plan=reply['hashes']['plan'],
                            calls=len(plan['calls']), post=peak, work=plan['allocation']['work'],
                            cells=plan['allocation']['cells'], particles=plan['allocation']['particles'])
    return dict(cases=report, matchedOriginalPlans=True,
                authoringWasm=hashlib.sha256((TOOL/'bin/cook.wasm').read_bytes()).hexdigest())


if __name__ == '__main__':
    with lab.guestbuild.sandbox() as instance:
        print(json.dumps(run(instance), indent=2, allow_nan=False))
