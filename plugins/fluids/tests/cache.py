"""Spatial cache validator and a camera-independent visual playback proof."""
import base64,struct,copy,argparse,subprocess
from lab import *

def same_installation(source,author):
    lock=author['lock']
    if source.get('version')!=lock['version'] or source.get('release')!=lock['sha256']:
        raise ValueError('Stale package release')
def cache_record(folder):
    cache=read(folder/'spatial.json')
    author=read(folder/'author.json')
    a=cache['source']
    same_installation(a,author)
    fresh=release()
    for field in ('sdk','guest','manifest'):
        if a[field]!=fresh[field] or a[field]!=author[field]:
            raise ValueError('Stale solver '+field)
    record=read(folder/'recording.json')
    if record['digest']!=a['inputs']or record['seed']!=a['seed']:
        raise ValueError('Stale input take')
    base=Path(author['export'])/('app-'+author['build'])
    if digest(base/'orders.psbc')!=a['script']or digest(base/'world.json')!=a['world']:
        raise ValueError('Stale scene or director')
    return cache,author

def select(cache,author,tick):
    if cache['version']!=1 or cache['format']!='outer.fluids.spatial':
        raise ValueError('Unknown spatial record')
    a=cache['source']
    same_installation(a,author)
    if a['guest']!=author['guest']or a['build']!=author['build']:
        raise ValueError('Stale solver or scene')
    entry=next((r for r in cache['frames'] if r['tick']==tick),None)
    if not entry:raise ValueError('Frame outside cache')
    raw=base64.b64decode(entry['data'],validate=True)
    if len(raw)!=27136 or guestbuild.sha(raw)!=entry['sha256']:
        raise ValueError('Corrupt spatial record')
    points=list(struct.iter_unpack('<4f',raw))
    layers=[]
    for n,region in enumerate(author['plan']['regions']):
        b=n*848
        if points[b][0]!=region['region'] or points[b][3]!=tick:
            raise ValueError('Mismatched ID or tick')
        layers.append(dict(region=region['region'],cells=points[b:b+16+2*region['cells']],
            beads=points[b+656:b+656+2*region.get('particles',int(points[b+3][3]))]))
    return layers

def cache_cmd(layer):
    rows=layer['cells']+[[0]*4]*(656-len(layer['cells']))+layer['beads']+[[0]*4]*(192-len(layer['beads']))
    return dict(region=layer['region'],**{k:rows[i*212:(i+1)*212]for i,k in enumerate(('first','second','third','fourth'))})

def unavailable(cache,author,tick):
    changed=copy.deepcopy(cache)
    for label in ('version','release'):
        stale=copy.deepcopy(cache)
        stale['source'][label]='superseded'
        try:select(stale,author,tick)
        except ValueError as e:assert str(e)=='Stale package release'
        else:raise AssertionError('Accepted a superseded '+label)
    changed['source']['guest']='00'*32
    try:select(changed,author,tick)
    except ValueError as e:return str(e)
    raise AssertionError('Stale cache accepted')

def verify(cache,author,tick):
    slots=select(cache,author,tick)
    stale=unavailable(cache,author,tick)
    defs=[dict(c['args'],mode=1,required=0)for c in author['plan']['calls']if c['method']=='create']
    materials=[c['args']for c in author['plan']['calls']if c['method']=='material']
    with guestbuild.sandbox()as p:
        rev=open_package(p)
        commands=[call('create',**args)for args in defs]+[call('material',**args)for args in materials]
        commands+=[call('cacheFrame',**cache_cmd(slot))for slot in slots]
        commands.extend(call('inspect',3,region=slot['region'])for slot in slots)
        commands.extend(call('sample',3,region=slot['region'])for slot in slots)
        result=p.call('plugin.run',id='fluids',case=dict(ticks=3,calls=commands))['report']
        rows=[r['result']for r in result['methods']]
        for row in rows[:3*len(slots)]:assert row['accepted'],row
        for row in rows[3*len(slots):4*len(slots)]:assert row['cached'] and row['cacheTick']==tick and row['channels']==0
        for row in rows[-len(slots):]:assert row['available']==0
        key=slots[0]['region']
        failed=p.call('plugin.run',id='fluids',case=dict(ticks=2,calls=[
           call('create',**dict(defs[0],mode=3)),call('cacheFrame',**cache_cmd(slots[0]))]))['report']
        block=failed['methods'][1]['result']
        assert not block['accepted'] and block['code']==5
        code=(RECIPES/'cache.psy').read_text()+'\nconst loading='+json.dumps(
          [defs,materials,slots],separators=(',',':'))+'''\nreturn {step(f){
           const clock=f.tick, s=f.state,m=f.extension("fluids").methods
           const [defs,materials,slots]=loading
           if(clock===1){
             for(const [i,x] of defs.entries())m.create("create"+i,x)
             for(const [i,x] of materials.entries())m.material("mat"+i,x)
             advanceCache(f,slots)
           }
           if(clock===2)s.ack=f.results.view0
           s.status=m.inspect({region:slots[0].region})
           return {state:s}
         }}'''
        ops=[dict(op='game.set',field='play.sdk',value={'version':1}),dict(op='game.set',field='play.state',value={'cache':True}),
             dict(op='script.set',id='game',source=code)]
        rev=p.call('scene.patch',base=rev,ops=ops,requestKey='cache')['revision']
        r=run(p,rev)
        s,digest0=advance(p,r,0,3,'cache')
        assert s['ack']['accepted']and s['status']['cacheTick']==tick,s
        return dict(tick=tick,staleRejection=stale,authorityRejection=block,status=s['status'],
            layers=len(slots),simDigest=digest0,postFuel=result['hooks'][-1]['postPhysics']['fuel'],
            imports=[r['cost']for r in result['methods']if r['method']=='cacheFrame'])

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    parser.add_argument('--tick',type=int)
    args=parser.parse_args()
    folder=args.folder.resolve()
    subprocess.run(['node',HERE/'bake.mjs',folder],check=True,timeout=300)
    cache,author=cache_record(folder)
    tick=args.tick or cache['frames'][len(cache['frames'])//2]['tick']
    result=verify(cache,author,tick)
    save(folder/'playback.json',result)
    print('PASS spatial playback',tick,result['layers'],'layers')
