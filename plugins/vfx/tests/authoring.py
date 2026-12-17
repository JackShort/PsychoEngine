"""Discovery, private candidate preview, and transaction integrity checks."""
from project import *
import subprocess

def mcp(p,topics=()):
    c=p.client
    with subprocess.Popen([c.binary,"mcp","--session",c.session,"--tools","plugin"],
            env=c.env,text=True,stdin=subprocess.PIPE,stdout=subprocess.PIPE) as proc:
        def rpc(method,params,seq):
            print(json.dumps(dict(jsonrpc="2.0",id=seq,method=method,params=params)),file=proc.stdin,flush=True)
            while True:
                packet=json.loads(proc.stdout.readline())
                if packet.get("id")==seq:
                    assert "error" not in packet,packet
                    return packet["result"]
        rpc("initialize",{"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"vfx-verification","version":"1"}},1)
        listing=rpc("tools/list",{},2)["tools"]
        methods={item["name"]:item for item in listing if item["name"].startswith("pkg_vfx__")}
        assert methods["pkg_vfx__report"]["_meta"]["engine/plugin"]["sha256"]==p.release
        request=dict(name="pkg_vfx__describe",arguments=dict(session=c.session,requestKey=key()))
        answer=rpc("tools/call",request,3)
        assert not answer["isError"],answer
        report=json.loads(answer["content"][0]["text"])
        assert report["sha256"]==p.release and "waterfall" in report["report"]["presets"]
        help_call=dict(name=request["name"],arguments=dict(session=c.session,requestKey=key(),args={"topic":"quickstart"}))
        guide=rpc("tools/call",help_call,7)
        assert not guide["isError"],guide
        example=json.loads(guide["content"][0]["text"])["report"]["details"]
        assert example["language"]=="psychoscript" and example["operation"]=="script.run"
        details={}
        for i,topic in enumerate(topics,8):
            call=dict(name=request["name"],arguments=dict(session=c.session,requestKey=key(),args={"topic":topic}))
            packet=rpc("tools/call",call,i)
            assert not packet["isError"],packet
            data=json.loads(packet["content"][0]["text"])
            assert data["sha256"]==p.release and data["report"]["topic"]==topic
            details[topic]=data["report"]["details"]
        for i,k in enumerate(["method","sha256","session"]):
            args=dict(request["arguments"])
            args[k]="other"
            failure=rpc("tools/call",dict(name=request["name"],arguments=args),4+i)
            assert failure["isError"]
        proc.stdin.close()
        assert proc.wait(10)==0
        return dict(available=list(methods),reported=report["report"],example=example,refusals=3,details=details)

def refusal(fn,pattern):
    try:fn()
    except RuntimeError as e:
        if pattern not in str(e): raise
        return pattern
    raise AssertionError("expected rejection: "+pattern)
def inspect(p):
    c=p.client
    current=c("plugin.documents",document="falls")["rows"][0]
    prior=current["digest"]
    links=[dict(id="source",document="falls")]
    record=write(p.out/"mcp.json",mcp(p))
    program="""const t=await studio().plugin('vfx')
const vfx=t.methods
const src=(await call("plugin.documents",{document:"falls"})).rows[0]
const plan=await vfx.validate({},[{id:"source",document:"falls"}])
return {methods:t.catalog.total,digest:plan.report.digest,source:src.digest,slots:plan.report.slots}"""
    answer=c("script.run",source=program,requestKey=key())
    assert answer["result"]["digest"]==prior
    reject=[]
    def patch(path,value):
        return p.cook("patch",dict(expected=prior,changes=[dict(path=path,value=value)]),links)
    reject.append(refusal(lambda:patch("emitters/drops/events/0/emit","drops"),"cyclic"))
    reject.append(refusal(lambda:patch("emitters/spray/capacity",3000),"capacity"))
    reject.append(refusal(lambda:patch("emitters/drops/spawn/rate/param","missing"),"undeclared parameter"))
    reject.append(refusal(lambda:p.cook("patch",dict(expected="stale"),links),"stale"))
    reject.append(refusal(lambda:c("plugin.cook",id="vfx",method="describe",sha256="0"*64,
                                    requestKey=key()),"SHA-256"))
    small=patch("emitters/spray/capacity",64)
    reject.append(refusal(lambda:p.bind(small,"old",True),"previous document digest"))
    candidate=p.bind(small,prior,True)
    assert candidate["dryRun"] and candidate["changes"]>=1
    assert c("session.attach")["revision"]==p.rev
    assert c("plugin.documents",document="falls")["rows"][0]==current
    write(p.out/"inspected.json",dict(ps=answer,refusals=reject,candidate=candidate))
    print("discovered",len(record["available"]),"refused",len(reject)+3,"dry run",candidate["tree"])
    return dict(id="vfx",document="falls",invocation=small["invocation"]["id"],
        source=small["files"]["source"]["id"],config=small["files"]["config"]["id"],expected=prior)
def preview(p,binding):
    c=p.client
    auth=json.loads((p.out/"author.json").read_bytes())
    spec=dict(build=auth["build"],gpuRanges=[dict(plugin="vfx",resource="counters",offset=0,bytes=96)],
              columns=3,resolution=[512,288],warmup=0)
    program="""const s=studio()
const [base,trial]=[ctx.input.base,ctx.input.candidate]
const a=await s.render.sweep(base)
const b=await s.render.sweep({...base,candidate:trial})
const c=await s.render.sweep({...base,series:[base.series[1]]})
return {a,b,c}"""
    spec["series"]=[]
    for flow in [.5,2]:
        samples=[dict(tick=1+round(t*60),label=f"flow {flow}   {t} s   {d} m",
                       camera=dict(eye=[0,1.55,d],target=[0,1.5,0],fov=56))
                     for t in [.25,1,3] for d in [3,12,40]]
        commands=[dict(action="input",tick=1,input={"low":1})] if flow==.5 else []
        spec["series"].append(dict(commands=commands,samples=samples))
    try:
        result=c("script.run",source=program,input=dict(base=spec,candidate={"bindings":[binding]}),requestKey=key())
    finally:
        c("render.close")
    rows=write(p.out/"sweep.json",result["result"])
    a,b,r=rows["a"],rows["b"],rows["c"]
    assert len(a["tiles"])==len(b["tiles"])==18 and len(r["tiles"])==9
    for left,right in zip(a["tiles"][-9:],r["tiles"]):
        assert left["digest"]==right["digest"] and left["sha256"]==right["sha256"]
    before=a["tiles"][-3]["checks"][0]["words"]
    after=b["tiles"][-3]["checks"][0]["words"]
    assert before[20]==288 and after[20]==64,(before,after)
    assert b["candidate"]["committed"] is False and c("session.attach")["revision"]==p.rev
    print("unchanged",p.rev,a["previews"],b["previews"])
if __name__=="__main__":
    p=Project(sys.argv[1],sys.argv[2])
    data=inspect(p)
    if "--browser" in sys.argv:
        preview(p,data)
