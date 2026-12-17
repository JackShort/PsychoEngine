"""Run pinned release routes and matched GI passes through the engine CLI.

Use an author.py receipt. Keep raw data in gzip JSON. Reusing an output
folder resumes the same trial and request keys. A new trial needs a fresh folder.
Use --batch 1 to release the GPU after each new sample on a shared device.
Run the same command until summary.json is produced.
"""
import argparse
import base64
import datetime
import gzip
import hashlib
import json
import math
import statistics
import uuid
import zlib
from pathlib import Path
from author import Client, root


def write(path, value):
    temp = path.with_suffix(".part")
    temp.write_text(json.dumps(value, indent=2, allow_nan=False) + "\n")
    temp.replace(path)


def fetch(c, artifact):
    buf = bytearray()
    offset = 0
    while offset is not None:
        row = c("artifact.read", id=artifact, offset=offset, bytes=262144)
        if row["offset"] != len(buf):
            raise ValueError("artifact chunk mismatch")
        buf.extend(base64.b64decode(row["data"], validate=True))
        offset = row["next"]
    if row["bytes"] != len(buf):
        raise ValueError("artifact length mismatch")
    return bytes(buf)


def stats(values):
    vals = sorted(x for x in values if x is not None and math.isfinite(x))
    if not vals:
        return dict(n=0)
    return dict(n=len(vals), min=min(vals), median=statistics.median(vals),
                mean=statistics.mean(vals), sd=statistics.pstdev(vals),
                p95=vals[math.ceil(.95*len(vals))-1], p99=vals[math.ceil(.99*len(vals))-1],
                max=max(vals))


def digest(value):
    return hashlib.sha256(json.dumps(value,sort_keys=True).encode()).hexdigest()


def aggregate(profile, reports):
    groups = {k:[v for v in reports if v["profile"]==profile and v["stage"]==k]
              for k in ("cold","warm","gi")}
    result = {}
    for name,runs in groups.items():
        metrics = [v.get("metrics") or {} for v in runs]
        stats_by_name = {k:stats([r.get(k) for r in metrics]) for k in sorted(set().union(*metrics))}
        failures = {v["name"]:v["misses"] or v["verdict"] for v in runs if not v["qualified"]}
        conditions = {digest(v["conditions"]) for v in runs}
        result[name]=dict(count=len(runs), statistics=stats_by_name, failures=failures,
                          matched=len(conditions)==1 if runs else None,
                          qualified=bool(runs) and not failures and len(conditions)==1)
    return result


def collect(args):
    folder=args.receipt.resolve()
    receipt=json.loads((folder/"author.json").read_text())
    state=next((folder/name for name in ["controller","state"] if (folder/name).is_dir()), None)
    c=Client(args.engine.resolve(),state)
    c.session=receipt["session"]
    root_out=args.out.resolve()
    root_out.mkdir(parents=True,exist_ok=True)
    settings=dict(version=1,build=receipt["build"],revision=receipt["revision"],
                  seal=receipt["verification"]["manifestSha256"],seconds=args.seconds,
                  cold=args.cold,warm=args.warm,profiles=args.profiles,shots=args.shot,
                  pairs=args.pairs,scale=args.scale,notes=args.notes)
    pin=root_out/"run.json"
    if pin.is_file():
        previous=json.loads(pin.read_text())
        if settings!=previous["settings"]:
            raise ValueError("Different build or settings. Use a new output folder.")
        key=previous["trial"]
    else:
        key=str(uuid.uuid4())
        write(pin,dict(trial=key,settings=settings,started=datetime.datetime.now(datetime.timezone.utc).isoformat()))
    reports=[]
    history=root_out/"samples.json"
    previous_rows={r["name"]:r for r in json.loads(history.read_bytes())} if history.exists() else {}
    remaining=args.batch
    pending=[]

    def sample(profile,stage,index,**kwargs):
        nonlocal remaining
        name=f"{profile}-{stage}-{index:02d}"
        operation="gi.cost" if stage=="gi" else "profile.measure"
        request=dict(profile=profile,build=receipt["build"],requestKey=f"bench-{key}-{name}",**kwargs)
        if args.scale is not None:
            request["scale"]=args.scale
        path=root_out/(name+".json.gz")
        # Reusing the key on retry also recovers the same engine receipt after
        # interruption between the evaluation and saving its raw report here.
        previous=previous_rows.get(name)
        if previous is None:
            if remaining==0 or pending:
                pending.append(name)
                return
            if remaining is not None:
                remaining-=1
        elif pending:
            raise ValueError("Inconsistent sample order. Resume from the original sequence.")
        print("Checking" if previous else "Measuring",name,flush=True)
        summary=c(operation,**request)
        raw=None
        if previous and previous["evidence"]==summary["evidence"] and path.is_file():
            try:
                local=gzip.decompress(path.read_bytes())
                if hashlib.sha256(local).hexdigest()==previous["sha256"]:
                    raw=local
            except (OSError,EOFError,zlib.error):
                pass
        if raw is None:
            raw=fetch(c,summary["evidence"])
            tmp=path.with_suffix(".part")
            tmp.write_bytes(gzip.compress(raw,compresslevel=6,mtime=0))
            tmp.replace(path)
        record=json.loads(raw)
        if record["request"]!={k:v for k,v in request.items() if k!="requestKey"} or record["verdict"]!=summary["verdict"]:
            raise ValueError("different measurement request or verdict")
        if record["build"]!=settings["build"] or record["seal"]!=settings["seal"]:
            raise ValueError("different game bytes")
        if record["operation"]!=operation or record["profile"]!=profile:
            raise ValueError("unexpected operation or profile")
        conditions={k:record.get(k) for k in ("platform","browser","adapter","build",
                    "seal","module","profile","settings","viewport","harness","profileHarness","costHarness")}
        misses=[r["assert"] for r in record.get("checks",[]) if not r.get("pass")]
        metrics=record.get("metrics") or {}
        if stage=="cold":
            # Cold stress is a startup test. Preserve any pacing misses as
            # secondary results. Only warm 60-second routes can qualify pacing.
            startup=["wire","firstMs","profile","simulation.progress"]
            for check in record.get("checks",[]):
                if check["assert"].startswith("counts.") or check["assert"] in ("player.errors","scale"):
                    startup.append(check["assert"])
            ok={r["assert"] for r in record.get("checks",[]) if r.get("pass")}
            qualified=all(k in ok for k in startup) and not record.get("errors") and not record.get("external")
        else:
            qualified=summary["verdict"]=="pass"
        p=dict(name=name,stage=stage,profile=profile,evidence=summary["evidence"],
               raw=path.name,sha256=hashlib.sha256(raw).hexdigest(),conditions=conditions,
               verdict=summary["verdict"],qualified=qualified,misses=misses,metrics=metrics,
               reason=record.get("reason"),shot=kwargs.get("shot"),tick=record.get("tick"),
               checks=record.get("checks",[]),summary=record.get("summary"))
        print("  ",summary["verdict"],p["reason"] or misses or "",flush=True)
        reports.append(p)
        if not previous or len(reports)>=len(previous_rows):
            write(history,reports)

    for profile in args.profiles:
        for i in range(args.cold):
            sample(profile,"cold",i+1,warm=False,seconds=3)
        for i in range(args.warm):
            sample(profile,"warm",i+1,warm=True,seconds=args.seconds)
        # Measure the finest scale seen in the active warm routes, so a
        # quiet automatic lower scale cannot understate shading work.
        scale=max((r["metrics"].get("maxScale") or 0 for r in reports
                   if r["stage"]=="warm" and r["profile"]==profile),default=0)
        for i,shot in enumerate(args.shot):
            sample(profile,"gi",i+1,shot=shot,pairs=args.pairs,scale=scale or args.scale or 1)
    if pending:
        print(f"{len(reports)} complete, {len(pending)} remaining. Next sample {pending[0]}.")
        return
    results={p:aggregate(p,reports) for p in args.profiles}
    full=args.cold>=5 and args.warm>=5 and args.seconds>=60 and bool(args.shot)
    passed=full and all(v["qualified"] for p in results.values() for v in p.values())
    write(root_out/"summary.json",dict(trial=key,settings=settings,profiles=results,fullProtocol=full,
                                       measuredChecksPass=passed,runs=reports))
    markdown(root_out,settings,reports,results,passed,full)
    print(root_out/"summary.md")


def markdown(path, settings, reports, results, passed, full):
    def fmt(x):
        return f"{x:.2f}" if x is not None else "—"
    label=("Measured checks passed" if passed else
           "At least one check failed or was unavailable" if full else "Short trial")
    lines=["# WebGPU measurements", "", f"**{label}.** Build `{settings['build']}`.",
           "",settings["notes"] or "Power and thermal conditions were not recorded.", "",
           "Each release run uses a new browser and the build's public player controls. Cold stress runs qualify startup only. Warm runs prime the cache and qualify full-frame pacing. The GI trial holds one camera and tick and compares matched shaded passes. Results describe this machine and browser only.","",
           "Times in the tables are milliseconds. A dash means unavailable. Dataset links contain raw gzip JSON. See [summary.json](summary.json) for adapter, workload, budgets, checks, counts, standard deviations and evidence IDs."]
    conditions=reports[0]["conditions"]
    lines += ["",f"Test platform `{conditions['platform']}`, browser `{conditions['browser']}`, adapter `{json.dumps(conditions['adapter'])}`."]
    for profile,groups in results.items():
        lines+=["","## "+profile.title(),""]
        c=groups["cold"]["statistics"].get("firstMs",{})
        if c:
            lines+=["The median first accepted input was "+fmt(c.get("median"))+" ms. The slowest was "+fmt(c.get("max"))+" ms.",""]
        lines+=["| Run | First input | p50 | p95 | p99 | >50 ms | >100 ms | GPU p95 | Tick p95 | GI p95 | Scale | Misses |",
                "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---|"]
        for r in reports:
            if r["profile"]!=profile:continue
            m=r["metrics"]
            trial=r["stage"]=="gi"
            title=r["name"]+(" "+r["shot"] if trial else "")
            keys=("firstMs","p50","p95","p99","over50","over100","fullGpu" if trial else "gpu","simulation","gi" if trial else "none")
            nums=[fmt(m.get(k)) if not k.startswith("over") else str(m.get(k,"—")) for k in keys]
            scale=fmt((r["summary"] or {}).get("scale")) if trial else fmt(m.get("minScale"))+"–"+fmt(m.get("maxScale"))
            note=", ".join(r["misses"]) or r["verdict"]
            lines.append("| "+" | ".join([f"[{title}]({r['raw']})",*nums,scale,note])+" |")
        if any(g["matched"] is False for g in groups.values()):
            lines+=["","Capture conditions differ within a group. Do not treat those samples as a matched set."]
    lines+=["","Frame intervals run between submitted animation callbacks. GPU timestamp queries may overlap across passes. They do not measure display scanout. GI is the 95th percentile of signed differences plus the full probe update. Memory estimates exclude browser and driver-private allocations."]
    (path/"summary.md").write_text("\n".join(lines)+"\n")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--profiles",nargs="+",choices=["standard","compact"],default=["standard","compact"])
    parser.add_argument("--cold",type=int,default=5)
    parser.add_argument("--warm",type=int,default=5)
    parser.add_argument("--seconds",type=int,default=60)
    parser.add_argument("--scale",type=float)
    parser.add_argument("--shot",action="append",default=[],help="Add a matched cost trial for a named camera")
    parser.add_argument("--pairs",type=int,default=64)
    parser.add_argument("--notes",default="",help="Machine, power and thermal conditions")
    parser.add_argument("--batch",type=int,help="Measure at most this many new samples. Rerun to continue.")
    args=parser.parse_args()
    if args.batch is not None and args.batch<1:
        parser.error("--batch must be positive")
    if not (0<=args.cold<=20 and 0<=args.warm<=20 and 3<=args.seconds<=180 and
            (args.cold+args.warm or args.shot) and 16<=args.pairs<=256 and not args.pairs%2):
        parser.error("Use 0 through 20 runs per group, 3–180 seconds and an even 16–256 pairs.")
    if len(set(args.profiles))!=len(args.profiles):
        parser.error("Specify each profile once.")
    collect(args)
