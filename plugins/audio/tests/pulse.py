"""Propagated one-shots use the same sample clock as music and simulation."""
from arrange import *

GAME = """
return {step(f){
    const hall = useLibrary("hall")
    const options = {
        listener:{at:[2,1,0],room:"nave"},
        sources:{organ:{trigger:f.tick===3||f.tick===20,offsetSamples:799}}
    }
    return {state:{audio:hall.step(f,f.state.audio,options)}}
}}
"""

def play(p):
    c=p.call
    settings=read(p.package/"examples/hall.json")
    del settings["music"]
    e=settings["acoustics"]["emitters"]["organ"]
    e.update(pulse=True,tailMs=100)
    def invalid(msg,files):
        reject(msg,c,"plugin.cook",revision=p.rev,id="audio",method="arrange",sha256=p.sha,
               args=settings,files=files,requestKey=key())
    invalid("pulse emitter needs a WAV sample",[])
    files=[p.add("ring",tone(4410,44100,880))]
    e["source"]=dict(type="sample",file="ring")
    e["tailMs"]=-1
    invalid("tailMs",files)
    e["tailMs"]=100
    install(p,settings,files)
    ops=[dict(op="script.set",id="game",source=GAME),
         dict(op="terrain.configure",value={"form":"void","water":"dry"})]
    p.rev=c("scene.patch",base=p.rev,ops=ops,requestKey=key())["revision"]
    run=c("run.start",revision=p.rev,requestKey=key())["run"]
    at=0
    observations={}
    for tick in [1,3,4,16,20,21,33,38]:
        step=c("run.step",run=run,expectedTick=at,ticks=tick-at,requestKey=key())
        assert step["tick"]==tick and not step.get("error"),step
        at=tick
        observations[at]=c("play.inspect",run=run)["state"]["audio"]["sources"]["organ"]
    rendered=c("audio.render",run=run,requestKey=key())
    data=read_wave(c,rendered)
    report=rendered["report"]
    cnt=report["continuous"]
    save(p.out/"summary.json",dict(observations=observations,report=report))
    assert cnt["starts"]==cnt["stops"]==2 and cnt["dropped"]==0,cnt
    assert not report["clipped"]
    pcm=struct.unpack("<"+"hh"*report["samples"],data[44:])
    arrivals=[]
    for tick in (3,20):
        sent=tick*800+799
        due=sent+round(2*48000/343)
        end=due+4800+4800
        event=dict(on=True,sent=sent,sample=due,adjustment=0)
        assert observations[tick]["queue"]==[event]
        assert observations[tick+1]["last"]==event
        assert observations[tick+1]["end"]==end
        assert observations[tick+13]["last"]==dict(on=False,natural=True,sample=end)
        first=sent+next(i//2 for i,x in enumerate(pcm[2*sent:]) if x)
        assert due<=first<=due+32,(first,due)
        assert not any(pcm[2*(end+240):2*(end+880)])
        assert max(map(abs,pcm[2*(due+4800):2*end]))>1, "missing room return"
        arrivals.append(dict(sent=sent,due=due,first=first,end=end))
    result=dict(package=p.sha,engineSha256=fingerprint(c.binary),sampleRate=48000,
                sourceRate=44100,wav=digest(data),starts=cnt["starts"],stops=cnt["stops"],
                drops=cnt["dropped"],arrivals=arrivals)
    save(p.out/"report.json",result)
    print("verified",arrivals)

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--engine",type=Path,default=ENGINE/"target/release/engine")
    cli.add_argument("--package",type=Path,default=CACHE/"package")
    cli.add_argument("--out",type=Path,required=True)
    args=cli.parse_args()
    play(Project(args.out,package=args.package,binary=args.engine))
