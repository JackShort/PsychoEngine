"""Check dry-run diagnostics and remapped wrists against cooked samples."""
from math import dist
from api import *
from fixture import character
from author.animation import retarget,pose

def verify(p):
    first=character()
    second=json.loads(json.dumps(first).replace('wrist.L','grasp.L'))
    second['id']='receiver'
    for obj in [first,second]:
        p.rev=p.call('models.prepare',base=p.rev,requestKey='cook-'+obj['id'],**obj)['revision']
    mapping={j['name']:j['name'] for j in first['settings']['rig']['joints']}
    mapping['wrist.L']='grasp.L'
    original=p.rev
    rejected=retarget(p,'body','receiver',dict(nose='grasp.L'),['missing'],id='derived')
    assert rejected['unsupported'] and rejected['missing']==['missing']
    options=dict(mapping=mapping,clips=['stride'],id='derived')
    preview=retarget(p,'body','receiver',**options)
    assert preview['endpoints']['wrist.L']<.001
    assert preview['preview']['clips'][0]['name']=='remap-stride'
    assert not preview['preview']['unmatched']
    assert p.call('session.attach')['revision']==original
    commit=retarget(p,'body','receiver',commit=True,**options)
    assert commit['committed'] and p.rev!=original
    errors=[]
    for n in (0,10,18,22,31,46,55):
        def read(id,name,clip):
            rows=pose(p,id,clip,n/60,table='nodes')['rows']
            return next(x['position'] for x in rows if x['name']==name)
        a=read('body','wrist.L','stride')
        b=read('derived','grasp.L','remap-stride')
        errors.append(dict(tick=n,wristM=dist(a,b)))
    save(p,'retarget',dict(preview=preview,refused=rejected,errors=errors))
    peak=max(x['wristM'] for x in errors)
    print('retargeted wrist peak',peak)
    assert peak<.002

if __name__=='__main__':verify(session())
