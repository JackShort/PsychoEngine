"""Create a script-free, offline review from original qualification captures."""
from html import escape
from pathlib import Path
import base64,argparse,json,hashlib

LABELS={'graph':'Core graph','match':'Core matcher','unfiltered':'Plugin, ungated','advanced':'Plugin, style and action'}
COLORS=('#007769','#b4612f','#305686','#792950')
CSS="""
:root{color:#162724;background:#f4f5f1;font:16px/1.55 system-ui,sans-serif;--teal:#016d62}
*{box-sizing:border-box}body{margin:auto;max-width:1090px;padding:4vw 3vw}
h1,h2,h3{letter-spacing:-.035em;line-height:1.08}h1{font-family:Georgia,serif;font-weight:400;font-size:clamp(42px,6vw,75px);margin:.32em 0}
h2{font-weight:575;font-size:clamp(26px,3vw,37px);margin:.55em 0}
p{max-width:76ch;margin:.7em 0}small,figcaption{color:#455954;font-size:.87rem}
.eyebrow{font:600 12px/1.3 ui-monospace,monospace;letter-spacing:.1em;text-transform:uppercase;color:var(--teal)}
hr{margin:42px 0 27px;border:0;border-top:1px solid #adbbb7}
img,video{display:block;max-width:100%;height:auto}video{width:100%;aspect-ratio:16/9;background:#172423}figure{margin:1.5em 0}
figcaption{margin-top:6px}ul{padding-left:1.3em}
.pairs{display:grid;grid-template-columns:1fr 1fr;gap:8px}
.pairs figure{margin:0}.pairs img{width:100%}
table{border-collapse:collapse;width:100%;font-variant-numeric:tabular-nums;text-align:right;white-space:nowrap;font-size:.91em}
th,td{border-bottom:1px solid #d6dbd7;padding:9px 13px 9px 0}
th:first-child,td:first-child{text-align:left}
th{font-weight:550;color:var(--teal)}
.wide{overflow:auto;padding:1em 0}
.gallery{display:flex;flex-wrap:wrap;gap:4px;margin:1.5em 0}
input{position:absolute;opacity:0}label{cursor:pointer;padding:.55em .8em;background:#e2e7e4;font-size:.87em}
input:checked+label{color:white;background:var(--teal)}
input:focus-visible+label{outline:2px solid #a25227;outline-offset:2px}
.shot{display:none;width:100%;margin-top:6px;order:30}
input:checked+label+.shot{display:block}
.bar{display:flex;flex-wrap:wrap;gap:9px 16px;margin:0 0 14px;font-size:.84em;font-weight:600}
.chart{width:100%;height:auto;display:block;background:white}
.warn{border-left:4px solid #a25227;padding-left:16px}
details{margin:1em 0}summary{color:var(--teal);cursor:pointer;font-weight:600}
code{overflow-wrap:anywhere;font:13px ui-monospace,monospace}
@media(max-width:575px){.pairs{grid-template-columns:1fr}body{padding:7vw 4vw}}
@media print{input,label{display:none}.shot{display:block}figure,.shot{break-inside:avoid}}
"""

def read(path,stem):
    return json.loads((path/(stem+'.json')).read_text())

def image(path,label):
    source=base64.b64encode(path.read_bytes()).decode()
    title=escape(label)
    return f'<figure><img src="data:image/png;base64,{source}" alt="{title}"><figcaption>{title}</figcaption></figure>'

def table(cols,rows):
    head=''.join(f'<th>{escape(str(v))}</th>' for v in cols)
    body=''.join('<tr>'+''.join(f'<td>{escape(str(v))}</td>' for v in row)+'</tr>' for row in rows)
    return f'<div class="wide"><table><thead><tr>{head}</tr></thead><tbody>{body}</tbody></table></div>'

def curves(trace,observed):
    paths=[];legend=[];end=trace[-1]['tick']
    def xy(n,v):return f'{35+(n-1)*888/(end-1):.2f},{174-v*150:.2f}'
    for i,(key,color) in enumerate(zip(('open','round','spread','seal'),COLORS)):
        samples=' '.join(xy(r['tick'],r['morphs'][i]) for r in trace)
        paths.append(f'<polyline points="{samples}" stroke="{color}" fill="none" stroke-width="2"/>')
        legend.append(f'<span style="color:{color}">● {key.capitalize()}</span>')
        for r in observed:
            x,y=xy(r['tick'],r['weights'][key]).split(',')
            paths.append(f'<circle cx="{x}" cy="{y}" r="3.2" fill="{color}" stroke="white"/>')
    ticks=[1,*range(12,end+1,12)]
    for n in ticks:
        x,_=xy(n,0).split(',')
        paths.append(f'<text x="{x}" y="195" text-anchor="middle">{n}</text>')
    return f"""<figure><div class="bar">{''.join(legend)}</div>
    <svg class="chart" viewBox="0 0 954 206" role="img" aria-label="Mouth weights across {end} simulation ticks" font-size="12" fill="#435650">
    <path d="M35 24H923M35 99H923M35 174H923" stroke="#dce2dd"/>
    <text x="8" y="30">1</text><text x="8" y="102">.5</text><text x="8" y="178">0</text>
    {''.join(paths)}</svg>
    <figcaption>Lines show live controls. Dots mark the corresponding baked clip samples in the browser. Tick numbers run along the bottom.</figcaption></figure>"""

def films(deck,summary):
    cards=[]
    for fps,take in summary.items():
        sources=[]
        for fmt,mime in [('webm','video/webm'),('mp4','video/mp4')]:
            if fmt not in take:continue
            receipt=read(deck,f'delivery-{fps}-{fmt}')
            assert receipt['plan']==take['plan']
            root=(deck/'blank').resolve()
            path=(root/receipt['result']['path']).resolve()
            assert path.is_relative_to(root) and path.name=='delivery.'+fmt
            data=path.read_bytes()
            assert hashlib.sha256(data).hexdigest()==take[fmt]['sha256']
            content=base64.b64encode(data).decode()
            sources.append(f'<source type="{mime}" src="data:{mime};base64,{content}">')
        if sources:
            label=f'Baked performance · {int(fps)} fps · {int(fps)*3//2} frames'
            cards.append(f'<figure><video controls playsinline preload="metadata" aria-label="{label}">{"".join(sources)}</video><figcaption>{label} · Synthetic voice</figcaption></figure>')
    return '<div class="pairs">'+''.join(cards)+'</div>' if cards else ''

def transfer(plan):
    if not plan:return ''
    samples=list(zip(plan['entering'],plan['leaving']))
    gains=table(['Transfer tick','Arriving weight','Leaving weight','Combined'],[
        [j,f'{a:.3f}',f'{b:.3f}',f'{a+b:.3f}'] for j,(a,b) in enumerate(samples,1)])
    return f"""<h3>Moving focus · Original characters</h3>
        <p>Across {plan['population']} characters, the normal limit of {plan['stable']} gaze controls rose to {plan['peak']} during transfers.
        The priority actor differed by at most {plan['priorityPeakM']*1000:.4f} mm from the unscheduled run.
        The peak difference across {plan['fullGainSamples']} full-weight samples was {plan['fullGainPeakM']*1000:.4f} mm.
        Restoring tick {plan['snapshot']} reproduced tick {plan['replay']}.</p>
        <details><summary>Inspect the handoff weights</summary>{gains}</details>"""

def review(root,deck=None,crowd=None,cost=None,planned=None):
    deck=deck or root/'deck';crowd=crowd or root/'crowd'
    info=read(root,'evidence');pin=info['receipt']['pin']
    cover=read(root/'cases'/'selection','coverage')
    frames=[r for r in read(deck,'matched-poses') if r['profile']=='compact']
    baked=read(deck/'compact'/'baked','frames')
    observed=[dict(tick=r['tick'],weights={m['target']:m['weight'] for m in r['morphs']}) for r in baked]
    assert sorted(r['tick'] for r in observed)==sorted(r['tick'] for r in frames)
    trace=read(deck,'trace')
    shots=[]
    names={'grip':'Grip','lips':'Mouth','shoes':'Soles','full':'Full pose'}
    for path in sorted((deck/'compact'/'voyage').glob('*.png')):
        t,kind=path.stem.split('-')
        if kind not in names:continue
        n=int(t)
        pair=next(r for r in frames if r['tick']==n)
        target=deck/'compact'/'baked'/path.name
        views=image(path,f'Live controls · Tick {n}')+image(target,f'Baked clip, plugin removed · Tick {n}')
        shots.append(f"""<input type="radio" name="pose" id="p{t}" {'checked' if kind=='grip' else ''}>
        <label for="p{t}">{names[kind]} {n}</label>
        <div class="shot"><div class="pairs">{views}</div>
        <small>Maximum joint position difference {1e6*pair['positionM']:.3f} µm · Maximum morph difference {pair['morph']:.6g}</small></div>""")
    assert len(shots)==len(frames)>0
    numeric=[]
    for selector,label in LABELS.items():
        row=info['selection'][selector]
        numeric.append([label,f"{1000*row['boundaryRmsM']:.1f}",f"{1000*row['plantedDriftM']:.1f}",
                        round(row['missing']*len(cover['trials'])),f"{row['candidates']:.2f}"])
    motion=table(['Selector','Boundary RMS (mm)','Drift (mm)','Contact misses','Mean candidates'],numeric)
    choices=table(['Request',*LABELS.values()],[[t['label'],*[t[k]['clip'] for k in LABELS]] for t in cover['trials']])
    passive=info.get('fourBanners')
    cast='<p>The additional Four Banners measurement is unavailable for this report.</p>'
    if isinstance(passive,dict):
        source='The same guest' if passive['guest']==info['receipt']['wasmSha256'] else 'The earlier unrestricted guest'
        samples=sum(v['markers'] for v in passive['profiles'].values())
        peak=max(v['maxSeatM'] for v in passive['profiles'].values())
        cast=f'''<h3>Four Banners · Separate private project</h3>
        <p>{source} drove {passive['controllerCount']} gaze controls in the original game.
        The comparison checked {samples:,} marker positions in the render palettes. The maximum rider-to-seat gap was {peak*1000:.4f} mm.
        A deliberate correction at tick {passive['replica']['detected']} was repaired by tick {passive['replica']['confirmed']}.
        Original motion and roster identity matched after removal.</p>'''
        rows=[]
        for profile,v in passive['profiles'].items():
            gpu=v.get('gpuMs')
            rows.append([profile.capitalize(),v['frames'],v['markers'],f"{v['maxJointM']*1000:.6f}",
               f"{v['advanceMs']['median']:.2f}",f"{gpu['median']:.2f}" if gpu else '—'])
        cast+=table(['Profile','Frames','Markers','Peak error (mm)','Advance (ms)','GPU (ms)'],rows)
        cast+='<p>Advance and GPU measurements are medians from the inspection run. The licensed captures remain private.</p>'
        releases=[]
        for profile,v in passive['profiles'].items():
            status=v.get('release')
            if not status:continue
            m=status['metrics']
            releases.append([profile.capitalize(),m['frames'],f"{m['p95']:.2f}",
                             f"{m['simulation']:.2f}",f"{m['gpu']:.2f}" if m.get('gpu') is not None else '—',status['verdict']])
        if releases:
            cast+='<h3>Four Banners · Sealed release measurements</h3>'
            cast+=table(['Profile','Frames','Frame p95','Simulation','GPU','Budget'],releases)
        load=[]
        for name,mode in passive.get('costs',{}).items():
            for tier,values in mode['profiles'].items():
                m=values['metrics']
                load.append([name,mode['controls'],tier,m['frames'],f"{m['p95']:.2f}",
                             f"{m['simulation']:.2f}",values['verdict']])
        if load:
            cast+='<h3>Same roster, different control counts</h3>'
            cast+='<p>Core uses the built-in poses. Focus adds gaze to 16 actors and All adds it to every person and mount. These comparisons disable the extra marker observations.</p>'
            cast+=table(['Mode','Controls','Profile','Frames','Frame p95','Simulation','Budget'],load)
    liveplan=info.get('scheduled')
    if planned:
        external=json.loads(planned.read_text())
        assert not liveplan or liveplan==external
        liveplan=external
    if liveplan:
        assert info['receipt']['wasmSha256'] in (liveplan['reference'],liveplan['guest'])
        if passive:assert passive['guest']==liveplan['reference']
        else:cast=''
        plans=liveplan['profiles']
        assert set(plans)=={'standard','compact'}
        markers=sum(prof['markers'] for prof in plans.values())
        worst=max(prof['maxJointM'] for prof in plans.values())
        cast+=f'''<h3>Scheduled gaze · Four Banners</h3>
        <p>The scheduler reserves {liveplan['priorities']} places for a rider and mount and distributes the rest by proximity.
        It selected {liveplan['distinct']} different characters across the sampled ticks while keeping {liveplan['slots']} steady controls.
        The reserved pair had a maximum position difference of {liveplan['reservedErrorM']*1000:.4f} mm
        from the unrestricted run. Across {liveplan['fullSamples']} full-weight comparisons the largest difference was {liveplan['fullErrorM']*1000:.3f} mm.</p>
        <p>Across {markers:,} rendered markers, the largest difference from the expected core or controlled position was {worst*1000:.5f} mm.
        Scheduled release performance remains unverified.</p>
        <small>Unrestricted guest</small><br><code>{escape(liveplan['reference'])}</code><br>
        <small>Scheduled guest</small><br><code>{escape(liveplan['guest'])}</code>'''
    budgets=''
    if cost:
        rows=[]
        for mode,scene in json.loads(cost.read_text()).items():
            if not scene:continue
            for name,r in scene['release'].items():
                metrics=r['metrics']
                def ms(k):return f'{metrics[k]:.2f}' if metrics.get(k) is not None else '—'
                rows.append([mode,name,metrics['frames'],ms('p95'),ms('simulation'),ms('vm'),ms('gpu'),r['verdict']])
        budgets=table(['Mode','Profile','Frames','Frame p95','Simulation','VM','GPU','Budget'],rows)
    live=info['liveVsBaked'];speech=info['speech'];roster=info['roster']['compact']
    return f"""<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
    <title>Character animation · Qualification review</title><style>{CSS}</style>
    <header><div class="eyebrow">OuterEngine &nbsp; / &nbsp; {escape(pin['release'])} &nbsp; / &nbsp; Character animation</div>
    <h1>Motion under load</h1>
    <p>Review the same moving-deck performance with live constraints and a baked clip. Both runs use original characters and synthetic speech. The simulation advances at 60 ticks per second.</p>
    <p class="warn">Human review is pending. Check weight transfer, planted soles, hand contact and lip closure. Numerical agreement alone cannot establish natural motion.</p></header>
    <div class="gallery">{''.join(shots)}</div>
    {image(deck/'comparison.png','Moving deck at tick 45. Live character above, baked character below. The right column shows skeleton overlays.')}
    <hr><div class="eyebrow">01 &nbsp; / &nbsp; Matched poses</div>
    <h2>From dialogue to a finished clip</h2>
    <p>Across {live['frames']} matched captures the greatest joint position difference was {1e6*live['peakJointM']:.3f} µm. The largest morph difference was {live['peakMorph']:.6g}. Both the 24 and 60 fps film renders reached the same simulation and event hashes.</p>
    {films(deck,info['films'])}
    {curves(trace,observed)}
    <p>A separate 30-second test delivered {speech['liveCues']} live cues and {speech['bakedMarkers']} baked markers. Audio-only activity estimates differed from {speech['measuredVowels']} annotated synthetic vowels by {speech['signalMeanTicks']:.2f} ticks on average.</p>
    <hr><div class="eyebrow">02 &nbsp; / &nbsp; Pose selection</div>
    <h2>Switching clips at speed</h2>
    <p>{info['inputSamples']:,} indexed samples and {len(cover['trials'])} movement changes. Boundary error compares eight landmarks at the transition. Drift tracks the planted foot before contact correction.</p>
    {motion}<details><summary>Compare the selected clips</summary>{choices}</details>
    <hr><div class="eyebrow">03 &nbsp; / &nbsp; Runtime cost</div>
    <h2>{roster['guards']} guards and {roster['mounts']} mounts</h2>
    {image(crowd/'compact'/'overview-36.png','Compact WebGPU overview at tick 36. All characters use ordinary project models.')}
    <p class="warn">Release timings are in milliseconds. Unavailable measurements are shown as a dash. Standard targets 18 ms frame p95, 3 ms simulation and 0.75 ms script VM.</p>
    {budgets}{transfer(info.get('plan'))}{cast}
    <hr><footer class="eyebrow">Verified SDK</footer><code>{escape(pin['sha256'])}</code>
    <p class="eyebrow">Wasm guest</p><code>{escape(info['receipt']['wasmSha256'])}</code></html>"""

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root',type=Path)
    for name in ('deck','crowd','cost','planned'):parser.add_argument('--'+name,type=Path)
    args=parser.parse_args()
    report=review(**vars(args));target=args.root/'review.html'
    target.write_text(report)
    print(target,len(report))
