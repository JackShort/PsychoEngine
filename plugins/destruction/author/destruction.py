"""Prepare and inspect destruction assets without modifying the source project."""
import argparse
import json
from pathlib import Path
import sys
from library import Library,inspect,validate,read,write,paths
from bonds import PRESETS,response
from solid import Problem,check
from bind import binding

ROOT=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(ROOT.parents[1]/"tools"))


def parse(argv):
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--library",type=Path,help="Project-local derived assets, plans and bindings")
    args.add_argument("--out",type=Path,help="Write JSON to this file instead of stdout")
    sub=args.add_subparsers(dest="cmd",required=True)
    sub.add_parser("list")
    for cmd in ("profile","events"):
        p=sub.add_parser(cmd,help="Read a completed trial without launching a new session")
        p.add_argument("--job",type=Path,required=True)
        p.add_argument("--integrity")
        if cmd=="events":
            p.add_argument("--after",type=int,default=0)
            p.add_argument("--limit",type=int,default=32)
            p.add_argument("--kind")
            p.add_argument("--part",type=int,help="Stable numeric part key")
    from observe import ACTIONS
    p=sub.add_parser("observe",help="Read a committed collection without advancing an existing run")
    p.add_argument("operation",choices=ACTIONS,nargs="?",default="profile")
    p.add_argument("--session",required=True,help="Existing session with read and execute capabilities")
    p.add_argument("--target")
    p.add_argument("--run")
    p.add_argument("--revision",type=int)
    p.add_argument("--tick",type=int)
    p.add_argument("--digest")
    p.add_argument("--after",type=int)
    p.add_argument("--limit",type=int)
    p.add_argument("--cursor",type=Path,help="Previous result with a continuation cursor")
    p=sub.add_parser("source")
    p.add_argument("--session",required=True,help="Existing read-authorized project session")
    p.add_argument("--revision")
    p.add_argument("--id",required=True)
    p.add_argument("--piece",type=int,nargs="+",help="Piece indices. Omit for the full registered mesh")
    p.add_argument("--lod",choices=["fine","coarse"],default="fine")
    p.add_argument("--allow-distribution",action="store_true",
                   help="Carry an existing source distribution grant into the derivative")
    p=sub.add_parser("material")
    p.add_argument("name",choices=sorted(PRESETS))
    p.add_argument("--overrides",type=Path)
    p=sub.add_parser("prepare",aliases=["fracture"])
    p.add_argument("recipe",type=Path)
    p=sub.add_parser("commit")
    p.add_argument("plan")
    p.add_argument("recipe",type=Path)
    p.add_argument("--request",required=True)
    p=sub.add_parser("revert")
    p.add_argument("transaction")
    p.add_argument("--request",required=True)
    p.add_argument("--base",type=int,required=True)
    for cmd in ["inspect","validate","connections","bind","preview","simulate","bake"]:
        p=sub.add_parser(cmd)
        source=p.add_mutually_exclusive_group(required=True)
        source.add_argument("--plan")
        source.add_argument("--collection")
        source.add_argument("--asset")
        if cmd in ("connections","inspect"):
            p.add_argument("--failed",nargs="*",default=[])
        if cmd=="inspect":
            p.add_argument("--part")
        if cmd in ("bind","simulate","bake"):
            p.add_argument("--options",type=Path)
        if cmd in ("preview","simulate","bake"):
            p.add_argument("--job",type=Path,required=True)
            p.add_argument("--materials",type=Path)
        if cmd in ("simulate","bake"):
            p.add_argument("--scenario",type=Path,required=True)
    opts=args.parse_args(argv)
    if not opts.library and opts.cmd not in ("material","source","observe","profile","events"):
        args.error("--library required")
    return opts


def execute(opts):
    cmd=opts.cmd
    if cmd in ("profile","events"):
        from telemetry import query
        args={key:getattr(opts,key) for key in ("after","limit","kind","part") if hasattr(opts,key)}
        return query(opts.job,profile=cmd=="profile",integrity=opts.integrity,**args)
    if cmd in ("source","observe"):
        from observe import client,observe
        import guestbuild as gb
        read_project=client(gb.cli(),opts.session)
        if cmd=="observe":
            cursor=None
            if opts.cursor:
                cursor=read(opts.cursor).get("cursor")
                check(isinstance(cursor,dict),"observe.cursor",opts.cursor,"Expected a result with a cursor")
            return observe(read_project,opts.run,opts.target,opts.operation,after=opts.after,
                 limit=opts.limit,cursor=cursor,expectedTick=opts.tick,
                 expectedDigest=opts.digest,revision=opts.revision)
        from source import cooked_source
        return cooked_source(read_project,opts.id,piece=opts.piece,lod=opts.lod,
                    revision=opts.revision,rights=dict(distribute=opts.allow_distribution))
    if cmd=="material":
        return response(opts.name,("overrides",read(opts.overrides) if opts.overrides else {}))
    library=Library(opts.library)
    if cmd=="list":
        return library.index()
    if cmd in ("prepare","fracture"):
        return library.draft(opts.recipe)
    if cmd=="commit":
        return library.commit(opts.plan,opts.recipe,opts.request)
    if cmd=="revert":
        return library.revert(opts.transaction,opts.request,opts.base)
    key=opts.asset
    if opts.plan:
        key=library.plan(opts.plan)["asset"]
    if opts.collection:
        key=library.index()["bindings"].get(opts.collection)
        check(key,"library.binding",opts.collection,"No active binding")
    asset=library.asset(key)
    if cmd=="inspect":
        return inspect(asset,part=opts.part,failed=opts.failed)
    if cmd=="validate":
        return validate(asset)
    if cmd=="connections":
        return dict(bonds=asset["bonds"],**paths(asset,failed=opts.failed))
    import guestbuild as gb
    if cmd=="bind":
        opts_data=read(opts.options) if opts.options else {}
        if opts_data.get("collision") in ("convex","compound"):
            with gb.sandbox() as p:
                return binding(asset,shape_call=p.call,**opts_data)
        return binding(asset,**opts_data)
    job=opts.job.resolve()
    check(not job.exists(),"job.exists",job,"Choose a fresh proof directory")
    materials=read(opts.materials) if opts.materials else {}
    with gb.sandbox() as p:
        if cmd=="preview":
            from preview import preview
            return preview(p,asset,job,materials=materials)
        from scenario import simulate
        return simulate(p,asset,job,read(opts.scenario),options=read(opts.options) if opts.options else {},
                        materials=materials,film=cmd=="bake")
def run(argv=None):
    opts=parse(argv)
    try:
        value=execute(opts)
        if opts.out:
            write(opts.out,value)
        else:
            print(json.dumps(value,separators=(",",":"),sort_keys=True,allow_nan=False))
        return 0
    except (ValueError,RuntimeError,OSError,TypeError,KeyError,IndexError,ArithmeticError) as exc:
        issue=getattr(exc,"diagnostic",dict(code="command.invalid",detail=str(exc)))
        print(json.dumps(dict(ok=False,error=issue),default=str),file=sys.stderr)
        return 2


if __name__=="__main__":
    raise SystemExit(run())
