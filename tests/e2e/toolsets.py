"""Two independent catalog selections with a compact reconnecting MCP bridge."""
import argparse, json, os, sqlite3, subprocess, sys, tempfile
from contextlib import closing
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"scripts"))
from author import Client, root

class Bridge:
    def __init__(self,c,s=None):
        self.p=subprocess.Popen([c.binary,"mcp"]+(["--session",s] if s else []),cwd=root,env=c.env,
            stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
        self.id=0;self.changes=0
        assert self.rpc("initialize",{})["capabilities"]["tools"]["listChanged"]
    def rpc(self,op,data):
        self.id+=1
        self.p.stdin.write(json.dumps(dict(jsonrpc="2.0",id=self.id,method=op,params=data))+"\n");self.p.stdin.flush()
        while True:
            r=json.loads(self.p.stdout.readline())
            if r.get("method")=="notifications/tools/list_changed":
                self.changes+=1
                continue
            assert r.get("id")==self.id and "result" in r,r
            return r["result"]
    def catalog(self,session=None):
        p={"_meta":{"engine/session":session}} if session else {}
        return {t["name"]:t for t in self.rpc("tools/list",p)["tools"]}
    def use(self,op,s,**a):
        return self.rpc("tools/call",dict(name="call",arguments=dict(session=s,name=op,args=a)))["structuredContent"]
    def close(self):
        self.p.stdin.close();self.p.wait(timeout=10)
        assert self.p.returncode==0

def test(binary):
    with tempfile.TemporaryDirectory(dir=root/"target",prefix="toolsets-") as folder:
        tmp=Path(folder)
        c=Client(binary,tmp/"state")
        project=tmp/"game"
        created=c("project.create",path=str(project),template="blank",requestKey="blank")
        first=c("session.open",project=str(project),requestKey="alpha",capabilities=["read"])["session"]
        second=c("session.open",project=str(project),requestKey="beta")["session"]
        link=Bridge(c)
        try:
            compact=link.catalog()
            assert len(compact)==8 and "call" in compact
            domains=link.use("toolset.list",first)
            names={n["domain"] for n in domains["domains"]}
            assert {"geometry","ui","runtime","toolset"}<=names
            alternate="network" if "network" in names else "runtime"
            selected=link.use("toolset.load",first,domains=["geometry"],requestKey="one")
            assert selected["loaded"]==["geometry"]
            direct=link.catalog()
            assert "geometry_generate" in direct and link.changes==1
            api=link.rpc("tools/call",dict(name="geometry_generate",arguments=dict(session=first,
                base=created["revision"],recipe={},id="denied",requestKey="write")))
            assert api["isError"] and "capability_denied" in api["content"][0]["text"],api
            active=c("toolset.schemas",session=first,limit=128)
            assert '\ngeometry.generate {"base": str' in "\n"+active["declarations"]
            assert "runtime.query" not in active["declarations"]
            first_schema=next(r for r in active["rows"] if r["name"]=="geometry.generate")
            assert first_schema["inputSchema"]==direct["geometry_generate"]["inputSchema"]
            assert not first_schema["permitted"] and active["grants"]==["read"]
            via_ps=c("script.run",session=second,source="""@deterministic
pub fn run(_s: str, _i: str) -> Result<str, str> {
    .Ok(r#"{"calls":[{"op":"toolset.load","args":{"domains":"$input.domains","requestKey":"net"}},{"op":"toolset.schemas","args":{}}],"return":{"names":"$calls.1.loaded","api":"$calls.1.declarations"}}"#)
}
""",input={"domains":[alternate]},requestKey="two")["result"]
            assert via_ps["names"]==[alternate] and alternate+"." in via_ps["api"]
            b=link.catalog(second)
            assert "geometry_generate" not in b and any(k.startswith(alternate+"_") for k in b)
            assert link.catalog(first)==direct
            link.use("toolset.unload",first,domains=["geometry"],requestKey="off")
            assert link.catalog()==compact and link.changes==2
        finally:
            link.close()
        reconnect=Bridge(c,second)
        try:
            assert reconnect.catalog()==b
            assert c("toolset.list",session=first)["loaded"]==[]
            # An older persisted catalog is the only simulated part of the test.
            db_path = project/".engine"/"venom.sqlite" if (project/".engine"/"venom.sqlite").exists() else project/".engine"/"journal.sqlite"
            with closing(sqlite3.connect(db_path)) as db, db:
                db.execute("update toolsets set schema='v0',domains=? where session=?",(json.dumps([alternate,"retired"]),second))
            assert c("toolset.list",session=second)["stale"] is True
            fresh=reconnect.use("toolset.refresh",second,requestKey="version")
            assert fresh["loaded"]==[alternate] and fresh["removed"]==["retired"] and not fresh["stale"]
            assert reconnect.catalog()==b
            print("PASS",len(domains["domains"]),"domains, geometry and",alternate,
                  "isolated across reconnect, permissions unchanged, stale cache refreshed")
        finally:
            reconnect.close()
if __name__=="__main__":
    p=argparse.ArgumentParser()
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    test(p.parse_args().engine.resolve())
