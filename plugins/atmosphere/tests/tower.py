"""Exercise all four public shapes and three tower recipes with one active release."""
from bank import authored
from browser import stage, install, observe, source, write
from document import bind, artifact, emit, arguments
from guestbuild import sandbox

def craft():
    data=authored()
    data['tracks']=[]
    data['strikes']=[]
    data['region']['active']=False
    data['configure']['effects']=1
    data['cloud'].update(shape=1,drift=[0,0,0],deformation=0)
    # Asset, seed, fixed bank, intensity, position and extents remain constant.
    for tick,shape in [(3,2),(5,3),(7,4),(9,1)]:
        data['tracks'].append(dict(section='cloud',start=tick,ticks=0,ease='cut',switchTick=tick,fields=dict(shape=shape)))
    return data

def blueprint():
    data=craft()
    for t,v in [
        (11,dict(shape=4,center=[0,8,0],extent=[44,104,42])),
        (13,dict(anvil=.79)),(15,dict(erosion=.63,softness=.135,density=.111)),
        (17,dict(center=[0,36,0],extent=[105,48,66],anvil=.23,erosion=.42,softness=.22,density=.09)),
        (19,dict(center=[0,8,0],extent=[44,104,42],anvil=.79)),
        # Translate, resize, change opacity, then reverse in the same order.
        # Extent now affects the metric scale of the turbulence volume.
        (21,dict(center=[14,8,0])),(23,dict(extent=[44,43,42])),
        (25,dict(density=.16)),(27,dict(density=.09)),
        (29,dict(extent=[44,104,42])),(31,dict(center=[0,8,0])),
        (33,dict(deformation=.38))]:
        data['tracks'].append(dict(section='cloud',start=t,ticks=0,ease='cut',switchTick=t,fields=v))
    return data
if __name__=='__main__':
    root=arguments()
    with sandbox() as p:
        preset=blueprint()
        rev=install(p,stage(p,preset))
        n='atmosphere'
        release=p.call('plugin.tools',id=n,method='create')['rows'][0]['sha256']
        patch={k:preset[k] for k in ['tracks','strikes','cloud','region','configure']}
        rev,doc=bind(p,n,rev,release,'weather','tower',dict(preset='harbour',patch=patch))
        assert preset==doc['value']
        ticks=list(range(2,35,2))
        views=[]
        receipts=[]
        for batch in (ticks[:10], ticks[10:]):
            request=p.call('plugin.cook',id=n,method='frames',sha256=release,
                       files=[dict(id='source',document='tower')],args=dict(ticks=batch),
                       requestKey='frames'+str(batch[0]))
            rows=artifact(p,request['files']['frames'])['rows']
            assert len(rows)==len(batch)
            views.extend(rows)
            receipts.append(request['cost'])
        assert [r['frame']['cloud']['shape'] for r in views]==[1,2,3,4,1]+[4]*12
        rev=source(p,rev,doc['value'],True)
        run,obs=observe(p,rev,'tower',ticks)
        emit(root,preset,p,rev,obs,'tower')
        out=root/'tower'
        evidence=dict(release=release,document=doc['digest'],frames=[r['frame']['cloud'] for r in views],
                      source='harbour',sessionRevision=rev,cost=receipts[0],batches=receipts)
        write(out/'recipe.json',evidence)
