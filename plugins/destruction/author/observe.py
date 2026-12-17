"""Query a running project's committed Destruction snapshot using script.run."""
import json
from pathlib import Path
import subprocess
from uuid import uuid4

SOURCE=Path(__file__).with_suffix(".psy").read_text()
SHARED=SOURCE[SOURCE.index("function destructionCounters("):]
ACTIONS=("profile","events","members","connections","pending","describe")


def observe(call,run=None,target=None,op="profile",**fields):
    args={k:v for k,v in dict(run=run,target=target,op=op,**fields).items() if v is not None}
    # A new read has to see a new tick, even when the arguments did not change.
    return call("script.run",source=SOURCE,input=args,requestKey="observe/"+uuid4().hex)["result"]


def client(binary,session,*,env=None,cwd=None):
    def call(method,**opts):
        payload=json.dumps(dict(session=session,**opts),separators=(",",":"),allow_nan=False)
        proc=subprocess.run([binary,method,payload if method=="script.run" else "-"],
                input=None if method=="script.run" else payload,text=True,capture_output=True,
                timeout=120,env=env,cwd=cwd)
        if proc.returncode:
            raise RuntimeError(f"{method} failed. "+(proc.stdout or proc.stderr)[:600])
        return json.loads(proc.stdout)
    return call
