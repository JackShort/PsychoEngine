"""Quantified probes of the installed Wasm with a real prepared model index."""
from math import dist, sqrt, isfinite
from statistics import mean


def probes(p, name, index):
    bank, names = index['bank'], index['clips']
    packed = bank['first'] + bank['middle'] + bank['last']
    assert bank['count'] == 96
    def case(ticks=1, n=1, inputs=None, calls=None):
        performer = dict(bank='database', velocity=[0, 1.25])
        performer.update(inputs or {})
        actors = [dict(id='database', components=dict(MotionBank=bank))]
        actors.extend(dict(id='h'+str(i), components=dict(Performer=performer)) for i in range(n))
        return dict(entities=actors, seed=46273, ticks=ticks, calls=calls or [])

    def trial(**kw):
        result = p.call('plugin.run', id=name, case=case(**kw))['report']
        row = result['entities']['h0']['components']['Performer']
        assert row['status'] == 0 and all(map(isfinite, row['costs']))
        return row, result

    def inspect(tick):
        return dict(tick=tick, method='inspect', args=dict(actor='h0'))

    def steer(tick, velocity):
        return dict(tick=tick, method='steer', args=dict(actor='h0', velocity=velocity,
                    facing=[0, 1], style=0, holdFeet=0))

    # Four landmarks in metres. This comparison is of the selected database
    # phases immediately before and after the change, before artist rig/IK.
    def rms(a, b):
        return sqrt(mean(dist(packed[8*a+j][:3], packed[8*b+j][:3])**2
                         for j in [3, 4, 6, 7]))

    comparisons = {}
    for label, weight in [('trajectoryOnly', 0), ('matching', 1)]:
        trials = []
        for tick in range(3, 67, 4):
            s, result = trial(ticks=tick,inputs=dict(weights=[1,weight,weight,1]),
                              calls=[inspect(tick),steer(tick,[0,2.9])])
            prior = result['methods'][0]['result']
            assert names[prior['clip']] == 'stride' and names[s['clip']] == 'dash'
            assert s['transition'] and s['searched'] == 96
            trials.append(dict(tick=tick, before=prior['sample'], after=s['sample'],
                maskChanged=prior['contacts']!=s['contacts'], rmsM=rms(prior['sample'],s['sample']),
                wristTargetStepM=mean(s['inertia'][::2]), wristFilteredStepM=mean(s['inertia'][1::2]),
                costs=s['costs']))
        comparisons[label] = dict(trials=trials, distinctPhases=len({t['after'] for t in trials}),
            changedSupports=sum(t['maskChanged'] for t in trials),
            **{k:mean(t[k] for t in trials) for k in ['rmsM','wristTargetStepM','wristFilteredStepM']})
    full, control = comparisons['matching'], comparisons['trajectoryOnly']
    assert full['rmsM'] < .8 * control['rmsM'] and full['changedSupports'] < control['changedSupports']
    assert full['wristFilteredStepM'] < .4*full['wristTargetStepM'] and full['distinctPhases'] >= 5

    decisions = {}
    for label, request in [
        ('holdLeft',dict(holdFeet=1)), ('holdRight',dict(holdFeet=2)),
        ('noContactWeight',dict(holdFeet=2,weights=[1,1,0,1])),
        ('energetic',dict(style=1)), ('noStyleWeight',dict(style=1,weights=[1,1,1,0])),
        ('turn',dict(facing=[.644,.765])), ('airborne',dict(grounded=False)),
        ('curveForecast',dict(manualPath=True,path=[[.04,.25],[.18,.5],[.65,.82]])),
        ('automaticForecast',dict(manualPath=False,path=[[.04,.25],[.18,.5],[.65,.82]]))]:
        s,_=trial(inputs=request)
        decisions[label] = dict(clip=names[s['clip']],mask=s['contacts'],row=s['sample'],cost=s['costs'])
    assert decisions['holdLeft']['mask']==1 and decisions['holdRight']['mask']==2
    assert decisions['noContactWeight']['mask']==1 and decisions['airborne']['mask']==0
    assert decisions['energetic']['clip']=='spring' and decisions['noStyleWeight']['clip']=='stride'
    assert decisions['turn']['clip']==decisions['curveForecast']['clip']=='veer'
    assert decisions['automaticForecast']['clip']=='stride'

    # Pure, time-addressable articulation. The second vowel begins influencing
    # rounding before its centre. A closure can seal lips over a concurrent vowel.
    line = [[.20,.15,1,1],[.36,.14,3,1],[.52,.1,5,1]] + [[0,0,0,0]]*5
    samples = [.02,.20,.28,.36,.52,.80]
    calls = [dict(tick=1,method='articulate',args=dict(seconds=t,speech=line)) for t in samples]
    _, observed = trial(calls=calls)
    windows = [v['result'] for v in observed['methods']]
    assert windows[0]['active']==windows[-1]['active']==0
    assert windows[2]['active']==2 and min(windows[2]['mouth'][:2])>.20
    assert windows[4]['mouth']==[0,0,0,1]

    # A second invocation uses a second isolated stage and must reproduce every
    # output, including the two eyes' staggered lid curves.
    blinking = dict(ticks=182,calls=[inspect(t) for t in range(2,183,2)],
                    inputs=dict(gaze=[.92,.05,1],velocity=[0,0]))
    _, a=trial(**blinking)
    _, b=trial(**blinking)
    assert a==b
    lids=[r['result']['eyes'][:2] for r in a['methods']]
    assert max(x for x,y in lids)>.84 and min(y for x,y in lids)==0
    assert any(abs(x-y)>.04 for x,y in lids)
    assert a['methods'][-1]['result']['focus'][0]>.6
    reset=dict(tick=13,method='reset',args=dict(actor='h0'))
    s,_=trial(ticks=13,calls=[steer(8,[0,2.9]),reset])
    assert s['switches']==0 and s['transition'] and s['seconds']<s['period']

    # A change of heading can trigger immediate rematching at constant speed.
    turn=steer(2,[0,1.25])
    turn['args']['facing']=[.644,.765]
    s,_=trial(ticks=2,inputs=dict(interval=24),calls=[turn])
    assert s['searched']==96 and names[s['clip']]=='veer' and s['transition']
    # Reject the whole over-capacity stage, without silently dropping actor 17.
    before=p.call('session.attach')['revision']
    p.call('plugin.run',id=name,case=case(n=17),reject='guest step returned status 2')
    assert p.call('session.attach')['revision']==before
    busy = dict(interval=1, speech=[[.19,.6,1,.2]]*8)
    _, stress = trial(ticks=8,n=8,inputs=busy,
                       calls=[steer(3,[0,2.9]),steer(5,[0,1.25]),steer(7,[0,0])])
    peak = max((h['prePhysics'] for h in stress['hooks']),key=lambda row:row['fuel'])
    assert peak["iterated"]>=8 and peak["fuel"]<1500000, peak
    _, single = trial(ticks=63, calls=[steer(30,[0,2.9])])
    costs=[h['prePhysics']['fuel'] for h in single['hooks']]
    return dict(comparison=comparisons,decisions=decisions,articulation=windows,
                repeatDigest=a['stateDigest'],automaticBlinkSamples=len(lids),
                peakEightActors=peak,peakOneActor=max(costs),meanOneActor=mean(costs))
