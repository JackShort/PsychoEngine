"""Black-box clock, replay, readonly FFI, offline and browser checks.
python3 -B tests/sound-cursors.py target/sound-proof --browser --long
"""
from array import array
import argparse
import json
import math
from pathlib import Path
import struct
import subprocess
import sys
import wave
from gpu_fixture import Client, root, record, build, key, digest

RATE = 22050
FRAMES = RATE*30
AUDIO = dict(cues=dict(line=dict(file="recording",caption="Count",bus="dialogue"),
                       note=dict(graph="tone",pitch=.75)),
             graphs=dict(tone=dict(duration=.5,bus="effects",
                                    nodes=[dict(id="source",type="oscillator",hz=480)])))
CONTROL = {
    1: ("play",dict(cue="line")),
    32: ("pause",{}),
    40: ("seek",dict(sourceSample=RATE)),
    46: ("resume",{}),
    65: ("rate",dict(rate=1.5)),
    90: ("seek",dict(sourceSample=66200)),
    117: ("rate",dict(rate=.5)),
    139: ("stop",{}),
    141: ("play",dict(cue="line",sourceSample=FRAMES-500,loop=True)),
    151: ("stop",{}),
}
WATCH = """return {onTick(c){
  const cursor=c.soundCursor("narrator")
  if(c.tick>1&&(!cursor||cursor.tick!==c.tick))throw new Error("behavior clock")
  if(c.tick===32&&cursor.sourceSample!==11392)throw new Error("behavior barrier")
}}"""


def token(name):
    out = 2166136261
    for b in name.encode():
        out=((out ^ b)*16777619)&0xffffffff
    return out


def guest(oob=False):
    grants=["channel.write","audio.read"]
    manifest=dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
                  imports=["psy_v2.sound_cursor","psy_v2.publish"],capabilities=grants,
                  limits=dict(fuel=10000,memoryPages=1,hostCalls=4,outputs=2),
                  simulation=dict(systems=["postPhysics"],channels=dict(position=dict(maxBytes=48))))
    wat=f"""(module
    (import "psy_v2" "sound_cursor" (func $read (param i32 i32 i32 i32 i32)(result i32)))
    (import "psy_v2" "publish" (func $send (param i32 i32 i32 i32 i32)(result i32)))
    (memory (export "memory") 1)
    (func (export "step") (param i32) (result i32)
      i32.const {token('absent')} i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $read
      if unreachable end
      i32.const {token('narrator')} i32.const {65520 if oob else 0} i32.const 0 i32.const 0 i32.const 0 call $read
      i32.const 1 i32.ne if unreachable end
      i32.const {token('position')} i32.const 0 i32.const 48 i32.const 0 i32.const 0 call $send drop
      i32.const 0))"""
    return dict(id="meter",wat=wat,manifest=manifest,grants=sorted(grants))


def write_wav(path):
    path.parent.mkdir(exist_ok=True)
    # 72 independently placed, alternating tone and rest pairs at 22.05 kHz.
    samples=array("h",(int(4600*math.sin(math.tau*(350+int(i*72/FRAMES)%9*20)*i/RATE))
        if (i*72)%FRAMES<FRAMES*.52 else 0 for i in range(FRAMES)))
    if sys.byteorder!="little":
        samples.byteswap()
    with wave.open(str(path),"wb") as f:
        f.setparams((1,2,RATE,0,"NONE",""))
        f.writeframes(samples.tobytes())


def author(c,rev,sdk=True):
    actions = []
    for t,(act,options) in CONTROL.items():
        actions.append((t,dict(instance="narrator",action=act,**options)))
    actions.extend([(1,dict(instance="full",cue="line",bus="ui",gain=0.08)),
                    (5,dict(instance="bell",cue="note",loop=True)),
                    (9,dict(instance="bell",action="pause")),
                    (15,dict(instance="bell",action="seek",sourceSample=23100)),
                    (17,dict(instance="bell",action="rate",rate=1.125)),
                    (20,dict(instance="bell",action="resume")),
                    (48,dict(instance="bell",action="stop"))])
    code="""return {step(f){
      if(f.soundCursor('absent')!==null)throw new Error("missing cursor")
      const prior=f.soundCursor('narrator')
      if(prior){
        prior.sourceSample=-1
        if(f.soundCursor('narrator').sourceSample<0)throw new Error('mutable copy')
      }
      const sounds=[]
    """
    for t,options in actions:
        if sdk:
            if "cue" in options:
                cue=options.pop("cue")
                call=f'f.sound("{cue}",{json.dumps(options)})'
            else:
                instance,command=options.pop("instance"),options.pop("action")
                call=f'f.soundControl("{instance}","{command}",{json.dumps(options)})'
        else:
            call=f'sounds.push({json.dumps(options)})'
        code+=f"if(f.tick==={t}){call}\n"
    code += """return {state:{clock:f.soundCursor("narrator"),bell:f.soundCursor("bell")},sounds}
    }}"""
    ops=[dict(op="game.set",field="play.audio",value=AUDIO),
         dict(op="script.set",id="game",source=code)]
    if sdk:
        sdkdef=dict(version=1,behaviors={"meter":dict(script="watch")})
        ops.extend([dict(op="game.set",field="play.sdk",value=sdkdef),
                    dict(op="script.set",id="watch",source=WATCH),
                    dict(op="create",id="listener",at=[0,1,0],components={
                        "Driver":{"bindings":{"meter":{"module":"meter"}}}})])
    else:
        # Current blank templates opt into SDK behavior scheduling by default.
        ops.append(dict(op="game.set",field="play.sdk",value=None))
    return c("scene.patch",base=rev,ops=ops,requestKey=key())["revision"]


def check_guest(game,tick):
    row=game["soundCursors"]["narrator"]
    packet=game["extensions"]["meter"]["channels"]["position"]
    assert packet["tick"]==tick and packet["used"]==48 and len(packet["revision"])==64,packet
    flags=int(row["playing"])+2*int(row["paused"])+4*int(row["ended"])+8*int(row["loop"])
    if row["status"]=="stopped": flags+=16
    return struct.pack("<7If4I",1,tick,token("narrator"),token("line"),row["sourceSample"],RATE,
                    FRAMES,row["rate"],flags,row["generation"],row["revision"],row["sampleRemainder"]).hex()


def run(c,rev,long=False):
    recording=c("run.start",seat=0,revision=rev,requestKey=key())["run"]
    rows={}
    def move(start,end):
        step=c("run.step",run=recording,expectedTick=start,ticks=end-start,requestKey=key())
        assert step["tick"]==end,step
        game=c("play.inspect",run=recording)
        current=dict(tick=end,cursors=game["soundCursors"],prior=game["state"]["clock"],digest=step["digest"],
                     expectedGuest=check_guest(game,end))
        assert rows.setdefault(end,current)==current
        return current
    ticks=[1,2,3,5,8,9,15,17,20,22,31,32,33,40,45,46,48,65,89,90,91,117,139,141,143,151,152,180]
    if long:ticks+=[1800,1801]
    previous=0
    for tick in ticks:
        now=move(previous,tick)
        previous=tick
        voice=now["cursors"]["narrator"]
        if tick==1:
            assert now["prior"] is None
        elif tick not in CONTROL:
            assert voice==now["prior"]
        else:
            assert now["prior"]["tick"]==tick
        if tick==40:
            snap=c("run.snapshot",run=recording,expectedTick=40,requestKey=key())["snapshot"]
        full=now["cursors"]["full"]
        assert full["sourceSample"]+full["sourceFraction"]==(tick-1)*367.5
        assert full["ended"]==(tick==1801)
    def cursor(tick,name="narrator"):
        return rows[tick]["cursors"][name]
    def position(tick,name="narrator"):
        v=cursor(tick,name)
        return v["sourceSample"]+v["sourceFraction"]
    assert position(2)==367.5 and position(3)==735
    assert position(32)==position(33)==31*367.5 and cursor(32)["paused"]
    assert position(40)==position(45)==position(46)==RATE
    assert cursor(40)["paused"] and cursor(46)["playing"]
    assert position(89)==RATE+(19+24*1.5)*367.5
    assert position(90)==66200 and position(91)==66200+1.5*367.5
    assert position(139)==66200+(27*1.5+22*.5)*367.5 and cursor(139)["ended"]
    assert position(143)==235 and cursor(143)["loop"]
    assert cursor(141)["generation"]>cursor(139)["generation"]
    assert position(9,"bell")==2400
    assert position(15,"bell")==position(20,"bell")==23100
    assert position(22,"bell")==900
    c("run.restore",run=recording,snapshot=snap,expectedTick=ticks[-1],requestKey=key())
    move(40,180)
    c("run.seek",run=recording,tick=3,expectedTick=180,requestKey=key())
    move(3,180)
    return recording,list(rows.values())


def failure_checks(c,rev):
    # Each invalid attempt runs in a fresh revision. A trap must not leak
    # partially committed voices into inspection or advance the cursor.
    errors={}
    def refusal(id,current,count,ticks):
        job=c("run.start",seat=0,revision=current,requestKey=key())["run"]
        if ticks:
            c("run.step",expectedTick=0,ticks=ticks,run=job,requestKey=key())
        before=c("play.inspect",run=job)
        bad=c("run.step",expectedTick=ticks,ticks=1,run=job,requestKey=key())
        assert bad["tick"]==ticks and bad["failure"]["lastValidTick"]==ticks,bad
        after=c("play.inspect",run=job)
        assert after["soundCursors"]==before["soundCursors"] and len(after["soundCursors"])==count
        errors[id]=bad["failure"]["message"][:240]
    cases=[
        ("outside",dict(action="seek",sourceSample=FRAMES)),
        ("readOnly",dict(action="rate",rate=1,cursor={})),
        ("noTarget",dict(action="resume",instance="unknown")),
        ("speed",dict(action="rate",rate=0)),
    ]
    for name,command in cases:
        bad=dict(instance="narrator")|command
        source="""return {step(f){
          if(f.tick===1)return {sounds:[{cue:"line",instance:"narrator"}]}
          return {sounds:[BAD]}
        }}""".replace("BAD",json.dumps(bad))
        op=dict(op="script.set",id="game",source=source)
        patched=c("scene.patch",base=rev,ops=[op],requestKey=key())["revision"]
        refusal(name,patched,1,1)
        rev=patched
    out=c("plugin.install",base=rev,requestKey=key(),**guest(oob=True))["revision"]
    refusal("memory",out,0,0)
    assert "seek" in errors["outside"] and "rate" in errors["speed"],errors
    return c("plugin.install",base=out,requestKey=key(),**guest())["revision"],errors


def native_mix(c,run):
    result=c("audio.render",run=run,requestKey=key())
    report=result["report"]
    assert report["scheduled"]==2 and not report["dropped"]
    assert result["source"]["nonGraphCues"]=={"line":7},result["source"]
    segments=[(v["start"],v["end"],v["pitch"]) for v in report["voices"]]
    assert segments==[(4000,7200,.75),(16000,38400,1.125)],segments
    # Re-enter a committed loop 2 ticks after an interrupted seek. Its native
    # source is exactly at 900 frames, regardless of the 48 kHz output offset.
    cut=c("audio.render",run=run,fromTick=22,mix={"samples":1600},requestKey=key())
    ref=c("audio.render",mix={"samples":1600,"events":[dict(
        cue="note",sample=0,window=dict(sourceSample=900,rate=1.125,loop=True,untilSample=1600))]},
          requestKey=key())
    assert cut["report"]["digest"]==ref["report"]["digest"]
    assert cut["report"]["peak"]>0 and cut["report"]["clipped"]==0
    return dict(segments=segments,nonGraph=result["source"]["nonGraphCues"],
                samples=report["samples"],digest=report["digest"],seekDigest=cut["report"]["digest"])


def expected_voice(tick):
    if 1<=tick<32:return (tick-1)*367.5
    if 46<=tick<65:return RATE+(tick-46)*367.5
    if 65<=tick<90:return RATE+(19+1.5*(tick-65))*367.5
    if 90<=tick<117:return 66200+1.5*(tick-90)*367.5
    if 117<=tick<139:return 66200+(1.5*27+.5*(tick-117))*367.5
    if 141<=tick<151:return (FRAMES-500+(tick-141)*367.5)%FRAMES


def film_mix(c,project,build_id,recording):
    def shoot(name,first,end,start,**opts):
        return dict(id=name,camera="game",range=[first,end],startTick=start,**opts)
    ramp=dict(keys=[dict(frame=4,value=.5),dict(frame=8,value=1.5)],interpolation="linear")
    seq=dict(version=1,title="Clock check",fps=[4,1],aspect=[16,9],shutter=144,shots=[
        shoot("play",0,4,0),shoot("curve",4,8,60,tracks={"speed":ramp}),
        shoot("revisit",8,10,100,speed=.5),shoot("wrap",10,12,135)])
    setup=dict(sequence=seq,build=build_id,preset="review",recording=recording,width=160,height=90,
               outputs=["png","wav"],graph=dict(id="film-v1",stems=["dialogue"]),
               temporal=2,spatial=1,warmup=1)
    plan=c("film.plan",requestKey=key(),**setup)["id"]
    job=c("film.render",plan=plan,requestKey=key())["id"]
    while True:
        status=c("job.wait",job=job,timeoutMs=60000)
        if status["state"] not in ("running","queued"):break
    assert status["state"]=="succeeded",str(status)[:1100]
    assert c("film.verify",plan=plan)["valid"]
    cues=c("film.audio",plan=plan,view="cues",limit=64)
    assert cues["samples"]==144000 and cues["maxDriftSamples"]<=1
    rows=[e for e in cues["rows"] if e["cursor"]["instance"]=="narrator"]
    assert len(rows)==9,rows
    assert [(e["sample"],e["untilSample"]) for e in rows[:2]]==[(800,25600),(36800,48000)]
    assert {e["shot"] for e in rows}=={"play","curve","revisit","wrap"}
    for e in rows:
        v=e["cursor"]
        assert abs(expected_voice(e["takeTick"])-v["sourceSample"]-v["sourceFraction"])<1e-4,e
        assert (e["rateKeys"]>1)==(e["shot"]=="curve")
    stem=c("film.audio",plan=plan,stem="dialogue",limit=0)
    path=project/stem["path"]
    assert digest(path)==stem["sha256"]
    with wave.open(str(path),"rb") as f:
        assert (f.getnchannels(),f.getsampwidth(),f.getframerate(),f.getnframes())==(2,2,48000,144000)
        pcm=struct.unpack("<288000h",f.readframes(144000))[::2]
    def expected(sample):
        t=sample/800
        if t<60:tick=t
        elif t<120:tick=60+(t-60)*.5+(t-60)**2/120
        elif t<150:tick=100+.5*(t-120)
        else:tick=135+t-150
        value=expected_voice(tick)
        return value is not None and (value*72)%FRAMES<FRAMES*.52
    tested=0
    wrong=[]
    for i in range(80,len(pcm)-80,80):
        if expected(i-80)!=expected(i+79):continue
        peak=max(map(abs,pcm[i-40:i+40]))
        if (peak>400)!=expected(i):wrong.append((i,peak))
        tested+=1
    assert tested>1650 and len(wrong)==0,(len(wrong),wrong[:10])
    return dict(plan=plan,samples=stem["samples"],sha256=stem["sha256"],tested=tested,
                incorrect=len(wrong),drift=stem["maxDriftSamples"],voices=len(cues["rows"]),
                intervals=[(e["shot"],e["sample"],e["untilSample"],e["takeTick"],e["rateKeys"]) for e in rows])


def verify(args):
    folder=args.folder.resolve()
    folder.mkdir(parents=True,exist_ok=True)
    project=folder/"game"
    c=Client(args.engine.resolve(),folder/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c("project.create",path=str(project),template="blank",requestKey=key())
    opened=c("session.open",project=str(project),branch="main",
             capabilities=["read","stage","commit","execute","acquire"],requestKey=key())
    c.session=opened["session"]
    path="assets/recording.wav"
    write_wav(project/path)
    rev=c("asset.import",base=opened["revision"],path=path,id="recording",settings={"cue":"line"},
          author="local clock test",distribute=True,license="original generated tones",requestKey=key())["revision"]
    args0=guest()
    try:
        c("plugin.install",base=rev,requestKey=key(),**{**args0,"grants":["channel.write"]})
        assert False
    except RuntimeError as e:
        assert "audio.read" in str(e) or "grant" in str(e),e
    rev=c("plugin.install",base=rev,requestKey=key(),**args0)["revision"]
    plain=author(c,rev,False)
    _,legacy=run(c,plain)
    plain,failures=failure_checks(c,plain)
    rev=author(c,plain,True)
    current,rows=run(c,rev,args.long)
    for l,r in zip(legacy,rows):
        assert l["cursors"]==r["cursors"] and l["prior"]==r["prior"]
    info=dict(rows=rows,engine=digest(args.engine),recording=digest(project/path),
              refusals=failures,native=native_mix(c,current))
    if args.browser or args.build_only or args.film:
        info.update(build(c,project,rev,c("plugin.inspect")))
    record(folder/"sound.json",info)
    if args.film:
        recording=c("run.recording",run=current)["recording"]
        info["film"]=film_mix(c,project,info["build"],recording)
        record(folder/"sound.json",info)
    print(json.dumps({k:v for k,v in info.items() if k!="rows"}))
    if args.browser:
        subprocess.run(["node","tests/sound-cursors.mjs",str(folder)],check=True,cwd=root)


if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("folder",type=Path)
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    p.add_argument("--long",action="store_true")
    p.add_argument("--browser",action="store_true")
    p.add_argument("--build-only",action="store_true")
    p.add_argument("--film",action="store_true")
    verify(p.parse_args())
