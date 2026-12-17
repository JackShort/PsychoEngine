"""Collect simulation costs without mutating existing qualification projects.

The warm advance loop is isolated. Only profile.measure evaluates release budgets.
"""
from pathlib import Path
import argparse
import json
from profile_route import MODES

def read(folder,name,build=None):
    path=folder/(name+'.json')
    if not path.exists():return None
    row=json.loads(path.read_text())
    if build is not None and row['build']!=build:
        raise ValueError(f'Wrong build for {path}')
    return row

def timing(item):
    return {k:item[k] for k in ('unit','count','p50','p95','mean') if k in item}

def collect(folder):
    game=read(folder,'fleet')
    if not game:return None
    build=game['build']
    out=dict(build=build)
    warm=read(folder,'advance',build)
    if warm:
        if len(set(warm['digests']))!=1:raise ValueError(f'Nonrepeatable input at {folder}')
        if game.get('checks') and warm['digests'][0]!=game['checks']['48']['digest']:
            raise ValueError(f'Replay mismatch at {folder}')
        out['browserMsPerTick']=dict(count=warm['count'],p50=warm['p50'],p95=warm['p95'],
                                     digest=warm['digests'][0])
    native=read(folder,'native',build)
    if native:
        rows=[v for v in native['rows'] if v['module']=='world']
        out['native']={k:timing(row) for k,row in native['metrics'].items() if
                       k in ('cpu.physics','cpu.poses','cpu.script','cpu.frame','cpu.locomotion')}
        if rows:
            row=rows[0]
            out['native']['gameplay']=dict(inputBytesPerCall=row['inputBytes']/row['invocations'],
               outputBytesPerCall=row['outputBytes']/row['invocations'],script=timing(row['scriptMs']),
               extensionFuel=row['scene']['extensionFuel'],extensionHostCalls=row['scene']['extensionHostCalls'])
    out['release']={}
    for profile in ('standard','compact'):
        result=read(folder,'profile-'+profile,build)
        if not result:continue
        data=result['metrics']
        out['release'][profile]=dict(verdict=result['verdict'],evidence=result['evidence'],
          viewport=result['viewport'],metrics={k:data.get(k) for k in ('ticks','seconds','frames','rate',
          'p50','p95','p99','gpu','simulation','vm','wasm','gpuBytes','wire')},
          unmet=[check for check in result['checks'] if not check['pass']])
    return out

def summary(controls,active=None):
    locations={m:controls/m for m in MODES}
    if active is not None:locations['active']=active
    return {key:collect(location) for key,location in locations.items()}

if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('controls',type=Path)
    cli.add_argument('--active',type=Path)
    args=cli.parse_args()
    print(json.dumps(summary(**vars(args)),allow_nan=False,indent=2))
