"""Rebuild the installable, source-pinned quest kit."""
from pathlib import Path
import json
base=Path(__file__).resolve().parent
text=dict(type="string",maxLength=64)
count=dict(type="integer",minimum=0)

def event(**fields):
    return dict(type="object",properties=fields,required=sorted(fields))

def manifest():
    return dict(id="quest",version="1.0.0",engineApi=1,
        targets=["headless","web"],permissions=[],requires=["saves@1"],
        license="Original engine example. Permission granted to use, modify and distribute with games.",
        description="Quests with ordered stages, counted objectives, prerequisites, failure, time limits and progress queries.",
        sdk=dict(libraries={"quest.rules":"quest.rules"},
                 scripts={"quest.rules":(base/"rules.venom").read_text()},
                 events={"quest.started":event(quest=text),
                         "quest.progress":event(quest=text,objective=text,count=count,target=count),
                         "quest.stage":event(quest=text,stage=text,next=text),
                         "quest.completed":event(quest=text,runs=count),
                         "quest.failed":event(quest=text,reason=text),
                         "quest.abandoned":event(quest=text),
                         "quest.restored":event(quests=count)}))

if __name__=="__main__":
    (base/"1.0.0.json").write_text(json.dumps(manifest(),indent=2)+"\n")
