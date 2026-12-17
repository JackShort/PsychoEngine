"""Compact observed SDK data into an independently checkable JSON report."""
from pathlib import Path
import hashlib,statistics,argparse,json

def load(root,key):
    return json.loads((root/(key+'.json')).read_text())

def report(path,deck=None,crowd=None,legacy=None,carry=None,mapping=None,physical=None,roster=None,attention=None,comparison=None,scheduled=None):
    root=Path(path)
    deck=Path(deck or root/'deck')
    crowd=Path(crowd or root/'crowd')
    legacy=Path(legacy or root/'legacy')
    motion=root/'cases'/'selection'
    actors=root/'actors'
    carry=Path(carry or actors/'carry')
    mapping=load(Path(mapping or root/'cases'/'mapping'),'retarget')
    receipt=load(root,'qualification')
    for group,folder in [('deck',deck),('crowd',crowd),('legacy',legacy)]:
        parent=folder.parent
        if (parent/'qualification.json').exists():
            extra=load(parent,'qualification')
            assert all(extra[k]==receipt[k] for k in ('wasmSha256','wasmBytes','pin'))
            assert extra['groups'][group]['status']=='passed' and extra['webgpu']
            receipt['groups'][group]=extra['groups'][group]
            receipt['webgpu']=True
    module=Path(__file__).resolve().parents[1]/'lib'/'character-animation.wasm'
    assert hashlib.sha256(module.read_bytes()).hexdigest()==receipt['wasmSha256']
    assert all(receipt['groups'][g]['status']=='passed' for g in ('cases','actors','speech','deck','crowd','legacy'))
    assert receipt['webgpu']
    scheduled_run=None
    if scheduled:
        scheduled_run=json.loads(Path(scheduled).read_text())
        assert scheduled_run['guest']==receipt['wasmSha256']
        assert scheduled_run.get('sdk',receipt['pin']['sha256'])==receipt['pin']['sha256']
        assert scheduled_run['population']==240
        assert set(scheduled_run['profiles'])=={'standard','compact'}
        for check in scheduled_run['profiles'].values():
            assert check['markers']==240*check['frames'] and check['maxJointM']<.001
    passive=None
    if roster:
        passive=json.loads(Path(roster).read_text())
        # A separate older comparison must be explicitly linked by the scheduler.
        expected=scheduled_run['reference'] if scheduled_run else receipt['wasmSha256']
        assert passive['guest']==expected
        assert passive.get('sdk',receipt['pin']['sha256'])==receipt['pin']['sha256']
        assert passive['controllerCount']==240 and passive['originalRestored']
        assert set(passive['profiles'])=={'standard','compact'}
        if comparison:
            controls=json.loads(Path(comparison).read_text())
            assert controls['pin']==receipt['pin']['sha256']
            passive['costs']=controls['variants']
    budget=root/'cases'/'budget'/'budget.json'
    plan=json.loads(budget.read_text()) if budget.exists() else None
    if plan:
        assert len(plan['entering'])==len(plan['leaving']) and all(
            abs(a+b-1)<.00001 for a,b in zip(plan['entering'],plan['leaving']))
    moving=load(Path(attention or root/'cases'/'attention'),'attention')
    section=load(motion,'posture')
    metrics=load(motion,'coverage')
    contact=section['deck']
    probe=load(actors,'company/company')['24']
    frames=load(deck,'matched-poses')
    clips=load(deck,'bake')
    clearance=load(deck,'clearance')
    clock=load(root,'speech/clock/voice-cursor')
    speech=load(root,'speech/levels/dialogue')
    baked=load(deck,'voice-after-removal')['frames']['1801']
    rider=load(actors,'ride/ride')['92']
    note=load(crowd,'correction-fleet')
    original=load(legacy,'proof')
    assert original['baseline']['runtime']==original['restored']['runtime']
    restored=original['baseline']['checks']==original['restored']['checks']
    profile={}
    for name in ['standard','compact']:
        captures=load(crowd,name+'/fleet')
        gpu=sorted(t['gpuMs'] for r in captures for t in r['profile']['samples'])
        phase=[r['simulationMsPerTick'] for r in captures if r.get('simulationMsPerTick') is not None]
        profile[name]=dict(verified=len(captures),gpuSamples=len(gpu),gpuMedianMs=statistics.median(gpu) if gpu else None,
            gpuP95Ms=gpu[int(.95*len(gpu))] if gpu else None,advanceMsPerTick=statistics.median(phase),
            guards=min(r['guards'] for r in captures),mounts=min(r['mounts'] for r in captures),
            submitted=[min(r['submitted'] for r in captures),max(r['submitted'] for r in captures)])
        target=crowd/('profile-'+name+'.json')
        if target.exists():
            observed=json.loads(target.read_text())
            profile[name]['release']={k:observed[k] for k in ('verdict','evidence','checks','viewport')}
    films={}
    for fps in [24,60]:
        item=load(deck,'film-'+str(fps))
        mix=item['verification']['audio']['master']
        films[fps]=dict(plan=item['plan'],audioFrames=mix['samples'],clipped=mix['clipped'],
              state=item['sample']['stateHash'],events=item['sample']['eventHash'])
        for fmt in ('webm','mp4'):
            path=deck/f'delivery-{fps}-{fmt}.json'
            if not path.is_file():continue
            encoded=json.loads(path.read_text())
            movie=encoded['result']
            assert encoded['plan']==item['plan'] and movie['verified'] and movie['decoded']==fps*3//2
            assert movie['waveform']['status']=='compared' and abs(movie['samples']-mix['samples'])<=48000/fps
            films[fps][fmt]=dict(frames=movie['decoded'],audioFrames=movie['samples'],
                sha256=movie['media']['sha256'],adapter=movie['adapter'],maxGridError8=movie['maxGridError8'],
                peakOffsetSamples=movie['waveform']['peakOffsetSamples'],
                minimumCorrelation=movie['waveform']['minimumCorrelation'])
    assert all(films[24][k]==films[60][k] for k in ('state','events','audioFrames'))

    handoffs={}
    for tag in ['front','back','roof']:
        phase=load(Path(physical or actors),tag+'/physical-poses')
        rows=list(phase.values())
        handoffs[tag]=dict(lastMode=phase['69']['puppet']['mode'],clip=phase['69']['clip'],
            full=phase['27']['controlled'],arm=phase['9']['controlled'],
            maxFittedExtensionM=max(v['extension'] for v in rows),
            maxFittedConeExcessRad=max(v['limit'] for v in rows),
            maxRawConeExcessRad=max(v['state']['maxJoint'] for v in rows),
            committedPeak=phase['69']['state'].get('peak'))
    extra=None
    measured=root/'cases'/'agents'
    if (measured/'captured-motion.json').is_file():
        observation=load(measured,'captured-motion')
        isolated=load(measured,'agent-checks')
        extra=dict(frames=len(observation['frames']['final']),digest=observation['digest'],
            defects=sum(not r['passed'] for r in isolated['cases'].values()),
            stages={k:dict(peakSoleM=v['foot'],peakPalmM=v['hand']) for k,v in observation['stages'].items()})
    return dict(schema=1,receipt=receipt,humanReview='pending',fourBanners=passive,
        plan=plan,scheduled=scheduled_run,
        selection=metrics['profiles'],inputSamples=load(motion,'library')['samples'],
        attention=dict(right=moving['31']['motion'],left=moving['68']['motion'],
                       released=moving['73']['weight']==0),
        supportCounts={k:v['held'] for k,v in section['supports'].items()},
        contact={k:v for k,v in contact.items() if k!='samples'},
        rider=dict(lockedTicks=rider['count'],peakM=rider['worst'],events=rider['events'],
            ankleSamples=rider['count']*2 if 'worstBoot' in rider else None,anklePeakM=rider.get('worstBoot'),peakAtTick=rider.get('worstAt')),
        carry={str(n):load(carry,str(n)+'/carry') for n in (0,7,31)},
        mapping=dict(samples=len(mapping['errors']),wristPeakM=max(r['wristM'] for r in mapping['errors']),
                     missing=mapping['refused']['missing'],unsupported=mapping['refused']['unsupported']),
        company=probe,physical=handoffs,
        speech=dict(liveCues=clock['cues'],bakedMarkers=baked['state']['count'],
            bakedSampleError=baked['state']['error'],sourceRestored=clock['restoredFrom'],
            sourceReplay=clock['replayedTo'],signalMeanTicks=speech['meanSignalNucleusOffsetTicks'],
            measuredVowels=speech['waveWindows']),
        diagnostics=list(load(motion,'diagnostics')),observations=extra,
        liveVsBaked=dict(frames=len(frames),peakJointM=max(r['positionM'] for r in frames),
            peakMorph=max(r['morph'] for r in frames),skinPenetrationM=max(r['penetration'] for r in clearance),
            reconstructionM=max(r['maxJointM'] for r in clips['errors'])),
        films=films,roster=profile,network=note,restoredOriginal=restored)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('path',type=Path)
    for key in ('deck','crowd','legacy','mapping','carry','physical','roster','attention','comparison','scheduled'):parser.add_argument('--'+key,type=Path)
    options=parser.parse_args()
    data=report(**vars(options))
    target=options.path/'evidence.json'
    target.write_text(json.dumps(data,indent=2,allow_nan=False)+'\n')
    print(target)
