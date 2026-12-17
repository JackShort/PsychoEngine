"""Test fitted and centimetre rigs on level, tilted and translating supports."""
from copy import deepcopy
from math import cos, sin, dist
from api import ROOT
from author.profiles import profile
from author.bake import bake
from author.contact_bake import footprint, bake_contacts


def fixture(slope, scale):
    def turn(a):
        return [0., 0., sin(a*.5), cos(a*.5)]
    def world(x, y, h):
        return [x*cos(slope)-(h+y)*sin(slope), x*sin(slope)+(h+y)*cos(slope), 0.]
    def frame(t, angle, h):
        reach = cos(angle)
        q = [turn(slope), turn(slope+angle), turn(slope-angle), turn(slope)]
        p = [world(0, reach+.1, h), world(0, reach, h), world(sin(angle)*.5, .5*reach, h), world(0, 0, h)]
        return dict(tick=t, positions=p, rotations=q, morphs=[(t-11)/2,.2])
    rows = [frame(11,.35,0), frame(12,.18,.08), frame(13,.35,.14)]
    names = ['base', 'link', 'bend', 'shoe']
    joints = [dict(name=name, parent=names[i-1] if i else None,
                   position=[v/scale for v in rows[0]['positions'][i]]) for i,name in enumerate(names)]
    rig = profile('wand', joints, scale=scale, chains=[
        dict(id='tip', kind='support', nodes=names[1:], bend=[1.,0.,0.])])
    points = footprint(rig, rows[0], 'tip', [world(x,0,0) for x in (-.08,.08)])
    assert all(dist(p,[x,0,0]) < 1e-12 for p,x in zip(points,(-.08,.08)))
    planes = [[-sin(slope),cos(slope),0.,-h] for h in (0.,.08,.14)]
    return rig, rows, dict(tip=dict(points=points,planes=planes))


def check(slope, scale):
    p,frames,surfaces = fixture(slope,scale)
    src = deepcopy((p,frames,surfaces))
    opts = dict(name='press',face='plate',markers=[dict(tick=12,id='cue')])
    original,base = bake(p,frames,**opts)
    def trial(**kw):
        return bake_contacts(p,frames,supports=surfaces,**kw,**opts)
    settings,receipt = trial()
    info = receipt['supports']['tip']
    assert info['predictedBefore']['minimumM'] < -.003
    assert info['predictedAfter']['belowTolerance'] == 0
    assert not info['unresolved'] and receipt['supplementalKeys'] > 0
    assert receipt['keys'] == base['keys'] + receipt['supplementalKeys']
    assert max(e['lengthErrorM'] for e in info['events']) < 1e-12
    assert receipt['baseSHA256'] == base['sha256'] and receipt['sha256'] != receipt['baseSHA256']
    assert settings['markers'] == original['markers']
    for prior,after in zip(original['animations'][0]['channels'],settings['animations'][0]['channels']):
        if prior['path'] != 'rotation' or prior['node']=='base':
            assert prior==after
        else:
            assert all(b>a for a,b in zip(after['times'],after['times'][1:]))
            assert all(v==after['values'][after['times'].index(t)] for t,v in zip(prior['times'],prior['values']))
    assert trial()==(settings,receipt)
    assert src==(p,frames,surfaces)
    _,shallow = trial(depth=1)
    assert shallow['supports']['tip']['predictedAfter']['belowTolerance']>0
    unchanged,blocked = trial(max_shift=.0001)
    assert unchanged==original and blocked['supplementalKeys']==0
    assert all(e['status']=='correctionLimit' for e in blocked['supports']['tip']['unresolved'])
    assert blocked['supports']['tip']['predictedAfter']['belowTolerance']>0
    # An exact linear control should acquire no new keys.
    _,straight,_ = fixture(slope,scale)
    straight[1] = deepcopy(straight[0])
    straight[1]['tick'] = 12
    offset = [v*.08 for v in surfaces['tip']['planes'][0][:3]]
    for pos in straight[1]['positions']:
        pos[:] = [v+w for v,w in zip(pos,offset)]
    _,static = bake_contacts(p,straight,supports=surfaces,**opts)
    assert static['supplementalKeys']==0
    assert static['supports']['tip']['predictedAfter']['belowTolerance']==0
    print('support',slope,scale,'added',receipt['supplementalKeys'],'minima mm',
          info['predictedBefore']['minimumM']*1000,info['predictedAfter']['minimumM']*1000)


def rejects():
    p,f,s = fixture(.2,1.)
    def refuse(message,**opts):
        try:
            bake_contacts(p,f,name='press',supports=s,**opts)
        except ValueError as err:
            assert message in str(err),str(err)
            return
        raise AssertionError(message)
    refuse('key budget',budget=0)
    refuse('finite and positive',max_shift=-1)
    refuse('finite and positive',tolerance=float('nan'))
    refuse('levels',depth=0)
    s['tip']['planes'][1] = [0,-1,0,0]
    refuse('right angle')
    s['tip']['planes'].pop()
    refuse('plane per frame')
    s['tip']['points'] = []
    refuse('points')
    s['unknown'] = s.pop('tip')
    refuse('unknown effector')


if __name__ == '__main__':
    for slope,scale in ((0.,1.),(.38,.01),(-.49,2.)):
        check(slope,scale)
    rejects()
    print('contact baker checks passed')
