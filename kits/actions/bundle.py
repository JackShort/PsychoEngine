"""Rebuild the installable, source-pinned actions kit."""
from pathlib import Path
import json
base=Path(__file__).resolve().parent

def manifest():
    return dict(id="actions",version="1.0.0",engineApi=1,
        targets=["headless","web"],permissions=[],
        license="Original engine example. Permission granted to use, modify and distribute with games.",
        description="Bounded item reservations, ability costs, quest progress, interaction ranking and localized dialogue.",
        sdk=dict(libraries={"actions.rules":"actions.rules"},
                 scripts={"actions.rules":(base/"rules.venom").read_text()}))

if __name__=="__main__":
    (base/"1.0.0.json").write_text(json.dumps(manifest(),indent=2)+"\n")
