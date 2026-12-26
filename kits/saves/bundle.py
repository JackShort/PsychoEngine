"""Rebuild the installable, source-pinned saves kit."""
from pathlib import Path
import json
base=Path(__file__).resolve().parent
text=dict(type="string",maxLength=64)
count=dict(type="integer",minimum=0)

def event(**fields):
    return dict(type="object",properties=fields,required=sorted(fields))

def manifest():
    stored=event(slot=text,serial=count,tick=count,bytes=count)
    return dict(id="saves",version="1.1.0",engineApi=1,
        targets=["headless","web"],permissions=[],
        license="Original engine example. Permission granted to use, modify and distribute with games.",
        description="Named save slots with versioned sections, size limits, migrations and portable documents.",
        sdk=dict(libraries={"saves.slots":"saves.slots"},
                 scripts={"saves.slots":(base/"slots.venom").read_text()},
                 events={"saves.written":stored,"saves.imported":stored,
                         "saves.loaded":event(slot=text,serial=count,tick=count),
                         "saves.deleted":event(slot=text)}))

if __name__=="__main__":
    (base/"1.1.0.json").write_text(json.dumps(manifest(),indent=2)+"\n")
