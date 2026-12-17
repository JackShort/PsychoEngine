"""CLI transport and content-addressed cook cache for the Psychoscript library.

Accepts a session-bound client with call(operation, **kwargs) and root, the local
project path. No Rust guest is needed to generate, prepare or place a plant.
"""
from hashlib import sha256
import json
import subprocess
from pathlib import Path
from time import perf_counter, monotonic_ns
from .surfaces import surface

ROOT = Path(__file__).resolve().parents[1]
LIB = (ROOT / "authoring/plants.psy").read_text()
BOOK = json.loads((ROOT / "presets/species.json").read_text())


def digest(obj):
    return sha256(json.dumps(obj, sort_keys=True, allow_nan=False,
                             separators=(",", ":")).encode()).hexdigest()


def save(path, value):
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_text(json.dumps(value, indent=2, allow_nan=False, ensure_ascii=False) + "\n")


class Workshop:
    def __init__(self, client, folder, book=None):
        self.client = client
        self.folder = Path(folder)
        self.book = BOOK if book is None else book
        self.cache = {}
        self.cooks = []
        self.surfaces = {}
        self.base = client.call("session.attach")["revision"]
        self.counter = 0

    def _program(self, operation, args):
        client = self.client
        if not all(hasattr(client,k) for k in ("binary", "session", "env", "temp")):
            return client.call(operation, **args)
        # The script commands accept a source filename in positional slot 1.
        # An explicit --args - passes an input envelope of any supported size.
        result = subprocess.run([client.binary, operation, "--args", "-"],
            input=json.dumps(dict(args,session=client.session),separators=(",",":"),allow_nan=False),
            cwd=client.temp,env=client.env,text=True,capture_output=True,timeout=360)
        if result.returncode:
            raise RuntimeError((operation, result.stdout[:1850], result.stderr[:600]))
        return json.loads(result.stdout)

    def run(self, code, data, prefix="plants", lib=LIB, *, background=False):
        self.counter += 1
        request = f"{prefix}/{self.base}/{self.counter}/{digest([lib,code,data])[:15]}"
        args = dict(source=lib+"\n"+code, input=data, maxSteps=20000000, heapMiB=128, requestKey=request)
        if not background:
            return self._program("script.run", args)["result"]
        queued = self._program("script.submit", dict(args, maxSteps=60000000))
        while True:
            done = self.client.call("job.wait", job=queued["id"], timeoutMs=120000)
            if done["state"] not in ("queued", "pending", "running"):
                break
        if done["state"] != "succeeded":
            raise RuntimeError(("vegetation.author_job", queued["id"], str(done.get("error"))[:700]))
        return done["result"]["result"]

    def materials(self, names=("bark", "broad", "frond")):
        for name in names:
            if name in self.surfaces:
                continue
            payload = surface(self.client.root, name)
            saved = self.client.call("asset.import", **payload, requestKey="surface/"+payload["id"],
                                     base=self.base)
            self.base = saved["revision"]
            self.surfaces[name] = payload["id"]
            save(self.folder / "materials" / (name+".json"), saved)
        return self.surfaces

    def search(self, **filters):
        return self.run("return vegetation.search(ctx.input.book,ctx.input.filters)",
                        dict(book=self.book, filters=filters))

    def lineage(self, records, revision):
        """Read the engine digest and verify actual bytes of each distinct input."""
        expected={}
        def remember(row):
            if not row.get("id"):
                return  # Inline geometry is included in the model.
            key=row["id"]
            if expected.setdefault(key,row["digest"])!=row["digest"]:
                raise ValueError("vegetation.mixed_asset " + key)
        for record in records:
            if not revision or not record.get("refs"):
                raise ValueError("vegetation.missing_cook")
            for kind,ref in record["refs"].items():
                if (ref["visual"].get("asset")!=ref["id"] or
                        ref["geometryHash"]!=record["geometry"].get(kind)):
                    raise ValueError("vegetation.mismatched_asset " + kind)
                remember(ref)
                for source in ref.get("inputs",[]):
                    remember(source)
        # An invocation key is a transport receipt, never a seed. Recheck the
        # content even after a prior successful read at the very same revision.
        result={}
        ids=sorted(expected)
        for offset in range(0,len(ids),24):
            batch=ids[offset:offset+24]
            checks=self.run("""
const checks=[]
for(const id of ctx.input.ids){
   const data=await call("asset.inspect",{revision:ctx.input.revision,id,verify:true})
   checks.push({id:data.id,digest:data.asset.digest,sha256:data.sha256,bytes:data.asset.bytes})
}
return checks""",dict(ids=batch,revision=revision),"verify-"+str(monotonic_ns()),lib="")
            if [row["id"] for row in checks]!=batch:
                raise ValueError("vegetation.incomplete_asset_verification")
            for row in checks:
                key=row.pop("id")
                if row["digest"]!=expected[key]:
                    raise ValueError("vegetation.stale_asset "+key+" expected "+expected[key]+" got "+row["digest"])
                if len(row.get("sha256",""))!=64:
                    raise ValueError("vegetation.unverified_asset "+key)
                result[key]=row
        return result

    def prepared(self, record, *, revision=None):
        """Resolve a saved specimen without importing or regenerating it."""
        self.lineage([record], record["revision"] if revision is None else revision)
        return record

    def generate(self, item, *, dry_run=False, repeat=False, **options):
        start = perf_counter()
        data = dict(book=self.book, item=item, options=options)
        inspect = """
const {book,item,options}=ctx.input
const recipe=vegetation.species(book,item)
const plant=vegetation.generate(recipe,options)
return {...vegetation.summary(plant,{skeleton:true}),recipe}
"""
        # Only retry stateless geometry inspection, never a write. Very
        # large crowns use the SDK's bounded background authoring budget.
        try:
            planned = self.run(inspect, data, "inspect")
        except RuntimeError as exc:
            if "StepExceeded" not in str(exc):
                raise
            planned = self.run(inspect, data, "inspect-max", background=True)
        identity = digest([LIB, planned["recipe"], options,
                           {key:self.surfaces.get(key) for key in planned["stats"]["textureRefs"]}])
        name = "veg-" + identity[:15]
        if dry_run:
            return dict(planned, dryRun=True, key=identity)
        if not repeat and identity in self.cache:
            record = self.cache[identity]
            # Detect an out-of-session terrain/model rollback before reuse.
            self.prepared(record, revision=self.base)
            self.cooks.append(dict(key=identity, name=name, cached=True, ms=(perf_counter()-start)*1000))
            return record
        missing = set(planned["stats"]["textureRefs"]) - self.surfaces.keys()
        if missing:
            raise ValueError("vegetation.missing_surface " + str(sorted(missing)))
        script = """
const {book,item,options,surfaces,id,repeat}=ctx.input
const recipe=vegetation.species(book,item)
const plant=vegetation.generate(recipe,options)
return await vegetation.prepare(plant,{base:ctx.revision,id,surfaces,dryRun:repeat})
"""
        made = self.run(script, dict(data, surfaces=self.surfaces, id=name + ("-repeat" if repeat else ""), repeat=repeat), "cook",
                        background=planned["stats"]["vertices"]>11600)
        hashes = {k: v["geometryHash"] for k, v in made["refs"].items()}
        if repeat:
            assert self.base == self.client.call("session.attach")["revision"]
            return hashes
        self.base = made["revision"]
        record = dict(planned, key=identity, name=name, revision=self.base,
                      refs=made["refs"], geometry=hashes)
        self.cache[identity] = record
        self.cooks.append(dict(key=identity, name=name, cached=False, ms=(perf_counter()-start)*1000))
        save(self.folder / "models" / (name+".json"), record)
        return record

    def stats(self):
        models = list(self.cache.values())
        textures = {key: json.loads((self.folder / "materials" / (key+".json")).read_text())
                    ["diff"][0]["after"]["bytes"] for key in self.surfaces}
        return dict(revision=self.base, materials=self.surfaces,
                    textureBytes=sum(textures.values()), surfaceBytes=textures,
                    totalCooks=len(self.cooks), reusableModels=len(models),
                    cacheHits=sum(int(row["cached"]) for row in self.cooks),
                    meshBytes=sum(s["stats"]["meshBytes"] for s in models),
                    animationBytes=sum(s["stats"]["animationBytes"] * len(s["parts"]) for s in models),
                    fineTriangles=sum(s["stats"]["triangles"] for s in models), cooks=self.cooks)


def visuals(plant):
    return {kind: ref["visual"] for kind, ref in plant["refs"].items()}
