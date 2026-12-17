"""Exercise agent diagnostics through script.run on an empty project."""
from api import *
from diagnostics import cases,control
from author.animation import validate,runtime_cost
from math import isclose
from copy import deepcopy


def measure(p):
    source=(ROOT/'author/tools.psy').read_text()
    def request(key,operation,**options):
        options.update(operation='animation.'+operation)
        reject=options.pop('reject',None)
        out=p.call('script.run',source=source,input=options,requestKey='diagnostics/'+key,
                   **({'reject':reject} if reject else {}))
        if not reject:return out['result']
    cases_by_name={}
    for name,frames,markers in cases():
        for f in frames:
            f['sourceTick']=f['tick']
            f['tick']+=1
        options=dict(required=['hip','wrist','foot'],loop=True,markers=markers,expected={'hit':12})
        report=request(name,'validate',frames=frames,actor='actor',clip=name,stage='solver',**options)
        expected=validate('actor',name,frames,**options)
        assert report['passed']==expected['passed']
        assert not report['missing'] and len(report['defects'])==len(expected['defects']),report
        for a,b in zip(report['defects'],expected['defects']):
            for field in ('check','ticks','channel','space','threshold','actor','clip'):
                assert a[field]==b[field],(name,a,b)
            assert isclose(a['measured'],b['measured'],abs_tol=1e-8),(name,a,b)
            detail=a['reproduce']
            assert detail['stage']=='solver' and detail['sourceTick']==detail['tick']-1
        cases_by_name[name]=report
    sample=control(True)[:12]
    for f in sample:
        f['sourceTick']=f['tick']
        f['tick']+=2
    paths=request('paths','trajectory',stage='base',frames=sample)
    assert all(p['stage']=='base' and p['ageTicks']==2 and p['driftM']==0 for p in paths['paths'])
    pose=request('pose','pose',frames=sample[2:4],stage='presented')
    assert pose['poses'][1]['points']==sample[3]['points']
    sample[2]['contacts']={}
    del sample[4]['points']['foot']
    del sample[7]['sourceTick']
    sample[8]['stage']='solver'
    del sample[9]
    drift=request('anchors','contacts',frames=sample,stage='presented')
    assert len(drift['missing'])==1 and drift['missing'][0]['observationTick']==6
    assert drift['samples'][7]['ageTicks'] is None
    windows=[(r['first'],r['last']) for r in drift['intervals']]
    assert windows==[(2,3),(5,5),(7,9),(10,10),(12,13)],windows
    assert max(r['maxDriftM'] for r in drift['intervals'])<.000001
    clip=deepcopy(sample)
    clip[3]['sourceTick']=8
    request('future','contacts',frames=clip,reject='sourceTick')
    clip=deepcopy(sample)
    clip[3]['supports']['deck']['rotation']=[1,1,1,1]
    request('quaternion','contacts',frames=clip,reject='unit quaternion')
    start=p.call('run.start',revision=p.rev,requestKey='live')
    run=start['run']
    tick=0
    try:
        tick=p.call('run.step',run=run,expectedTick=0,ticks=12,requestKey='advance')['tick']
        assert tick==12
        window=dict(run=run,center=6,radius=6)
        probe=p.call('run.profile',**window)
        wanted=runtime_cost(probe)
        live=request('live','profile',**window)
        assert live['digest']==probe['digest'] and live['tick']==probe['tick']
        assert live['metrics']['tick']['available'] and not live['gpu']['available']
        reduced={k:probe[k] for k in ('metrics','tick','digest','host','selection','build') if k in probe}
        check=request('receipt','profile',snapshot=reduced)
        for field,row in wanted['metrics'].items():
            assert row['available']==live['metrics'][field]['available']
            for key,value in row.items():
                assert check['metrics'][field].get(key)==value,(field,key,value)
        absent=request('empty','profile',snapshot={'metrics':{}})
        assert not any(r['available'] for r in absent['metrics'].values())
    finally:p.call('run.stop',run=run,expectedTick=tick,requestKey='stop')
    save(p,'agent-checks',dict(cases=cases_by_name,paths=paths,contacts=drift,runtime=live))
    print('Agent controls',len(cases_by_name),'windows',windows,'profile count',
        live['metrics']['tick']['count'],flush=True)



def moving(p):
    import voyage
    from author.animation import observation,contacts
    from ensemble import endpoint
    from math import dist
    profile,_=voyage.prepare(p)
    rows={'base':[],'solved':[],'final':[]}
    ticket='motion/'
    run=p.call('run.start',revision=p.rev,requestKey=ticket+'start')['run']
    tick=0
    try:
        for n in range(12,72):
            step=p.call('run.step',run=run,expectedTick=tick,ticks=n-tick,requestKey=ticket+str(n))
            tick=step['tick'];assert tick==n
            pilot=p.call('play.actors',id='pilot',run=run)['rows'][0]
            deck=p.call('play.actors',id='deck',run=run)['rows'][0]
            surface=dict(translation=endpoint(deck,[0,.12,0]),rotation=deck['rotation'])
            rail=dict(translation=endpoint(deck,[.39,1.235,.46]),rotation=deck['rotation'])
            touch={'soleL':'floor','soleR':'floor','palmL':'rim'}
            posture=pilot['extensions'][build.NAME]['Posture']
            assert all(posture['targets'][profile['effectors'][k]][3]>.999 for k in touch)
            for stage,records in rows.items():
                record=observation(pilot,profile,tick,stage=stage,joints=['hip'],
                        supports={'floor':surface,'rim':rail},contacts=touch)
                records.append(record)
        try:observation(pilot,profile,tick+1)
        except ValueError as error:assert 'Stale' in str(error)
        else:raise AssertionError('An old capture passed as current')
        source=(ROOT/'author/tools.psy').read_text()
        data={}
        for stage,records in rows.items():
            options=dict(operation='animation.contacts',actor='pilot',clip='pause',frames=records)
            result=p.call('script.run',source=source,input=options,requestKey=ticket+stage)['result']
            assert len(result['intervals'])==3 and not result['missing']
            by_joint={v['joint']:v for v in result['intervals']}
            for control in contacts(records):
                row=by_joint[control['joint']]
                assert row['first']==12 and row['last']==71 and len(row['samples'])==60
                for key in ('maxDriftM','clearanceM'):
                    assert isclose(row[key],control[key],abs_tol=1e-6)
            foot=max(by_joint[k]['maxDriftM'] for k in ('soleL','soleR'))
            hand=max(dist(f['points']['palmL'],f['supports']['rim']['translation']) for f in records)
            data[stage]=dict(foot=foot,hand=hand,report=result)
            print('Measured',stage,'sole drift',foot,'palm distance',hand,flush=True)
        save(p,'captured-motion',dict(build=step.get('build'),revision=p.rev,
                          digest=step['digest'],frames=rows,stages=data))
        assert data['final']['foot']<=.010 and data['final']['hand']<=.015
        assert data['base']['foot']>.010 and data['base']['hand']>.015
    finally:p.call('run.stop',run=run,expectedTick=tick,requestKey=ticket+'stop')

if __name__=='__main__':
    p=session()
    measure(p)
    moving(p)
