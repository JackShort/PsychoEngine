"""Use a committed run to test orthographic projection, tiles, picking and live inspection."""
import argparse, copy, json, sys, uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

def test(folder,browser):
    info=json.loads((folder/'author.json').read_text())
    client=Client(root/'target/release/engine', folder/'state')
    client.session=info['session']
    change=lambda op,**kwargs:client(op,requestKey=str(uuid.uuid4()),**kwargs)
    run=change("run.start",seat=0,build=info["build"])["run"]
    try:
        change("run.input",run=run,expectedTick=0,command=dict(action="input",id="travel",input={"moveX":1}))
        step=change("run.step",run=run,expectedTick=0,ticks=24)
        def sample(**kwargs):
            return client("ui.test",run=run,model=dict(phase="playing"),viewport=dict(size=[960,576]),**kwargs)
        shot=sample(inputs=[dict(type="pointerdown",x=624,y=192)])
        assert shot['sample']['tick']==24 and shot['sample']['digest']==step['digest']
        assert shot['plane']['center']==[1,0],shot['plane']
        assert shot['plane']['sprites'][0]['at']==[624,192]
        assert shot['plane']['sprites'][2]['source']==[192,0,64,64]
        point=shot['commands'][-1]['event']['position']
        assert max(abs(a-b) for a,b in zip(point,[4,2,0]))<.0001,point
        half=sample(alpha=.5)
        assert half['plane']['sprites'][0]['at']==[625,192],half['plane']
        assert half['sample']['digest']==step['digest']
        source=client('ui.read')['source']
        alternate=copy.deepcopy(source)
        alternate['plane']['axis']='xz'
        top=sample(source=alternate,inputs=[dict(type="pointerdown",x=624,y=192)])
        assert top['plane']['sprites'][0]['at']==[624,288],top['plane']
        at=top['commands'][-1]['event']['position']
        assert max(abs(a-b) for a,b in zip(at,[4,0,-2]))<.0001,at
        pure=sample(source=dict(source,plane={}))
        assert pure['plane']['visible']==0 and pure['plane']['tiles']==0
        for what,mutate in [
            ('index',lambda p:p['tiles'][0]['cells'].__setitem__(0,8)),
            ('strip',lambda p:p['sprites']['marker'].update(frames=5)),
            ('id',lambda p:p.update(follow="nothing")),
            ('size',lambda p:p.update(height=0)),
            ('grid',lambda p:p['tiles'][0].update(columns=0))]:
            invalid=copy.deepcopy(source)
            mutate(invalid['plane'])
            try:
                sample(source=invalid)
                raise AssertionError("invalid "+what+" accepted")
            except RuntimeError as error:
                assert 'ui.test failed' in str(error) and 'panic' not in str(error),str(error)
        assert client("ui.read")["revision"]==info["revision"]
        assert sample()['sample']==shot['sample']
        out=dict(build=info['build'],run=run,point=point,topPoint=at,headless=shot['plane'],half=half['plane'])
        print('Native',step['digest'],point,at,flush=True)
    finally:
        change('run.stop',run=run,expectedTick=24)
    if browser:
        instance=change('runtime.open',build=info['build'],width=960,height=576,controls=True)['instance']
        try:
            link=change('runtime.attach',instance=instance,access='control')['attachment']
            change("runtime.input",attachment=link,actions=[dict(type="click",node="begin"),dict(type="wait",ms=850)])
            capture=change("runtime.capture",attachment=link,parts=["renderer","gameplay","passes","lights","memory","camera","ui"])
            assert capture['renderer']['mode']=='planar' and capture['renderer']['frame']==capture['stamp']['gpuFrame']
            assert capture['camera']['projection']=='orthographic' and capture['passes']['names']==['spritesAndInterface']
            assert capture['lights']['unavailable'] and capture['memory']['gpuEstimate']<20000000
            assert capture['gameplay']['tick']>0
            print('Live projection',capture['stamp']['tick'],capture['passes'],flush=True)
            out['live']=capture
        finally:
            change('runtime.close',instance=instance)
    (folder/'registration.json').write_text(json.dumps(out,indent=2))

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument('folder',type=Path)
    parser.add_argument('--browser',action='store_true')
    args=parser.parse_args()
    test(args.folder.resolve(),args.browser)
