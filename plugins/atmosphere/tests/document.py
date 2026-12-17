"""Helpers for the two installed authoring studies, using disposable projects."""
import argparse,json,os,shutil,subprocess
from pathlib import Path
from browser import ROOT, digest, write

def bind(p,n,rev,release,key,doc,args):
    tx=p.call('plugin.cook',id=n,method='create',sha256=release,args=args,requestKey=key)
    plan=dict(base=rev,id=n,document=doc,invocation=tx['invocation']['id'],source=tx['files']['source']['id'])
    assert p.call('plugin.apply',**plan,dryRun=True)['changes']
    accepted=p.call('plugin.apply',**plan,requestKey=key+'Save')['revision']
    rows=p.call('plugin.documents',document=doc,id=n)['rows']
    assert len(rows)==1 and rows[0]['digest']==tx['files']['source']['metadata']['sha256']
    return accepted,rows[0]

def artifact(p,item):
    row=p.call('artifact.read',id=item['id'])
    if row['encoding']!='json':
        raise ValueError('Expected a small JSON product for this fixture')
    return row['data']

def arguments():
    parser=argparse.ArgumentParser(description='Export a weather study into an unused output directory.')
    parser.add_argument('out',type=Path)
    folder=parser.parse_args().out.resolve()
    folder.mkdir(parents=True,exist_ok=True)
    return folder

def emit(base, data, p, rev, obs, name):
    web=p.export(rev,name)
    check=json.loads(subprocess.check_output([p.binary,'verify',web],env=p.env))
    assert check['build']==p.build
    out=base/name
    out.mkdir(exist_ok=True)
    dest=out/p.build
    if dest.exists():raise FileExistsError(dest)
    shutil.move(web,dest)
    write(out/'route.json',dict(preset=data,build=p.build,revision=rev,verification=check,
      manifest=digest(ROOT/'plugin.json'),guest=digest(ROOT/'lib/atmosphere.wasm'),
      sdk=os.environ['PIN'],lock=p.call('plugin.inspect')['providers'],observations=obs))
    print(name,p.build)

