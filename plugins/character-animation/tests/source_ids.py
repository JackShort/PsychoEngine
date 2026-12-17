"""Installed source identity across Psychoscript, CLI and MCP transport."""
from api import build,save,ROOT
from pathlib import Path
import json,os,sys
sys.path.insert(0,str(ROOT/"cook"))
from installed import Check,artifact
def shape(v,parent=None):
    if type(v) in (int,float) and v==0:return parent
    if isinstance(v,list):return [shape(x,parent) for x in v]
    if isinstance(v,dict):return {k:shape(x,parent) for k,x in v.items()}
    return v
def material(r):
    return dict(hash=r['report']['sourceSha256'],digest=r['files']['source']['digest'],id=r['files']['source']['id'],
        products={k:v['digest'] for k,v in r['files'].items()},invocation=r['invocation']['id'])
def trial(p,c,preset):
    rows={}
    base=c.call('seed-'+preset,'create',dict(preset=preset))
    doc=artifact(p,base['files']['source'])
    if preset in ['dialogue','attention']:
        if preset=='dialogue':doc['cues'].insert(0,[0,'rest',.1])
        else:doc['plan']['point'][0]=0
        base=c.call('zero-'+preset,'create',dict(source=doc))
    a,b,z=[shape(doc,x) for x in [0,0.0,-0.0]]
    assert a==b==z and json.dumps(a)!=json.dumps(b)
    for transport in ('cli','mcp','psy'):
        for ix,source in enumerate((a,b,z)):
            name='-'.join((preset,transport,str(ix)))
            r=c.call('compile-'+name,'compile',dict(source=source),via=transport)
            v=material(r)
            dry=p.call('plugin.apply',base=p.rev,id=build.NAME,document=preset,
                source=v['id'],invocation=v['invocation'],dryRun=True)
            rows[name]=dict(**v,document=dry['details']['digest'])
    assert len({v['hash'] for v in rows.values()})==1,rows
    assert len({v['document'] for v in rows.values()})==1,rows
    assert len({v['digest'] for v in rows.values()})==1,rows
    assert len({json.dumps(v['products'],sort_keys=True) for v in rows.values()})==1
    assert all(v['hash']==base['report']['sourceSha256'] for v in rows.values())
    summary={k:len({v[k] for v in rows.values()}) for k in ('id','digest','hash','document','invocation')}
    assert summary==dict(id=3,digest=1,hash=1,document=1,invocation=3)
    for ix in range(3):
        assert rows[preset+'-cli-'+str(ix)]==rows[preset+'-mcp-'+str(ix)]
        assert rows[preset+'-psy-'+str(ix)]==rows[preset+'-cli-0']
    print(preset,summary,flush=True)
    return dict(observations=rows,distinct=summary)
def main(path):
    path.mkdir()
    p=build.guestbuild.Project(path);c=Check(p)
    result=dict(sdk=os.environ['PIN'],release=c.release,recipes={})
    for preset in ['guide','cycles','dialogue','attention']:
        result['recipes'][preset]=trial(p,c,preset)
        save(p,'transports',result)
    # Check no-op edits on an inline rig, and a distinct non-zero value.
    rig=json.loads((ROOT/'cook/guide.json').read_text())
    starter=c.call('baseline','create',dict(source=shape(rig,0.0)))
    check=starter['report']['sourceSha256']
    edits={}
    for key,value in [('zero',0),('float',0.0),('negative',-0.0),('meaningful',.001)]:
        r=c.call('edit-'+key,'edit',dict(source=shape(rig,0),expectedSha256=check,
            replace=[dict(path=['joints',0,'position',0],value=value)]))
        edits[key]=material(r)
    assert all((r['hash']==check)==(k!='meaningful') for k,r in edits.items())
    before=p.rev
    saved=c.commit('rig',starter)
    loaded=c.call('compiled-document','compile',docs={'source':'rig'},via='mcp')
    assert material(loaded)['hash']==check and before!=p.rev
    result.update(edits=edits,committed=dict(hash=check,digest=saved['digest'],read=material(loaded)),calls=len(c.results))
    save(p,'transports',result)
    print('done',len(c.results),check,flush=True)
if __name__=='__main__':main(Path(sys.argv[1]).resolve())
