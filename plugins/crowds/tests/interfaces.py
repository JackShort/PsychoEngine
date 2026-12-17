"""Observe one installed movement problem via public CLI, Psychoscript and MCP."""
from common import *
import subprocess


def check(p):
    params=dict(id="crowds",case=dict(ticks=63,entities=[actor(1,[0,.9,0]),actor(2,[1.2,.9,0])],calls=[
        request(1,"configure",group=1,limits=[2.1,6,6,.06]),
        request(1,"formation",group=1,columns=2),
        request(1,"move",group=1,destination=[.6,.9,6],stamp=17),
        request(62,"trace",id=2),request(63,"inspect",group=1)]))
    native=p.call("plugin.run",**params)["report"]
    scripted=p.call("script.run",source='''const {report}=await call("plugin.run",ctx.input)
return {digest:report.stateDigest,member:report.methods[3].result,group:report.methods[4].result}''',
        requestKey="api",input=params)["result"]
    requests=[
        dict(jsonrpc="2.0",id=1,method="initialize",params=dict(
            protocolVersion="2025-11-25",capabilities={},clientInfo=dict(name="crowds",version="1"))),
        dict(jsonrpc="2.0",method="notifications/initialized",params={})]
    for i,(method,args) in enumerate([("plugin_inspect",dict(id="crowds")),("plugin_run",params)],2):
        requests.append(dict(jsonrpc="2.0",id=i,method="tools/call",params=dict(name=method,
                             arguments=dict(session=p.session,**args))))
    mcp=subprocess.run([p.binary,"mcp","--tools","plugin"],cwd=p.temp,env=p.env,capture_output=True,
        input=''.join(json.dumps(x)+'\n' for x in requests),text=True,timeout=45,check=True)
    lines={x['id']:x for x in map(json.loads,mcp.stdout.splitlines()) if "id" in x}
    observed=lines[3]["result"]["structuredContent"]["report"]
    discovery=lines[2]["result"]["structuredContent"]
    assert native["stateDigest"]==scripted["digest"]==observed["stateDigest"]
    assert native["methods"]==observed["methods"]
    assert results(native)[3:]==[scripted["member"],scripted["group"]]
    assert scripted["member"]["order"]==17 and scripted["member"]["accepted"][2]>0
    assert discovery["gpuOrder"]==p.call("plugin.inspect",id="crowds")["gpuOrder"]
    return dict(interfaces=["CLI","MCP","Psychoscript"],gpu=discovery["gpuOrder"],**scripted)

if __name__=="__main__":
    with project() as p:print(json.dumps(check(p),indent=2))
