"""Compare scene-aware deposits to the preceding release at a fixed tick.

Use an empty destination. Never grant permissions from the comparison input.
The optional reference path and SHA-256 must be supplied together.
"""
import argparse
from pathlib import Path
import json,os,subprocess
from browser import ROOT,PRESETS,TESTS,digest,read,write,stage,source,observe
from guestbuild import sandbox


def play(base,name,variant,path,archive):
    dst=base/name/variant
    with sandbox() as p:
        preset=read(PRESETS/(name+'.json'))
        rev=stage(p,preset)
        grants=read(ROOT/'plugin.json')['permissions']
        package=p.call('plugin.package.inspect',path=str(path),id='atmosphere',sha256=archive)['release']
        assert package['sha256']==archive and package['permissions']==grants
        data=p.call('plugin.package.install',path=str(path),base=rev,
                    allow={'atmosphere':grants},requestKey='weather')
        assert data['details']['lock']['atmosphere']['sha256']==archive
        rev=source(p,data['revision'],preset,True)
        _,obs=observe(p,rev,name,[302,540,690])
        output=p.export(rev,variant)
        check=json.loads(subprocess.check_output([p.binary,'verify',output],env=p.env))
        assert check['build']==p.build
        receipt=dict(name=name,variant=variant,build=p.build,revision=rev,archive=archive,
                     version=package['version'],sdk=os.environ.get('PIN'),
                     player=digest(output/('app-'+p.build)/'player_bg.wasm'),
                     guest=digest(path/'lib/atmosphere.wasm'),samples=obs,
                     files={str(f.relative_to(output)):digest(f) for f in output.rglob('*') if f.is_file()})
        write(dst/'source.json',receipt)
        subprocess.run(['node',TESTS/'lamps.mjs',dst,output],check=True)
    return receipt


def compare(path):
    results={}
    for profile in ('standard','compact'):
        previous,now=[read(path/p/profile/'observed.json') for p in ['reference','current']]
        assert previous['dimensions']==now['dimensions']
        rows={}
        for key,frame in now['frames'].items():
            ref=previous['frames'][key]
            for attr in ['tick','camera','stats','receivers','sprites','cloud','mask','control']:
                assert frame[attr]==ref[attr],(path,key,attr)
            rows[key]=dict(reference=ref['sha256'],current=frame['sha256'],
                           average=[ref['linear'],frame['linear']])
        # Change seen with authored lamps, less any change with all lamps absent.
        # The directional light and the underlying scene stay fixed.
        gain={}
        for zone in ('lower','upper','all'):
            def delta(d,key):
                return [a-b for a,b in zip(d['frames'][key]['linear'][zone],d['frames']['unlit']['linear'][zone])]
            old=delta(previous,'lamps')
            new=delta(now,'lamps')
            gain[zone]=[b-a for a,b in zip(old,new)]
        results[profile]=dict(views=rows,differenceOfDifferences=gain)
        print(path.name,profile,'net change in mean linear RGB',gain,flush=True)
    return results


if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('out',type=Path)
    cli.add_argument('--reference',type=Path)
    cli.add_argument('--digest')
    cli.add_argument('--place',action='append',choices=['harbour','mountain'])
    args=cli.parse_args()
    if bool(args.reference)!=bool(args.digest):cli.error('Supply --reference and --digest together')
    folder=args.out.resolve()
    folder.mkdir(exist_ok=False,parents=True)
    with sandbox() as project:
        signed=project.call('plugin.package.inspect',path=str(ROOT),id='atmosphere')['release']['sha256']
    compare_all={}
    for place in args.place or ['harbour','mountain']:
        now=play(folder,place,'current',ROOT,signed)
        if args.reference:
            old=play(folder,place,'reference',args.reference.resolve(),args.digest)
            for key in ['player','guest','sdk']: assert old[key]==now[key]
            assert [r['state'] for r in old['samples']]==[r['state'] for r in now['samples']]
            compare_all[place]=compare(folder/place)
            write(folder/'comparison.json',dict(reference=args.digest,current=signed,sdk=now['sdk'],results=compare_all))
