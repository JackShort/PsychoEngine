"""Build a portable review of the original synthetic lip-motion comparisons."""
from pathlib import Path
from html import escape
from hashlib import sha256
from base64 import b64encode
import argparse,json
from voice_checks import check
from author.speech import VERSION,TRIAL

CSS="""
:root{font:16px/1.55 system-ui,sans-serif;color:#102c2c;background:#f7f6f2;--green:#046c65;--rust:#974826}
*{box-sizing:border-box}
body{max-width:1130px;margin:auto;padding:4vw 3vw 7vw}
h1,h2,h3{letter-spacing:-.035em;line-height:1.08}h1{font:normal clamp(38px,6vw,72px)/1.03 Georgia,serif;margin:.35em 0}
h2{font-size:clamp(26px,3.7vw,37px);margin:.5em 0}
p{max-width:77ch;margin:.75em 0}.label{font:600 12px/1.4 ui-monospace,monospace;text-transform:uppercase;letter-spacing:.095em;color:var(--green)}
hr{border:0;border-top:1px solid #b3c2bc;margin:2.4em 0 1.7em}
img,video{width:100%;display:block;border-radius:4px}
figure{margin:0;min-width:0}
figcaption,small{color:#465454;font-size:.88rem}figcaption{margin:.35em 0}
.earlier{color:var(--rust)}.trial{color:var(--green)}.legend{display:flex;gap:1.25em;flex-wrap:wrap;font-weight:600}
.clips{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(395px,100%),1fr));gap:16px}
.metric{display:grid;grid-template-columns:repeat(3,1fr);gap:12px;margin:1.6em 0}
.metric div{border-top:2px solid currentColor;padding:.7em 0}
.metric strong{font:500 clamp(32px,5vw,56px)/1.2 Georgia,serif;display:block;font-variant-numeric:lining-nums}
.metric span{display:block;font-size:.9rem}
.warning{border-left:3px solid var(--rust);padding-left:1em}
.panels{display:flex;flex-wrap:wrap;gap:4px;margin:1.2em 0}
input{position:absolute;opacity:0}
label{padding:.5em .8em;font-size:.88rem;cursor:pointer;background:#e3e8e6}
input:checked+label{background:var(--green);color:white}
input:focus-visible+label{outline:2px solid var(--rust);outline-offset:3px}
.pair{display:none;flex:0 0 100%;order:2;margin-top:.6em;gap:12px;grid-template-columns:repeat(3,minmax(0,1fr))}
input:checked+label+.pair{display:grid}.pair figcaption{font-variant-numeric:tabular-nums}
table{border-collapse:collapse;text-align:right;width:100%;white-space:nowrap;font-size:.9rem;font-variant-numeric:tabular-nums}
td,th{border-bottom:1px solid #ccd5cf;padding:9px 16px 9px 0}th{color:var(--green);font-weight:600}td:first-child,th:first-child{text-align:left}
summary{cursor:pointer;font-weight:600;color:var(--green)}details{margin-top:1em}.wide{overflow:auto;margin:.7em 0}
svg{width:100%;min-width:650px;color:#3d5555;font-size:13px}
code{font:13px ui-monospace,monospace;overflow-wrap:anywhere}
@media(max-width:720px){body{padding:7vw 4vw}.pair{grid-template-columns:1fr}.metric{gap:8px}.metric strong{font-size:clamp(24px,7.7vw,38px)}.metric span{font-size:.79rem}}
@media print{label,input{display:none}.pair{display:grid;break-inside:avoid}video{display:none}}
"""

def read(source,name):return json.loads((source/(name+'.json')).read_text())
def encoded(path,kind):return 'data:'+kind+';base64,'+b64encode(path.read_bytes()).decode()

def chart(info,voice):
    rows=info['rows']
    high=rows[-1][0]
    x=lambda t:41+925*t/(high-2)
    y=lambda v:22+136*(1-v)
    elements=[]
    for i in range(0,high-2,60):
        elements.append(f'<text x="{x(i)}" y="180" text-anchor="middle">{i//60}s</text>')
    for v in (0,.2,.8,1):
        level=y(v)
        elements.append(f'<path d="M41 {level}h925" stroke="#ccd5cf"/><text x="7" y="{level+4}">{v:g}</text>')
    for start,color in [(5,'#974826'),(9,'#046c65')]:
        points=' '.join(f'{x(r[0]-2):.2f},{y(r[start]):.2f}' for r in rows)
        elements.append(f'<polyline points="{points}" stroke="{color}" fill="none" stroke-width="1.75"/>')
    for row in info['comparison']['trial']['metrics']['landmarks']:
        if row['kind']!='closure':continue
        color='#046c65' if row['strong'] else '#974826'
        title=escape(f"{row['label'].upper()} · {row['time']:.2f} s · {row['seal']:.2f}")
        elements.append(f'<circle cx="{x(row["frame"])}" cy="10" r="4" fill="{color}"><title>{title}</title></circle>')
    return f'<div class="wide"><svg viewBox="0 0 980 194" fill="currentColor" role="img" aria-label="Lip seal over time on voice {voice}">{"".join(elements)}</svg></div>'

def film(folder,info,name):
    target=folder/'voice-delivery.json'
    if not target.exists():return ''
    movie=read(folder,'voice-delivery')
    master=read(folder,'voice-master')
    assert master['source']==info['source'] and master['build']==info['build']
    assert master['verification']['valid'] and master['verification']['audio']['master']['samples']==120000
    assert abs(movie['waveform']['peakOffsetSamples'])<=movie['waveform']['toleranceSamples']
    assert movie['verified'] and movie['plan']==master['plan'] and movie['decoded']==150
    base=(folder/'blank').resolve()
    path=(base/movie['path']).resolve()
    assert path.is_relative_to(base) and path.name=='delivery.webm'
    assert sha256(path.read_bytes()).hexdigest()==movie['media']['sha256']
    return f'<figure><video aria-label="Motion comparison {name}" controls playsinline preload="metadata" src="{encoded(path,"video/webm")}"></video><figcaption>Voice {name} · 2.5 s · 60 fps · Synthetic audio</figcaption></figure>'

def panels(directory,voice):
    folder=directory/'webgpu'
    observation=read(folder,'observed')
    groups={}
    for row in observation['cases']:
        if not row.get('capture'):continue
        tag,place=row['capture'].rsplit('-',1)
        groups.setdefault(tag,{})[int(place)]=row
    pieces=[]
    for index,tag in enumerate(sorted(groups,key=lambda tag:(tag!='m-sealed',tag))):
        sound,kind=tag.split('-')
        key=f'{voice}-{index}'
        title=sound.upper()+(' · weak seal' if kind=='partial' else ' · strong seal')
        shots=[]
        for i,word in enumerate(('Preceding vowel','Target','Following vowel')):
            row=groups[tag][i]
            name=row['capture'];assert name==Path(name).name
            image=encoded(folder/(name+'.png'),'image/png')
            frame=(row['tick']-2)/60
            original,trial=row['earlier'][3],row['trial'][3]
            pixels=row['pixels']
            gap=f"{pixels['earlier']} and {pixels['trial']} px"
            shots.append(f'<figure><img src="{image}" alt="{word}. Earlier on the left, trial on the right."><figcaption>{word} · {frame:.2f} s<br>Seal {original:.2f} and {trial:.2f}<br>Gap {gap}</figcaption></figure>')
        pieces.append(f'<input type="radio" name="{voice}" id="{key}" {"checked" if index==0 else ""}><label for="{key}">{title}</label><div class="pair">{"".join(shots)}</div>')
    return '<div class="panels">'+''.join(pieces)+'</div>'

def gap_table(appearance):
    rows=[]
    for point in appearance['triplets']:
        if point['kind']!='closure':continue
        def values(slot):return ' · '.join(str(px) for px in point[slot])
        a=max(point['earlier'])<=1
        b=max(point['trial'])<=1
        note='Both' if a and b else 'Trial only' if b else 'Earlier only' if a else 'Neither'
        colour=' class="earlier"' if a and not b else ' class="trial"' if b and not a else ''
        rows.append(f"""<tr><td>{escape(point['label'].upper())} · {(point['centre']-2)/60:.2f} s</td><td>{values('earlier')}</td><td>{values('trial')}</td><td{colour}>{note}</td></tr>""")
    return f"""<details><summary>Inspect all {len(rows)} target windows</summary>
    <p>Each triplet gives the gap in pixels one frame before the target, on the target and one frame later.</p>
    <div class="wide"><table><thead><tr><th>Sound</th><th>Earlier</th><th>Trial</th><th>Stayed closed</th></tr></thead>
    <tbody>{''.join(rows)}</tbody></table></div></details>"""

def assemble(out,development,held,live):
    stats=check(development,held)
    stored=read(held,'heldout')
    losses=[]
    aperture={lane:{} for lane in ['earlier','trial']}
    pairs=[];views=[];controls=0;frames=0;peak=0;total=0.;sampleCount=0
    for i,folder in enumerate(live):
        name=chr(65+i)
        info=read(folder,'voice-motion')
        observation=read(folder/'webgpu','observed')
        assert info['source']==stored[str(i)]['audioSha256'] and info['build']==observation['build']
        for slot,version in [('earlier',VERSION),('trial',TRIAL)]:
            stats_live=info['comparison'][slot]['metrics']
            assert stats_live['isolated']==stored[str(i)]['processors'][version]['isolated']
        pixels=observation['aperturePx']
        assert pixels['closedAtMost']==1 and pixels['samples']==3*len(pixels['triplets'])
        for t in pixels['triplets']:
            if t['kind']=='closure' and max(t['earlier'])<=1 and max(t['trial'])>1:
                losses.append(f"voice {name} at {(t['centre']-2)/60:.2f} s")
        for lane,scores in aperture.items():
            windows=pixels['triplets']
            gap=lambda r: max(r[lane])<=1
            vowel=lambda r: r['kind']=='vowel' and min(r[lane])>1
            closures=[r for r in windows if r['kind']=='closure']
            vowels=[r for r in windows if r['kind']=='vowel']
            counts=dict(closures=len(closures),centreOnly=sum(r[lane][1]<=1 for r in closures),
                sustained=sum(gap(r) for r in closures),
                isolated=sum(gap(r) and vowel(windows[i-1]) and vowel(windows[i+1])
                       for i,r in enumerate(windows) if r['kind']=='closure'),
                vowels=len(vowels),vowelClosed=sum(not vowel(r) for r in vowels))
            assert all(pixels[lane][k]==v for k,v in counts.items())
            for k,v in counts.items():scores[k]=scores.get(k,0)+v
            scores['gapTotal']=scores.get('gapTotal',0)+sum(sum(row[lane]) for row in closures)
        controls+=observation['controls'];frames+=observation['frames'];peak=max(peak,observation['peak'])
        total=max(total,info['peakDifference']);sampleCount+=len(info['rows'])
        pairs.append(film(folder,info,name))
        views.append(f"""<hr><div class="label">Voice {name} &nbsp; / &nbsp; {info['sourceRate']:,} Hz</div>
        <h2>Closure and release</h2>
        <div class="legend"><span class="earlier">Left · Earlier</span><span class="trial">Right · Trial</span></div>
        {panels(folder,name)}
        <small>Captions show one submitted frame. The pass threshold uses a three-frame average.</small>
        {gap_table(pixels)}
        {chart(info,name)}
        <small>Lines show the seal control on the source clock. Dots above the graph mark intended closures. Green indicates a trial pass and orange indicates a miss.</small>""")
    rows=[]
    for group,label in [('development','Development'),('heldOut','Held out')]:
        for version,mark in [(VERSION,'Earlier'),(TRIAL,'Trial')]:
            row=stats[group][version]
            rows.append(f"""<tr><td>{label} · {mark}</td><td>{row['isolated']}/{row['closures']}</td><td>{row['vowelLeak']}/{row['vowels']}</td><td>{row['pauseStrong']}/{row['pauses']}</td><td>{row['peakStep']:.3f}</td></tr>""")
    prior=stats['heldOut'][VERSION];trial=stats['heldOut'][TRIAL]
    note=("The trial also lost a sustained closure on "+", ".join(losses)+".") if losses else ""
    appearance=[]
    for lane,scores in aperture.items():
        n=scores['closures'];v=scores['vowels']
        scores['meanGap']=scores['gapTotal']/(3*n)
        appearance.append(f"""<tr><td>{lane.title()}</td><td>{scores['centreOnly']}/{n}</td><td>{scores['sustained']}/{n}</td><td>{scores['isolated']}/{n}</td><td>{scores['vowelClosed']}/{v}</td><td>{scores['meanGap']:.2f} px</td></tr>""")
    missing=', '.join(f'{count} {escape(label.upper())} sound'+('s' if count!=1 else '') for label,count in sorted(trial['missedByLabel'].items()))
    warning=(missing+' fell below the closure threshold. ') if missing else ''
    html=f"""<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
    <title>Facial motion · Held-out speech review</title><style>{CSS}</style>
    <div class="label">OuterEngine &nbsp; / &nbsp; Character animation &nbsp; / &nbsp; Isolated trial</div>
    <h1>When do the lips close?</h1>
    <p>Two identical characters hear the same synthetic voice. The left uses the earlier estimator and the right uses the trial. The estimators receive only audio. A separate score marks when the lips should close and reopen.</p>
    <section class="metric">
     <div class="earlier"><strong>{prior['isolated']}/{prior['closures']}</strong><span>Earlier seal passes</span></div>
     <div class="trial"><strong>{trial['isolated']}/{trial['closures']}</strong><span>Trial seal passes</span></div>
     <div><strong>{trial['vowelLeak']}/{trial['vowels']}</strong><span>Vowels over the leak limit</span></div>
    </section>
    <p class="warning">{warning}The trial remains opt-in. The three-frame image check is separate from this seal score. Recorded human speech needs separate evaluation.</p>
    <div class="clips">{''.join(pairs)}</div>
    <hr><div class="label">Rendered images</div><h2>Does the mouth stay closed?</h2>
    <p>A small jaw opening can leave no visible gap even when the seal control is low. We measured the inside of each cyan lip outline across nine central pixel columns on the 960 × 540 game frames. A median gap of at most one pixel counts as closed on this fixture.</p>
    <div class="wide"><table><thead><tr><th>Version</th><th>Center frame</th><th>All three</th><th>With open vowels</th><th>Vowel closures</th><th>Mean gap</th></tr></thead><tbody>{''.join(appearance)}</tbody></table></div>
    <p>{note}</p>
    <small>All three includes the frame before and after the target. With open vowels also requires open lips in all three frames at each adjacent vowel. Vowel closures count any closed frame in a vowel window. Mean gap covers all target windows.</small>
    {''.join(views)}
    <hr><div class="label">Method</div><h2>How the seal control is scored</h2>
    <p>The seal control runs from 0 to 1. We chose a diagnostic threshold of 0.8 for the target sound and a limit of 0.2 at the preceding and following vowels. All three windows must pass. Each window averages three samples at 60 Hz. Step size is the largest single-frame change in any of the four mouth controls.</p>
    <div class="wide"><table><thead><tr><th>Group</th><th>Closures</th><th>Vowel leaks</th><th>Closed pauses</th><th>Peak step</th></tr></thead><tbody>{''.join(rows)}</tbody></table></div>
    <p>Three synthetic voices used for development excite resonators. Two evaluation voices use a different harmonic generator, new pitches and shuffled transitions. The estimator was frozen before processing them. The development and evaluation tracks share no audio digests.</p>
    <p>The two games ran {sampleCount:,} sampled ticks. The largest difference between a prepared curve and the control sent by the script was {total:.7f}. Across {frames:,} WebGPU frames, {controls:,} submitted weights differed from their native controls by at most {peak:.2g}. Each script presents the preceding tick’s committed face.</p>
    <p><code>{escape(VERSION)} · {escape(TRIAL)}</code></p></html>"""
    out.write_text(html)
    out.with_suffix('.json').write_text(json.dumps(dict(scores=stats,visibleAperture=aperture,visibleLosses=losses,frames=frames,controls=controls,
             webgpuPeak=peak,scriptPeak=total,ticks=sampleCount),indent=2)+'\n')
    print('Review written',frames,controls,peak,flush=True)

if __name__=='__main__':
    cli=argparse.ArgumentParser(description=__doc__)
    for p in ('out','development','held'):cli.add_argument(p,type=Path)
    cli.add_argument('live',nargs=2,type=Path)
    assemble(**vars(cli.parse_args()))
