"""Compare one isolated 13-tick probe with every prefix and three public transports."""
import json
from engine_fixture import fixture


def check(project):
    code = """(module
      (memory (export "memory") 1)
      (func (export "state_ptr") (result i32) (i32.const 128))
      (func (export "step") (param i32) (result i32) (local $n i32)
        (i32.store (i32.const 128) (i32.add (i32.load (i32.const 128)) (i32.const 1)))
        (local.set $n (i32.and (i32.load (i32.const 128)) (i32.const 7)))
        (loop $cost
          (br_if $cost (i32.gt_s (local.tee $n (i32.sub (local.get $n) (i32.const 1))) (i32.const 0))))
        i32.const 0))"""
    manifest = dict(version='1.0.0', abi=2, profile='simulation-v2', targets=['headless','web'],
                    capabilities=[], imports=[], limits=dict(memoryPages=1,fuel=10000,hostCalls=8,outputs=4),
                    simulation=dict(stateBytes=4, systems=['postPhysics']))
    before = lambda: project.call('session.attach')['revision']
    project.call('plugin.install', id='pulse', base=before(), manifest=manifest, wat=code, grants=[],
                 requestKey='install-pulse')
    revision = before()
    args = dict(id='pulse', case=dict(ticks=13))
    result = project.call('plugin.run', **args)['report']
    assert [h['tick'] for h in result['hooks']] == [1,2,3,4,13]
    peak = result['hookPeaks']['postPhysics']
    assert peak['tick'] == 7 and peak['samples'] == 13 and peak['totalFuel'] == result['fuel']
    assert all(result['hookPeaks'][p] is None for p in ('animation','prePhysics','providers'))
    prefix = [project.call('plugin.run',id='pulse',case={'ticks':n})['report']['hooks'][-1]
              for n in range(1,14)]
    assert peak['cost'] == max(prefix, key=lambda x:x['postPhysics']['fuel'])['postPhysics']
    assert sum(x['postPhysics']['fuel'] for x in prefix)==peak['totalFuel']
    assert max(row['postPhysics']['fuel'] for row in result['hooks']) < peak['fuel']
    assert project.mcp('plugin.run', **args)['report'] == result
    scripted = project.call('script.run', source='return (await call("plugin.run",ctx.input)).report',
                            input=args, requestKey='pulse-proof')['result']
    assert scripted == result and before() == revision
    return dict(digest=result['digest'], measurements=[x['postPhysics']['fuel'] for x in prefix],
                trace=[h['tick'] for h in result['hooks']], hookPeaks=result['hookPeaks'],
                matches=['cli','mcp','psychoscript'])


if __name__=='__main__':
    with fixture("peak",capabilities=["read","stage","commit","execute"]) as (p,_):
        print(json.dumps(check(p),indent=2))
