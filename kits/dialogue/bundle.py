"""Rebuild the installable, source-pinned dialogue kit."""
from pathlib import Path
import json
base=Path(__file__).resolve().parent
text=dict(type="string",maxLength=64)
count=dict(type="integer",minimum=0)

def event(**fields):
    return dict(type="object",properties=fields,required=sorted(fields))

def manifest():
    return dict(id="dialogue",version="1.0.0",engineApi=1,
        targets=["headless","web"],permissions=[],requires=["saves@1","inventory@1","quest@1"],
        license="Original engine example. Permission granted to use, modify and distribute with games.",
        description="Branching dialogue with conditions and effects over flags, counters, inventories and quests.",
        sdk=dict(libraries={"dialogue.rules":"dialogue.rules"},
                 scripts={"dialogue.rules":(base/"rules.venom").read_text()},
                 events={"dialogue.opened":event(dialogue=text,node=text),
                         "dialogue.line":event(dialogue=text,node=text,turn=count),
                         "dialogue.chosen":event(dialogue=text,node=text,choice=text,next=text),
                         "dialogue.closed":event(dialogue=text),
                         "dialogue.restored":event(dialogue=text,node=text)}))

if __name__=="__main__":
    (base/"1.0.0.json").write_text(json.dumps(manifest(),indent=2)+"\n")
