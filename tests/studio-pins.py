"""A camera can reference a previously built revision from a later script."""
import json
from engine_fixture import fixture

program = """
const {scene,film}=studio()
const shot={camera:"camera",tick:1,duration:.25}
const config={fps:24,resolution:[320,180]}
const initial=film.sequence([shot],config)
const a=await initial.estimate()
const change=await scene.update([{op:"game.set",field:"environment",value:{
  sun:[.78,.18,.42],sunStrength:.26,clouds:.53,vegetation:0,exposure:.7
}}])
const b=await film.estimate({...shot,...config})
const pinned=await initial.estimate()
const old=await film.sequence([shot],{...config,build:a.build}).estimate()
const byCall=await film.shot({...shot,...config}).estimate({build:a.build})
const explicit=await film.shot({...shot,...config,build:a.build,revision:a.revision}).estimate()
const rows=[a,b,pinned,old,byCall,explicit].map(x=>({revision:x.revision,build:x.build}))
return {change:change.revision,rows}
"""

with fixture("studio-pins") as (p, _):
    start = p.call("session.attach")["revision"]
    result = p.call("script.run", requestKey="pin", source=program)["result"]
    first, changed, *pinned = result["rows"]
    assert first["revision"] == start
    assert changed["revision"] == result["change"] != start
    assert changed["build"] != first["build"]
    assert all(row == first for row in pinned)
    p.call("script.run", requestKey="mismatch", input=first["build"],
           source='return await studio().film.shot({camera:"camera",revision:ctx.revision,build:ctx.input}).estimate()',
           reject="revision mismatch")
    assert p.call("session.attach")["revision"] == result["change"]
    print(json.dumps(dict(first=first["build"], second=changed["build"],
                          distinct=True, original=1+len(pinned), refusedMismatch=True), indent=2))
