#!/usr/bin/env python3
"""Public script.run proof for audio-loop.psy, with real browser A/B/undo.
Run with G18 --sdk/--package/--out. Use --stage edit or audition for subsets.
"""
import sys
from pathlib import Path
import tempfile

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
import g18
args = g18.parse()
if args.resume or args.stage not in (None,"edit","audition"):
    raise SystemExit("Use a fresh output, optionally --stage edit or --stage audition")
from agent import *
import audition

KIT = ENGINE/"examples/programs/audio-loop.psy"
SOURCE = KIT.read_text()
LAB = PLUGIN/"tests/review/host188"
P, N, W = 8640, 48000, 3840

def run(p, params, failure=None):
    req = dict(source=SOURCE,input=params,requestKey=key())
    if failure:
        reject(failure,p.call,"script.run",**req)
        assert p.rev == p.call("session.attach")["revision"]
        return
    response = p.call("script.run",**req)
    r = response["result"]
    if params.get("commit"):
        assert r["base"] == p.rev and r["revision"] != p.rev
        p.rev = r["revision"]
    assert r["revision"] == p.rev == p.call("session.attach")["revision"]
    assert r["sha256"] == p.sha and r["sourceSha256"] == params["sourceSha256"]
    assert not r["measurement"]["clippedSamples"]
    assert r["measurement"]["frames"] == r["frames"]
    return r

def options(p, pin, **extra):
    params=dict(sha256=p.sha,asset=pin["asset"],sourceSha256=pin["sha256"],
                firstFrame=P,overlapFrames=W,bpm=120,beats=2)
    params.update(extra)
    return params

def publish(review, doc="review", asset="looped"):
    return dict(document=doc,asset=asset,
                recipeSha256=review["recipeSha256"],resultSha256=review["resultSha256"],
                author="Kit test",license="Original synthetic tones",distribute=True)

def samples(wav):
    with wave.open(io.BytesIO(wav),"rb") as f:
        assert (f.getnchannels(),f.getframerate(),f.getsampwidth()) == (2,48000,2)
        return list(struct.iter_unpack("<hh",f.readframes(f.getnframes())))

def summarize(r):
    fields=["sourceSha256","recipeSha256","resultSha256","frames","firstFrame","overlapFrames",
            "grid","before","after","selected","fallback"]
    return {k:r[k] for k in fields} | dict(markers=r["measurement"]["markers"],
        seam=r["measurement"]["seam"],clippedSamples=r["measurement"]["clippedSamples"],
        choices=len(r["ranked"]))

def peak_range(x, offset, rate):
    """Independent peak envelope over non-overlapping 5 ms windows."""
    bend = round(W*rate/48000)
    peaks=[]
    for i in range(16):
        a,b=offset-bend+round(i*bend/16),offset-bend+round((i+1)*bend/16)
        peaks.append(max(map(abs,x[a:b])))
    here=x[offset]-x[offset-1]
    neighbor=.5*(x[offset+1]-x[offset]+x[offset-1]-x[offset-2])
    return dict(minPeak=min(peaks),maxPeak=max(peaks),peakRangeDb=20*math.log10(max(peaks)/min(peaks)),
                step=abs(here),residual=abs(here-neighbor),offset=offset)

def compare_loop(p, raw, r):
    a,b=(artifact(p.call,r["files"][k]) for k in ("before","result"))
    original,before,after = samples(raw),samples(a),samples(b)
    assert len(before)==len(after)==N
    assert after[:N-W] == before[:N-W] == original[P:P+N-W]
    assert after[-1] == before[-1] == original[P-1]
    m={}
    for keyname,data in (("smooth",before),("selected",after)):
        x = [v/32768 for v,_ in data]*2
        m[keyname]=peak_range(x,N,48000)
    return m

def recording_body(p):
    raw=(LAB/"source.wav").read_bytes()
    pin=p.add("performance",raw)
    original=p.call("asset.inspect",id="performance")["asset"]
    params=options(p,pin)
    r=run(p,params)
    assert r["selected"]["curve"]=="equalPower" and r["selected"]["lagFrames"]==0
    assert r["grid"]["fitRate"]==False and not r["fallback"]
    assert r["files"]["before"]["metadata"]["sha256"] == digest((LAB/"edit-result.wav").read_bytes())
    m=compare_loop(p,raw,r)
    assert m["smooth"]["peakRangeDb"]>2.8 and m["selected"]["peakRangeDb"]<.02, m
    paths={}
    for k,suf in (("result","wav"),("waveform","png"),("spectrogram","png"),("source","json")):
        data=artifact(p.call,r["files"][k])
        dest=args.out/f"selected-{k}.{suf}"
        dest.write_bytes(data)
        paths[dest.name]=digest(data)
    published=run(p,dict(params,commit=publish(r)))
    assert r["resultSha256"]==published["resultSha256"] and r["recipeSha256"]==published["recipeSha256"]
    assert p.call("plugin.documents",document="review")["rows"][0]["digest"]==r["recipeSha256"]
    cooked=p.call("asset.inspect",id="looped")["asset"]
    assert cooked["settings"]["derived"]["sha256"]==r["resultSha256"]
    assert (p.root/"assets/performance.wav").read_bytes()==raw
    assert p.call("asset.inspect",id="performance")["asset"]==original
    cfg=read(p.package/"examples/hall.json")
    cfg["music"]["stems"]["drone"]["source"]=dict(type="sample",file="looped",beats=2)
    reader=p.cook("arrange",cfg,[dict(id="looped",asset="looped",sha256=r["resultSha256"])])["report"]["readers"][0]
    assert reader["rate"]==1 and reader["semitones"]==0 and reader["readerFrames"]==reader["targetFrames"]==N
    assert reader["roundingErrorFrames"]==0
    return dict(**summarize(r),asset="looped",independent=m,scoreReader=reader,products=paths,
                sourceUnchanged=True,documentRevision=published["documentRevision"],revision=p.rev)

def live(p):
    home(p,args.client)
    p.add("recorded",(LAB/"edit-result.wav").read_bytes(),cue="beep")
    name,base=audition.build(p,audition.soundscape(recording=True),export=True)
    assert g18.sha(base/"player_bg.wasm") == g18.sha(args.client/"player_bg.wasm")
    with audition.player(p,name) as tap:
        def read_clip(tag):
            start=round(.04*tap.rate)
            return tap.read(tag,["dialogue"],round(2.14*tap.rate),[dict(cue="beep",repeat=2,offset=start)])
        before,raw,x=read_clip("smooth")
        review=recording_body(p)
        preview=tap.command("audition",attachment=tap.handle,action="preview",cue="beep",
            revision=p.rev,asset=review["asset"],sha256=review["resultSha256"])["preview"]
        try:
            after,changed,y=read_clip("selected")
            assert preview["preview"]==after["preview"]["preview"]
        finally:
            tap.command("audition",attachment=tap.handle,action="restore",preview=preview["preview"])
        back,restored,z=read_clip("restored")
        assert not before.get("preview") and not back.get("preview")
        assert before["listener"]==after["listener"]==back["listener"]
        offsets=[e["offset"] for e in before["scheduled"]]
        assert len(offsets)==2 and offsets[1]-offsets[0]==tap.rate
        assert all([e["offset"] for e in take["scheduled"]]==offsets for take in (after,back))
        a,b=peak_range(x,offsets[1],tap.rate),peak_range(y,offsets[1],tap.rate)
        assert a["peakRangeDb"]>2.75 and b["peakRangeDb"]<.08, (a,b)
        assert b["residual"]<.01*b["minPeak"] and b["step"]<.04*b["minPeak"]
        assert raw!=changed and max(abs(a-b) for a,b in zip(x,z))<5e-5
        assert p.rev == p.call("session.attach")["revision"] != tap.scene["revision"]
        for tag in ("smooth","selected","restored"):
            for suffix in ("wav","png"):
                filename=f"{tag}.{suffix}"
                (args.out/filename).write_bytes((p.out/filename).read_bytes())
        return dict(review=review,periodSamples=tap.rate,smooth=a,selected=b,
            restoreExact=raw==restored,restoreMaxError=max(abs(a-b) for a,b in zip(x,z)),
            listener=before["listener"],previewSha256=preview["sha256"],game=tap.report)

def antiphase():
    """At 220.5 Hz a one-second separation reverses polarity.
    The right channel also cancels left on a naive mono fold-down.
    """
    raw=bytearray(tone(60000,hz=220.5))
    for i in range(44,len(raw),4):
        struct.pack_into("<h",raw,i+2,-struct.unpack_from("<h",raw,i)[0])
    markers=[P-120,P,P+N-100]
    chunk=struct.pack("<I",len(markers))
    for i,frame in enumerate(markers):
        chunk+=struct.pack("<II4sIII",i+1,frame,b"data",0,0,frame)
    raw+=struct.pack("<4sI",b"cue ",len(chunk))+chunk
    struct.pack_into("<I",raw,4,len(raw)-8)
    return bytes(raw)

def native(p):
    raw=antiphase()
    pin=p.add("opposite",raw)
    params=options(p,pin,images=False)
    run(p,dict(params,firstFrame=W-1),"firstFrame must be")
    run(p,dict(params,firstFrame=12001),"Source needs 1 more")
    run(p,dict(params,frames=N),"Use beats and bpm")
    run(p,dict(params,sourceSha256="f"*64),"input digest mismatch")
    run(p,dict(params,bridgeFrames=2000),"bridgeFrames must")
    r=run(p,params)
    assert r["selected"]["lagFrames"]>0 and r["selected"]["curve"]=="equalPower"
    assert not r["fallback"] and r["before"]["worstDb"]>18 and r["after"]["worstDb"]<1.25
    assert [m["frame"] for m in r["measurement"]["markers"]]==[0,N-120,N-100],r["measurement"]
    m=compare_loop(p,raw,r)
    assert m["smooth"]["peakRangeDb"]>12 and m["selected"]["peakRangeDb"]<1.5,m
    for keyname in ("result","before"):
        data=artifact(p.call,r["files"][keyname])
        assert all(abs(l+r)<=1 for l,r in samples(data))
        (args.out/("opposite-"+keyname+".wav")).write_bytes(data)
    bridge=dict(**summarize(r),independent=m)
    run(p,dict(params,commit=dict(publish(r),recipeSha256="0"*64)),"Review pin mismatch")
    q=run(p,dict(params,commit=publish(r)))
    run(p,dict(params,commit=publish(r)),"Choose a new asset")
    assert q["resultSha256"]==r["resultSha256"]
    # In-phase recordings should never incur an equal-power swell.
    coherent=p.add("coherent",tone(60000,hz=220))
    same=run(p,options(p,coherent,images=False))
    assert same["selected"]["curve"]!="equalPower"
    assert same["after"]["worstDb"]<1e-5
    # A 44.1 kHz mono recording at a non-integral period must carry the
    # signed rounding error to arrangement instead of claiming exact tempo.
    native=p.add("mono",tone(56000,rate=44100,hz=328,channels=1))
    opts=options(p,native,bpm=123,overlapFrames=3501,images=False)
    mono=run(p,opts)
    assert mono["frames"]==round(48000*120/123) and mono["grid"]["fitRate"]
    assert 0<abs(mono["grid"]["roundingFrames"])<.5
    assert all(l==r for l,r in samples(artifact(p.call,mono["files"]["result"])))
    q=run(p,dict(opts,commit=publish(mono,"monoLoop","monoEdit")))
    cfg=read(p.package/"examples/hall.json")
    cfg["music"]["bpm"]=123
    spec=dict(type="sample",file="monoEdit",beats=2)
    cfg["music"]["stems"]["drone"]["source"]=spec
    files=[dict(id="monoEdit",asset="monoEdit",sha256=q["resultSha256"])]
    reject("sample loop is off tempo",p.call,"plugin.cook",revision=p.rev,id="audio",
           sha256=p.sha,method="arrange",args=cfg,files=files,requestKey=key())
    spec.update(fitRate=True)
    reader=p.cook("arrange",cfg,files)["report"]["readers"][0]
    assert abs(reader["roundingErrorFrames"])<.01 and 0<abs(reader["semitones"])<.001
    # Maximal lag and position search must fit the ordinary script.run
    # budget. Frame mode has no implied score or rate change.
    upper=dict(asset=pin["asset"],sha256=p.sha,sourceSha256=pin["sha256"],frames=N,
               overlapFrames=8192,firstFrame=P,searchFrames=2048,bridgeFrames=768,images=False)
    over=run(p,upper)
    assert over["grid"] is None and abs(over["firstFrame"]-P)<=2048 and over["frames"]==N
    assert len(over["ranked"])==12
    return dict(opposite=bridge,coherent=summarize(same),mono44100=summarize(mono),monoReader=reader,
        searched=summarize(over),guarded=["short handle","short source","ambiguous time","unverified source",
            "excessive lag","review mismatch","asset collision","off-grid reader"])

def main():
    args.out.mkdir(parents=True)
    build=g18.fingerprint(args)
    report=dict(kit=g18.sha(KIT),fixture=g18.sha(LAB/"source.wav"),
                host=build["engine"],player=build["player"],sdk=build.get("sdk"),
                resources={k:v for k,v in build["resourceFiles"].items()
                           if "audio" in k and (k.startswith("web/") or k.startswith("tools/"))})
    for name,fn in (("audition",live),("edit",native)):
        if args.stage and args.stage!=name:
            continue
        print("Testing",name,flush=True)
        with tempfile.TemporaryDirectory(dir=args.out) as d:
            p=Project(Path(d),package=args.package,binary=args.engine)
            report.update(package=p.sha)
            report[name]=fn(p)
            save(args.out/"report.json",report)
        print("Passed",name,flush=True)

if __name__=="__main__":
    main()
