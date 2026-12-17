"""Transfer an SDK package between independent project sessions and validate each release."""
from pathlib import Path
import argparse, copy, json, sys, uuid, tempfile
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

def test(out,engine,browser):
    kits=root/'kits'/'cadence'
    get=lambda name:json.loads((kits/(name+'.json')).read_text())
    c=Client(engine,out/'controller')
    put=lambda op,**args:c(op,requestKey=str(uuid.uuid4()),**args)
    head=lambda:c('session.attach')['revision']
    def new(name):
        c.session=None
        path=str(out/name)
        put('project.create',path=path,id=name)
        c.session=put('session.open',project=path,branch='main')['session']
    def reject(part,op,**args):
        before=head()
        try:
            (c if op=='kit.generate' else put)(op,**args)
            raise AssertionError("accepted "+part)
        except RuntimeError as failure:
            assert part.lower() in str(failure).lower(),str(failure)
        assert before==head()
    def apply(name):
        return put("kit.apply",base=head(),manifest=get(name))
    new("kit-author")
    reject("missing required kit","kit.apply",base=head(),manifest=get("1.0.0"))
    apply("rhythm")
    apply("1.0.0")
    bundle=c("kit.bundle",id="cadence")
    assert len(bundle["dependencies"])==1
    # A consumer may have project-owned scripts, independent of the author.
    new("clash")
    put("scene.patch",base=head(),ops=[dict(op="script.set",id="cadence.signal",source="return {}")])
    reject("would overwrite","kit.apply",base=head(),**bundle)
    assert not c('kit.list')['kits']
    new("receiving")
    bad=copy.deepcopy(bundle)
    bad["dependencies"][0]["manifest"]["version"]="1.0.2"
    reject("different digest","kit.apply",base=head(),**bad)
    trial=put('kit.apply',base=head(),dryRun=True,**bundle)
    assert not c('kit.list')['kits']
    receipt=put('kit.apply',base=head(),**bundle)
    assert receipt["details"]==trial["details"]
    assert c('kit.bundle',id="cadence")==bundle
    reject("missing required kit","kit.remove",base=head(),id="rhythm")
    before=head()
    reject("params","kit.generate",id="cadence",generator="line",params={"count":0})
    proposal=c("kit.generate",id="cadence",generator="line")
    assert not proposal['committed'] and proposal['base']==head()==before
    result=put("script.run",source="""
      const p=await call("kit.generate",{id:"cadence",generator:"line",params:{count:3}})
      if(p.committed||p.digest!==ctx.input.expected)throw new Error("different recipe")
      return await call("scene.patch",{base:p.base,ops:p.ops,requestKey:ctx.task+"/use"})
    """,input=dict(expected=proposal["digest"]))["result"]
    assert result['revision']==head()
    put('scene.patch',base=head(),ops=[dict(op='set',entity='signal-0',component='Visual',field='color',value='#EE88AA')])
    reject('owned declaration','scene.patch',base=head(),ops=[dict(op='script.set',id='cadence.signal',source='return {}')])
    def rows():
        return sorted(c('scene.query',tag='cadence')['rows'],key=lambda r:r['id'])
    def verify(label):
        rev=head()
        put('workspace.sync',base=rev)
        job=put('build.create',revision=rev)
        ready=c('job.wait',job=job["id"],timeoutMs=60000)
        assert ready['state']=='succeeded',ready
        build=ready['build']
        export=put('export.web',build=build,path='dist/'+label)
        evidence=[]
        for mode in (['native','browser'] if browser else ['native']):
            verdict=put('route.play',build=build,route="cadence.smoke",runner=mode)
            assert verdict['verdict']=='pass',verdict
            evidence.append(dict(mode=mode,evidence=verdict["evidence"],checks=verdict.get("checks")))
        print(label,build,evidence,flush=True)
        return dict(build=build,revision=rev,export=export["path"],routes=evidence)
    assert len(rows())==3
    print('Pinned bundle, read-only generation, invalid edit and two project isolation checks passed',flush=True)
    original=verify("one")
    bad=get("2.0.0")
    del bad["migrations"]
    reject("explicit migrations","kit.apply",base=head(),manifest=bad)
    upgrade=apply("2.0.0")
    assert upgrade["details"]["migrated"]>=3
    assert rows()[0]['components']['Visual']['color']=='#EE88AA'
    assert rows()[1]['components']['Visual']['color']=='#1FDAAB',rows()[1]
    for r in rows():
        assert r['components']['Driver']['components']['cadence.Clock']==dict(elapsed=0)
    second=verify("two")
    put("revision.revert",base=head(),revision=upgrade['revision'])
    assert rows()[1]['components']['Visual']['color']=='#749FE6'
    assert rows()[1]['components']['Driver']['components']['cadence.Clock']==dict(ticks=0)
    rollback=verify("rollback")
    assert original["build"]==rollback["build"]!=second["build"]
    (out/"report.json").write_text(json.dumps(dict(bundle=bundle['digest'],recipe=proposal['digest'],session=c.session,stages=[original,second,rollback]),indent=2))
    print("Verified",out)

if __name__=='__main__':
    p=argparse.ArgumentParser()
    p.add_argument('--engine',type=Path,default=root/'target/release/engine')
    p.add_argument('--browser',action='store_true')
    p.add_argument('--out',type=Path)
    opt=p.parse_args()
    out=opt.out or Path(tempfile.mkdtemp(dir=root/'target',prefix='kit-'))
    out.mkdir(exist_ok=True,parents=True)
    test(out.resolve(),opt.engine.resolve(),opt.browser)
