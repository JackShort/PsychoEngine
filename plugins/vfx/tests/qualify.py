"""Recheck a named VFX fixture set before summarizing its results.

Runs offline after the public agent and browser tests. Only public response
fields, frame hashes and the release files enter this report.
"""
from argparse import ArgumentParser
from hashlib import sha256
import json
from pathlib import Path

def fingerprint(path):
    return sha256(path.read_bytes()).hexdigest()


def check_lights(root, folder, load, pin):
    for item in ["lamps","lamps/full-burst"]:
        entry=load(item+"/pins")
        assert all(pin[k]==entry[k] for k in ("sdk","engine","player","release")),item
    burst=load("lamps/full-burst/run")
    fuel=[h["postPhysics"]["fuel"] for h in burst["hooks"]]
    assert len(fuel)==3 and 0<max(fuel)<4_000_000
    assert burst["channels"]["lamps"]["used"]==16*64
    assert burst["channels"]["particles"]["used"]==2048*64
    stats=burst["methods"][-1]["result"]
    assert (stats["submitted"],stats["overCapacity"])==(16,2032)
    lights=load("lamps/native")
    commits={c["tick"]:c["digest"] for c in lights["commits"]}
    build=load("lamps/author")["build"]
    replay=load("lamps/lamp-restore")
    assert replay["digest"]==commits[4]
    assert replay["lit"]["lamps"]["used"]==1024 and replay["clear"]["lamps"]["used"]==0
    received=json.loads((root/"lighting/lighting.json").read_bytes())
    assert received["release"]==pin["release"] and received["player"]==pin["player"]
    assert received["build"]==load("f/author")["build"]
    result=dict(build=build,burstFuel=fuel,burstStats=stats,profiles={})
    for profile in ("standard","compact"):
        key="lamps/"+profile+"/"
        report=load(key+"native-light-proof")
        assert (report["release"],report["player"],report["profile"],report["build"])==(
            pin["release"],pin["player"],profile,build)
        muted,lit,clear,back=report["frames"]
        assert [s["title"] for s in report["frames"]]==["muted","native","cleared","restored"]
        assert all(s["digest"]==commits[s["tick"]] and s["screen"]==[0,0,0]
                   and s["unsupported"]==0 for s in report["frames"])
        assert muted["pluginLights"]["admitted"]==clear["pluginLights"]["published"]==0
        assert lit["live"]==18 and lit["pixels"]>0
        admitted=lit["pluginLights"]
        assert admitted["published"]==admitted["admitted"]==16 and 0<admitted["tiled"]<=16
        assert lit["lights"][0]["lightId"]==lights["history"][0]["id"]
        assert all(lit[field]==back[field] for field in ("channels","lights","pluginLights","digest"))
        image=fingerprint(folder(key+"native.png"))
        assert image==fingerprint(folder(key+"restored.png"))
        rec=received["profiles"][profile]
        for label,frame in rec.items():
            assert frame["sha256"]==fingerprint(root/"lighting"/profile/(label+".png"))
        assert rec["amber"]["sha256"]==rec["restored"]["sha256"]
        assert rec["amber"]["change"][0]>20*rec["occluded"]["change"][0]
        assert rec["blue"]["change"][2]>2*rec["blue"]["change"][0]
        result["profiles"][profile]=dict(active=lit["live"],published=admitted["published"],
            admitted=admitted["admitted"],tiled=admitted["tiled"],changed=lit["pixels"],restored=image,
            device=report["device"],browser=report["browser"],waterfall=received["build"],
            area=rec["amber"]["area"],amber=rec["amber"]["changed"],occluded=rec["occluded"]["changed"])
    return result


def check_events(load, pin):
    def data(sub):return load("module-events/"+sub)
    for name in ["pins","event-off/pins","pressure/pins","wide/pins"]:
        item=data(name)
        assert all(pin[k]==item[k] for k in ("sdk","engine","player","release")),name
    control=data("event-control")
    assert control["thresholds"]==[.5,1.] and len(control["changedWordByteOffsets"])==1
    assert control["identicalSha256"]["player_bg.wasm"]==pin["player"]
    replay=data("player-replay")
    commits={r["tick"]:r["digest"] for r in data("native")["commits"]}
    assert len(replay["measured"])==22 and replay["build"]==control["builds"][0]
    assert all(r["digest"]==commits[r["tick"]] for r in replay["measured"])
    pressure=data("pressure/guest")
    loss=pressure["methods"][-1]["result"]
    fuel=max(h["postPhysics"]["fuel"] for h in pressure["hooks"])
    assert (loss["queueDropped"],loss["delivered"],loss["admitted"],loss["dropped"])==(2,512,48,464)
    assert 0<fuel<4_000_000
    last=data("wide/guest")["methods"][-1]["result"]
    assert (last["groups"],last["ordinal"])==(120,120)
    result=dict(builds=control["builds"],ticks=len(replay["measured"]),maxFuel=fuel,
                subscriptions=last["groups"],queueDropped=loss["queueDropped"],poolDropped=loss["dropped"],profiles={})
    for profile in ("standard","compact"):
        rec=data("event-"+profile+"-pixels")
        assert [rec["builds"][q] for q in ("on","off")]==control["builds"] and rec["profile"]==profile
        assert rec["release"]==pin["release"] and rec["player"]==pin["player"]
        counts={r["label"]:r for r in rec["counts"]["on"]}
        lit=counts["glowing"]
        assert counts["pending"]["groups"]==counts["paused"]["groups"]==1
        assert (lit["tick"],lit["embers"],lit["sparks"],lit["delivered"])==(21,5,2,2)
        assert lit["sparksCenterDepthPassed"]==2
        assert all(r["unsupported"]==r["queueDropped"]==r["dropped"]==0 for r in counts.values())
        assert all(r["sparks"]==0 for r in rec["counts"]["off"])
        delta=rec["againstOff"]
        assert all(delta[s]["changed"]==0 for s in ("pending","paused","cleared"))
        assert delta["glowing"]["visible"]>0 and delta["born"]["changed"]>0
        for key in ("from-pending","from-paused"):
            assert rec["restored"][key]["changed"]==0
            assert rec["restoredAgainstOff"][key]==delta["glowing"]
        result["profiles"][profile]=dict(glowing=lit,pixels=delta,restored=rec["restored"])
    return result


def check_choices(folder, load, pin):
    def read(part):
        return load("choices/"+part)
    identity = read("pins")
    assert all(identity[k] == pin[k] for k in ("engine", "player", "sdk", "release"))
    author = read("author")
    assert author["release"] == pin["release"] and author["playerSha256"] == pin["player"]
    history = read("epochs")["events"]
    assert [(r["tick"], r["ordinal"]) for r in history] == [(24, 1), (29, 0), (34, 1)]
    assert history[1]["refusal"]
    largest = read("maximum")
    migrated = largest["migration"]["result"]
    assert (migrated["status"], migrated["keptInstances"], migrated["keptParameters"]) == (1, 16, 256)
    assert len(largest["rows"]) == 16 and all(r["value"]["value"][0] == 255 for r in largest["rows"])
    result = dict(build=author["build"], preserved=migrated["keptParameters"], profiles={})
    for profile in ("standard", "compact"):
        capture = read("choices-"+profile)
        assert capture["profile"] == profile and capture["build"] == author["build"]
        assert all(capture[k] == pin[k] for k in ("player", "release"))
        frames = {v["label"]: v for v in capture["frames"]}
        assert len(frames) == len(capture["frames"]) == 7
        for label, frame in frames.items():
            assert frame["filename"] == f"choices-{profile}-{label}.png"
            assert folder("choices/"+frame["filename"]).is_file()
        assert frames["ice19"]["rgbaSha256"] == frames["idle19"]["rgbaSha256"]
        for key in ("rgbaSha256", "records", "digest"):
            assert frames["ice50"][key] == frames["restored50"][key]
        diff = capture["vsIdle"]
        assert not diff["19"]["changed"] and not capture["restored"]["changed"]
        assert all(diff[t]["visible"] >= 50 and diff[t]["gain"][2] > 0 for t in ("21","50"))
        result["profiles"][profile] = dict(difference=diff, restored=frames["ice50"]["rgbaSha256"])
    return result


def check_epochs(load, pin):
    item=load("epochs/pins")
    assert all(pin[k]==item[k] for k in ("sdk","engine","player","release"))
    pair=load("epochs/pair")
    assert all(pair[k]["playerSha256"]==pin["player"] for k in ("before","after"))
    first,second=load("epochs/epochs")
    assert first["start"]["revision"]==pair["before"]["revision"] and second["start"]["build"]==pair["before"]["build"]
    for k in first.keys()-{"start"}:assert first[k]==second[k]
    assert len(first["refused"])==4 and first["prior"]==first["restored"]
    assert first["first"]["review"]==pair["preflight"]["review"]
    assert first["first"]["review"]["change"]["expected"]==first["second"]["review"]["target"]
    assert [r["tick"] for r in first["history"]]==[0,65,66,74,110,111,112,135]
    a,b=first["first"]["review"]["change"]["expected"],first["first"]["review"]["target"]
    assert [r["input"] for r in first["history"]]==[a,a,b,b,b,a,a,a]
    for step in ("first","second"):
        receipt=first[step]["result"]
        assert receipt["keptInstances"]==receipt["status"]==1 and receipt["clearedParticles"]>0
    return dict(base=pair["before"]["build"],replacement=pair["after"]["build"],
                refusals=first["refused"],history=first["history"],first=first["first"],second=first["second"])



def check_priority(load,pin):
    for folder in ["explain","priority/drop","priority/replaceOldest"]:
        local=load(folder+"/pins")
        assert all(local[k]==pin[k] for k in ("engine","sdk","release","player"))
    diag=load("explain/observed")
    why=diag["explanation"]
    assert why["available"]["guest"] and not why["available"]["gpuCounters"]
    assert not why["exact"] and why["tick"]==241
    losses=diag["diagnostics"]["observed"]["emitters"]["spray"]["dropped"]
    assert losses==1200
    issue=next(x for x in why["findings"] if x["path"]=="emitters/spray/capacity")
    assert issue["evidence"]["value"]==losses and issue["scope"]=="cumulative"
    result=dict(tick=why["tick"],capacityLoss=losses,rule=issue["rule"],pools={})
    for mode in ("drop","replaceOldest"):
        def read(name):return load("priority/"+mode+"/"+name)
        proof=read("inspection")
        rows=[item["value"] for item in proof["observed"]["rows"]]
        owner,stats=rows[:2]
        assert owner["priority"]==200 and owner["live"]==3 and len(rows)==6
        assert stats["requested"]==6 and stats["admitted"]==4 and stats["dropped"]==2
        assert stats["recycled"]==0 and proof["restoredDigest"]
        answer=read("explanation")
        loss=next(x for x in answer["findings"] if x["rule"]=="capacity.exhausted")
        assert loss["scope"]=="cumulative" and loss["evidence"]["value"]==2
        methods=[item["result"] for item in read("guest")["methods"]]
        assert [x["status"] for x in methods]==[1,4,1,2,1,4,1]
        assert methods[4]["priority"]==methods[6]["priority"]==200
        result["pools"][mode]=dict(priority=200,admitted=4,priorityAdmitted=3,dropped=2,
            restoredDigest=proof["restoredDigest"])
    return result


def check_publication(load,pin):
    for key in ["live-input","products"]:
        entry=load(key+"/pins")
        assert all(pin[k]==entry[k] for k in ("sdk","engine","player","release")),key
    proof=load("live-input/live-input")
    first,second=proof["swaps"]
    assert len(proof["refusals"])==3 and proof["release"]==pin["release"]
    pair=load("live-input/pair")
    a,b=pair["games"]
    original,changed,restored=proof["observations"]
    assert [v["inputBuild"] for v in proof["observations"]]==[a["build"],b["build"],a["build"]]
    assert original["tick"]<=first["tick"]<changed["tick"]<=second["tick"]<restored["tick"]
    assert [row["tick"] for row in load("live-input/native-epochs")]==[24,48,72]
    for obs in proof["observations"]:
        assert obs["lights"]>0 and obs["cooling"]==1.875 and obs["handle"]==original["handle"]
        assert sum(obs["counts"].values())*64==obs["channelBytes"]["particles"]
    for step,row in zip((first,second),(changed,restored)):
        assert step["epoch"]["input"]["review"]["target"]==row["inputDigest"]
        assert step["tick"]<=row["inputResetTick"]<=row["tick"]
        assert step["instance"]==proof["instance"] and step["audit"]>0
        assert step["epoch"]["input"]["result"]["keptInstances"]==1
        assert step["epoch"]["input"]["result"]["keptParameters"]==1
    result=dict(instance=proof["instance"],observations=proof["observations"],
                swaps=[row["tick"] for row in proof["swaps"]],refused=proof["refusals"],products={})
    for profile in ("standard","compact"):
        data=load("products/"+profile+"/report")
        assert data["override"] and data["profile"]==profile
        assert data["player"]==pin["player"] and data["release"]==pin["release"]
        assert data["denial"]=="runtime_read_only"
        l,m,r=data["snapshots"]
        for obs in (l,m,r):
            meta=obs["capture"]
            assert meta["inputBuild"]==obs["build"] and meta["inputRevision"]==obs["revision"]
            assert meta["frame"]==obs["frame"] and meta["gpuFrame"]==obs["gpuFrame"]
        assert [l["vertices"],m["vertices"],r["vertices"]]==[60,48,60]
        assert l["hashes"]==r["hashes"] and m["hashes"][0]!=r["hashes"][0] and m["hashes"][2]!=r["hashes"][2]
        assert r["input"]==l["input"]!=m["input"]
        assert l["resets"]==m["resets"]==r["resets"]
        assert l["tick"]<=data["first"]["tick"]<m["tick"]<=data["reverse"]["tick"]<r["tick"]
        assert data["reverse"]["input"]["review"]["bufferBytes"]==945184
        result["products"][profile]=dict(instance=data["instance"],size=data["size"],
            stages=[{k:x[k] for k in ["tick","frame","gpuFrame","input","vertices","image","resetTick"]}
                    for x in data["snapshots"]],bytes=945184)
    return result


def check(root, tag, sdk, package, sim):
    def folder(name):
        name, _, leaf = name.partition("/")
        return root / ("vfx-" + name + tag) / leaf
    def load(name):
        path = folder(name + ".json")
        return json.loads(path.read_bytes())

    pin = load("f/pins")
    assert pin["sdk"] == fingerprint(sdk / "sdk.json")
    assert pin["player"] == fingerprint(sdk / "target/client/player_bg.wasm")
    from pinned import cli as native_cli
    assert pin["engine"] == fingerprint(native_cli(sdk))
    assert fingerprint(package / "bin/guest.wasm") == fingerprint(folder("sim/guest.wasm"))
    discovery = load("discovery/evidence")
    assert discovery["sha256"] == pin["release"]
    methods = sorted(discovery["mcp"])
    assert set(methods) == set(load("portable/recipient/removal")["registered"])
    for name in ["f", "small", "motion", "repair", "adaptive", "contacts", "graphics",
                 "resources", "sweep", "portal", "portable/studio", "portable/recipient"]:
        reading = load(name+"/pins")
        assert all(pin[k] == reading[k] for k in ("release","engine","sdk","player")), name
    result = dict(version=1, **{k:pin[k] for k in ("engine","player","release","sdk")},
                  guest=fingerprint(package/"bin/guest.wasm"), authoring=fingerprint(package/"bin/cook.wasm"),
                  tools=methods, topics=discovery["topics"], programs=discovery["programs"])
    release = result["release"]
    variants = {}
    for key,cap,active,lost in [("f",384,288,0),("small",64,64,1200)]:
        commits = load(key+"/commits")
        seen = commits[-1]["state"]["observed"]
        assert seen["requested"] == 640 and seen["spray"] == active and seen["lost"] == lost
        entries = {}
        for profile in ["standard","compact"]:
            path = key+"/views-"+profile
            views = load(path+"/proof")
            assert views["capacity"] == cap and views["package"] == release
            assert [(c["tick"],c["digest"]) for c in commits] == [
                (c["tick"],c["digest"]) for c in views["checkpoints"]]
            assert len(views["shots"]) == 18
            assert {(s["flow"],s["seconds"],s["distanceM"]) for s in views["shots"]} == {
                (f,s,d) for f in [.5,2] for s in [.25,1,3] for d in [3,12,40]}
            assert views["full"]["counters"][20] == active
            restore=views["restore-2"]
            assert [restore[k]["counters"][20] for k in ("restore","drained","restart")] == [active,0,active]
            for shot in views["shots"]+[views["full"]]:
                assert shot["sha256"] == fingerprint(folder(path)/shot["file"])
            entries[profile]=dict(build=views["build"], size=[views["width"],views["height"]],
                device=views["device"], checkpoints=len(views["checkpoints"]),
                sheet=fingerprint(folder(path)/"sheet.png"), views=len(views["shots"]),
                proof=fingerprint(folder(path)/"proof.json"))
        variants[str(cap)] = dict(seen=seen,profiles=entries)
    result["waterfall"]=variants
    entries=[]
    for profile,capacity in [("standard",384),("compact",64)]:
        private=load(f"sweep/private-{profile}-{capacity}")
        assert not private["candidate"]["committed"] and len(private["tiles"]) == 18
        assert all(x["checks"][0]["tick"] == x["tick"] and
                   x["checks"][0]["frame"] == x["frame"] for x in private["tiles"])
        entries.append(dict(profile=profile,capacity=capacity,build=private["build"],views=len(private["tiles"])))
    result["previews"]=entries
    live = load("f/live")
    measures=[]
    for row in live["rows"]:
        x=row["profile"]
        assert (x["tick"],x["frame"]) == (row["stamp"]["tick"],row["frame"])
        assert x["exact"] == (x["requestedTick"] == x["tick"])
        assert x["counters"]["ageFrames"] == 0
        measures.append(dict(tick=x["tick"],requested=x["requestedTick"],frame=x["frame"],
                             live=x["counters"]["total"]["live"],buffers=x["graph"]["bytes"]))
    assert len(measures)>=3
    result["live"]=dict(build=live["build"],frames=measures)
    result["portal"]={}
    for profile in ("standard","compact"):
        path="portal/views-"+profile
        portal=load(path+"/proof")
        assert portal["package"] == release
        impact={s["id"]:s["display"]["changed"] for s in portal["shots"]}
        assert impact["off"]==0 and impact["wide"] > impact["narrow"] > 0
        assert all(impact[k]>0 for k in ["sprite","ribbon","mesh","light","distortion","decal"])
        for s in portal["shots"]:
            assert s["sha256"] == fingerprint(folder(path)/(s["id"]+".png"))
        result["portal"][profile]=dict(build=portal["build"],pixels=impact,device=portal["device"],
            sheet=fingerprint(folder(path)/"sheet.png"),proof=fingerprint(folder(path)/"proof.json"))
    clock=load("portal/motion/proof")
    assert clock["release"] == release and clock["player"]==pin["player"]
    assert clock["verifiedTicks"]==451 and len(clock["images"])==24
    assert len(clock["profiles"])==2
    for k in ["birthSchedule","streams","ticks","births","restoredTick"]:
        assert clock["profiles"][0][k]==clock["profiles"][1][k]
    result["film"]={k:v for k,v in clock.items() if k!="images"}
    result["film"].update(matchedFrames=len(clock["images"]),mp4=fingerprint(folder("portal/motion/iris.mp4")))
    cooling=json.loads((root/("cooling"+tag)/"cooling-proof.json").read_bytes())
    assert cooling["revisionUnchanged"] and cooling["invalidShaderRejected"]
    assert all(row["maxError"]<=cooling["absoluteTolerance"] for row in cooling["profiles"].values())
    result["module"] = dict(build=cooling["build"],shader=cooling["shaderSha256"],
        tolerance=cooling["absoluteTolerance"],invalidRefused=cooling["invalidShaderRejected"],
        maximum={k:row["maxError"] for k,row in cooling["profiles"].items()})
    result["repairs"]={}
    for key in ["opacity.zero","projection.subpixel","capacity.exhausted"]:
        report=load("repair/"+key)
        assert not report["before"]["pass"] and report["after"]["pass"]
        assert len(report["changes"]["entries"])==1
        result["repairs"][key]=report["changes"]["entries"][0]
    result["refusals"]=load("f/inspected")["refusals"]
    assert "stale" in result["refusals"] and "cyclic" in result["refusals"]
    raw=sim.read_text()
    assert "test moving_attachment_pause_teleport_and_lifecycle ... ok" in raw
    cases={}
    for line in raw.splitlines():
        if line.startswith("{"):
            observation=json.loads(line)
            if "case" in observation:
                cases[observation["case"]]=observation
    assert cases["full"]["live"] == 2048 and cases["events"]["queueDropped"]>0
    assert cases["coreWater"]["state"]["missing"] == 0 and cases["coreWater"]["state"]["contacts"]>120
    assert cases["coreWaterExport"]["digest"]==cases["coreWater"]["digest"]
    assert cases["movingExport"]["rates"]==[24,60,120]
    assert cases["movingExport"]["digests"][-1]==cases["moving"]["digest"]
    assert cases["quality"]["changes"]>=5 and cases["quality"]["scale"][-1]==1
    result["simulation"]={k:cases[k] for k in ["full","events","coreWater","coreWaterExport","moving","movingExport","quality"]}
    for key in ["motion","adaptive","contacts"]:
        result[key]={}
        for profile in ("standard","compact"):
            record=load(key+"/"+profile)
            assert record.get("package",record.get("release")) == release
            result[key][profile]=dict(build=record["build"],proof=fingerprint(folder(key+"/"+profile+".json")))
    removal=load("portable/recipient/removal")
    loss=load("portable/loss")
    assert loss["build"]==removal["old"] and not loss["errors"]
    assert loss["restored"] and loss["unsupported"]
    assert set(removal["errors"])=={"required extension is missing","missing required compiled input"}
    assert removal["actual"]["active"]==256
    result["transfer"]=dict(build=loss["build"],restored=removal["restored"],
        modules=load("portable/recipient/import")["modules"],revision=load("portable/recipient/import")["revision"],
        errors=removal["errors"],recoveryTick=loss["restored"],baselineActive=removal["actual"]["active"],
        source=fingerprint(folder("portable/kiln.vfx")))
    # Aggregate pinned runs separately from the earlier development snapshot.
    # The fixture runner must also check the independent package and SDK files.
    if not tag or folder("knots/standard.json").is_file():
        source=json.loads((package/"plugin.json").read_bytes())
        contract=load("f/mcp")
        assert source["version"]==contract["reported"]["version"]
        result["packageVersion"]=source["version"]
        if "presets/prism-fan.json" in source["files"]:
            result["choices"]=check_choices(folder,load,pin)
        if "lights.write" in source["permissions"]:
            result["lights"]=check_lights(root, folder, load, pin)
        if "presets/cooling-sparks.json" in source["files"]:
            result["moduleEvents"]=check_events(load,pin)
        if source["wasm"]["manifest"]["simulation"].get("onInputChange"):
            result["epochs"]=check_epochs(load,pin)
            result["liveInput"]=check_publication(load,pin)
        if "startPriority" in source["wasm"]["manifest"]["simulation"].get("methods",{}):
            result["diagnosis"]=check_priority(load,pin)
        checks=load("documentation/evidence")
        assert checks["sha256"]==release and checks["sdk"]==result["sdk"]
        required={"self","variant","mismatch","resources","repair","quickstart"}
        if "examples/decals.psy" in source["files"]:
            required.add("decals")
        if source["wasm"]["manifest"]["gpu"].get("productVariant"):
            required.add("unfiltered")
        assert set(checks["programs"])==required, (required,set(checks["programs"]))
        for name,row in checks["programs"].items():
            assert row["output"]==fingerprint(folder("documentation/"+name+".json"))
        result["programs"]=checks["programs"]
        for name in ["knots","documentation","portal-direct","discovery"]:
            reading=load(name+"/pins")
            assert all(pin[k]==reading[k] for k in ("sdk","engine","player","release")),name
        native=load("knots/native")
        numbers={row["tick"]:row for row in native["history"]}
        count=numbers[42]
        assert [count[k] for k in ("requested","admitted","live","dropped")]==[2304,2048,2048,256]
        commits={x["tick"]:x["digest"] for x in native["commits"]}
        result["ribbons"]=dict(peak=count,profiles={})
        result["resources"]={}
        for profile in ("standard","compact"):
            record=load("knots/"+profile)
            assert record["release"]==release and record["profile"]==profile
            frames=record["frames"]
            assert len(frames)==14 and len(set(r["tick"] for r in frames))==13
            for row in frames:
                tick=row["tick"]
                assert row["digest"]==commits[tick]
                assert row["knots"]==row["live"]==numbers[tick]["live"]
                assert row["mismatches"]==0 and row["segments"]==row["edges"]
                assert row["maxError"]<1e-5 and row["maxChord"]<=1/256
                if "image" in row:
                    assert row["image"]==fingerprint(folder("knots/"+profile+"-"+str(tick)+".png"))
            a,b=[r for r in frames if r["tick"]==42]
            assert (a["knots"],a["edges"],a["chains"])==(2048,2044,4)
            assert frames[-2]["tick"]==135 and frames[-2]["edges"]==0
            assert a["image"]==b["image"] and frames[-1]==b
            result["ribbons"]["profiles"][profile]=dict(build=record["build"],frames=len(frames),
                segments=a["edges"],strips=a["chains"],maxError=max(r["maxError"] for r in frames),
                maxChord=max(r["maxChord"] for r in frames),restored=b["image"])
            diffs={}
            for name,comparable,passed in [("transfer",True,True),("backup",True,False),("exposure",False,False)]:
                compared=load("resources/"+profile+"-"+name)
                assert compared["pass"]==passed and compared["comparable"]==comparable
                diffs[name]=dict(comparable=comparable,accepted=passed,pairs=len(compared["pairs"]))
            art=load("graphics/"+profile+"-measurement")
            assert art["frameChanges"]["project"]>art["frameChanges"]["default"]==0
            assert any(g["difference"]["changed"]>0 for g in art["geometry"])
            result["resources"][profile]=dict(comparisons=diffs,frameChanges=art["frameChanges"])
        visual=load("graphics/effect-device/proof")
        assert not visual["errors"] and visual["build"]==load("graphics/effect/author")["build"]
        result["resources"]["artBuild"]=visual["build"]
        for mode,key in [("lit","old"),("base","restored")]:
            capture=load("portable/"+mode+"/proof")
            assert not capture["errors"] and capture["build"]==removal[key]
            result["transfer"][mode+"Proof"]=fingerprint(folder("portable/"+mode+"/proof.json"))
        levels=load("portable/lit/proof")["proof"]["points"]
        assert levels[0]["embers"]>levels[1]["embers"]<levels[2]["embers"]
        assert not removal["mcp"]["registered"] and removal["mcp"]["staleInvocationRejected"]
    if folder("parity/parity.json").exists():
        parity=load("parity/parity")
        last=parity["checks"]["560"]
        assert last["stage"]==3 and last["level"]=="summit"
        assert len(parity["checks"])==18 and max(x["live"] for x in parity["checks"].values())>0
        result["gameplay"]=dict(builds=parity["builds"],checks=len(parity["checks"]),tick=last["tick"],
            stage=last["stage"],level=last["level"],projection=last["sha256"])
    return result


if __name__=="__main__":
    parser=ArgumentParser()
    parser.add_argument("sdk",type=Path)
    parser.add_argument("package",type=Path)
    parser.add_argument("tag")
    parser.add_argument("simulation",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("--root",type=Path,default=Path("target"))
    parser.add_argument("--gameplay",action="store_true",help="Require the in-game Witchlight comparison")
    args=parser.parse_args()
    evidence=check(args.root,args.tag,args.sdk,args.package,args.simulation)
    if args.gameplay and "gameplay" not in evidence:
        parser.error("--gameplay requires a completed parity test")
    args.out.parent.mkdir(exist_ok=True,parents=True)
    args.out.write_text(json.dumps(evidence,indent=2)+"\n")
    print("Verified",evidence["release"],str(args.out))
