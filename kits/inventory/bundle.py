"""Rebuild the installable, source-pinned inventory kit."""
from pathlib import Path
import json
base=Path(__file__).resolve().parent
text=dict(type="string",maxLength=64)
count=dict(type="integer",minimum=0)

def event(**fields):
    return dict(type="object",properties=fields,required=sorted(fields))

def manifest():
    return dict(id="inventory",version="1.0.0",engineApi=1,
        targets=["headless","web"],permissions=[],requires=["saves@1"],
        license="Original engine example. Permission granted to use, modify and distribute with games.",
        description="Items in stacks, slot and weight capacity, equipment slots and transfers between declared holders.",
        sdk=dict(libraries={"inventory.rules":"inventory.rules"},
                 scripts={"inventory.rules":(base/"rules.venom").read_text()},
                 events={"inventory.changed":event(holder=text,item=text,delta=dict(type="integer"),count=count),
                         "inventory.equipped":event(holder=text,slot=text,item=text,previous=text),
                         "inventory.restored":event(holders=count)}))

if __name__=="__main__":
    (base/"1.0.0.json").write_text(json.dumps(manifest(),indent=2)+"\n")
