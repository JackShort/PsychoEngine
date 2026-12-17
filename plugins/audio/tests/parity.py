"""Hash every output byte of the native cook and a fresh import-free Wasm instance."""
import argparse
import subprocess
import zlib
from agent import *

def invoke(method, args, files):
    meta = dict(version=1, method=method, args=args, files=[
        dict(id=k,bytes=len(v),mime="application/json" if k=="recipe" else "audio/wav",sha256=digest(v))
        for k,v in files.items()])
    head = json.dumps(meta, separators=(",", ":")).encode()
    packet = struct.pack("<I",len(head)) + head + b"".join(files.values())
    native = subprocess.check_output([CACHE/"release/examples/cook"], input=packet)
    wasm = subprocess.check_output(["node", PLUGIN/"tests/cook.mjs", CACHE/"package/bin/cook.wasm"], input=packet)
    if native != wasm:
        i = next((i for i,(x,y) in enumerate(zip(native,wasm)) if x!=y), -1)
        raise AssertionError((i,len(native),len(wasm),native[i:i+100],wasm[i:i+100]))
    n,=struct.unpack("<I",native[:4])
    doc=json.loads(native[4:4+n])
    assert doc["version"]==1
    if "error" in doc:
        raise ValueError(doc["error"])
    result={}
    at=4+n
    for item in doc["files"]:
        count=item["bytes"]
        data=native[at:at+count]
        at+=count
        result[item["id"]]=data
    assert at==len(native)
    return doc["report"],result,digest(native)

def png(data):
    assert data.startswith(b"\x89PNG\r\n\x1a\n")
    p=8
    payload=bytearray()
    while p<len(data):
        n,tag=struct.unpack(">I4s",data[p:p+8])
        blob=data[p+8:p+8+n]
        crc,=struct.unpack(">I",data[p+8+n:p+12+n])
        assert crc==zlib.crc32(tag+blob)
        if tag==b"IHDR":
            w,h,bits,kind,*_=struct.unpack(">II5B",blob)
            assert (w,bits,kind)==(960,8,3)
        elif tag==b"IDAT":
            payload.extend(blob)
        p+=12+n
    raw=zlib.decompress(payload)
    assert len(raw)==(w+1)*h and len(set(raw))>8 and tag==b"IEND"
    return [w,h]

def measure(data):
    with wave.open(io.BytesIO(data),"rb") as audio:
        n=audio.getnframes()
        assert audio.getnchannels()==2 and audio.getframerate()==48000
        values=struct.unpack(f"<{2*n}h",audio.readframes(n))[::2]
        rising=[i+a/(a-b) for i,(a,b) in enumerate(zip(values,values[1:]))
                if n//10<i<9*n//10 and a<=0<b]
        return dict(frames=n,hz=48000*(len(rising)-1)/(rising[-1]-rising[0]))


def chain():
    effects=[
        dict(id="first",op="split",input="left",at=8100,right="second"),
        dict(id="flipped",op="reverse",input="second"),
        dict(id="glue",op="concat",inputs=["first","flipped"]),
        dict(id="bridge",op="splice",input="glue",start=1200,end=2600,insert="right"),
        dict(id="dual",op="layer",layers=[
            dict(input="bridge",pan=-0.2),dict(input="right",at=377,gainDb=-4.4,pan=0.72)]),
        dict(id="fade",op="fade",input="dual",fadeIn=480,fadeOut=1100),
        dict(id="cross",op="crossfade",left="fade",right="first",frames=800,curve="equalPower"),
        dict(id="low",op="filter",input="cross",kind="lowpass",hz=2222),
        dict(id="band",op="eq",input="low",kind="lowShelf",hz=410,db=5.5),
        dict(id="up",op="gain",input="band",db=-1),
        dict(id="color",op="distort",input="up",driveDb=5.4,mix=0.6),
        dict(id="tame",op="compress",input="color",thresholdDb=-16.7,ratio=2.2),
        dict(id="echo",op="delay",input="tame",delayMs=31.71,feedback=0.53,tailFrames=3000,pingPong=True)]
    files={"left":tone(16000,44100,320,1,True),"right":tone(3200,24000,490)}
    return effects,files

def run():
    summary={}
    operators=read(PLUGIN/"examples/chord.json")
    about,files,summary["describe"]=invoke("describe",{}, {})
    assert not files and about["examples"]["generated"]==operators
    for title,args,sources in [
        ("chord",operators,{}),
        ("loop",read(PLUGIN/"examples/loop.json"),{"take":tone(rich=True)})
    ]:
        plan,products,_=invoke("validate",args,sources)
        assert not products
        report,media,h=invoke("edit",args,sources)
        assert report["plan"]==plan["plan"]
        assert report["recipeSha256"]==digest(media["source"])==plan["recipeSha256"]
        assert png(media["waveform"])==png(media["spectrogram"])==[960,527]
        saved=dict(sources,recipe=media["source"])
        again,duplicate,h2=invoke("edit",{},saved)
        assert h==h2 and duplicate==media and again==report
        undo,previous,_=invoke("edit",dict(revision="prior",output=report["compare"]),saved)
        assert undo["parentHash"]==digest(saved["recipe"])
        assert previous["result"]==media["before"]
        redo,reapplied,_=invoke("edit",dict(revision="redo",output=report["output"]),
                            dict(sources,recipe=previous["source"]))
        assert redo["parentHash"]==digest(previous["source"])
        assert reapplied["result"]==media["result"]
        summary[title]=dict(packet=h, products={k:digest(v) for k,v in media.items()})
        print(title,"verified",flush=True)

    hall=read(PLUGIN/"examples/hall.json")
    sources=dict(waltz=tone(44100,44100,440))
    hall["music"]["stems"]["bells"]["source"]=dict(type="sample",file="waltz",beats=2)
    score,documents,summary["arrange"]=invoke("arrange",hall,sources)
    pinned=dict(**sources,recipe=documents["source"])
    other,_,_=invoke("arrange",{},pinned)
    assert other==score
    assert score["budget"]["voices"]==3 and score["readers"][0]["readerFrames"]==48000

    tone_src=tone(24000)
    summary["independence"]={}
    for op,control,settings in [("pitch","semitones",(-12,7,12)),("stretch","factor",(0.5,1.5))]:
        for v in settings:
            spec=dict(revision="independent",images=False,steps=[dict(input="tone",id="out",op=op,**{control:v})])
            report,media,h=invoke("edit",spec,{"tone":tone_src})
            reading=measure(media["result"])
            target=440*2**(v/12) if op=="pitch" else 440
            expected=24000 if op=="pitch" else round(24000*v)
            assert abs(reading["hz"]-target)<1 and reading["frames"]==expected
            summary["independence"][f"{op} {v}"]=dict(**reading,packet=h,targetHz=target)
    print("pitch and stretch verified",flush=True)


    effects,files=chain()
    report,clips,h=invoke("edit",dict(revision="parallel",steps=effects),files)
    summary["effects"]=h
    compared,_,summary["compare"]=invoke("analyze",dict(output="after",compare="before"),
                                        dict(after=clips["result"],before=clips["before"]))
    assert compared["difference"]==report["difference"]
    try:
        invoke("validate",dict(revision="bad",steps=[{"id":"a","op":"reverse","input":"a"}]),files)
        raise AssertionError("cycle succeeded")
    except ValueError as error:
        assert "cyclic" in str(error)
    return summary

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--out",type=Path,default=CACHE/"parity.json")
    path=cli.parse_args().out
    report=run()
    save(path,report)
    print("matched all native and wasm bytes",path)

