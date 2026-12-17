"""Add and remove a simulation + material inspection graph in a private branch.

Pass a clean, matching build produced by tests/base-game.py. No edits are
made to the source checkout, its asset records, exports or main branch.
"""
from pathlib import Path
import argparse, json, subprocess
from variant import variant,root

def token(name):
    value=2166136261
    for byte in name.encode():value=((value^byte)*16777619)&0xffffffff
    return value

# First tick publishes four words. Even ticks publish one, every third
# tick publishes nothing. Unused bytes must be cleared on shrink, whereas
# a skipped publication retains both its value and publication time.
source=f'''(module
 (import "psy_v2" "publish" (func $publish (param i32 i32 i32 i32 i32) (result i32)))
 (memory (export "memory") 1)
 (func (export "state_ptr") (result i32) i32.const 128)
 (func (export "step") (param i32) (result i32) (local $v i32)
    i32.const 128 i32.load i32.const 1 i32.add local.set $v
    i32.const 128 local.get $v i32.store
    i32.const 132 local.get $v i32.const 7 i32.add i32.store
    i32.const 136 local.get $v i32.const 8 i32.add i32.store
    i32.const 140 local.get $v i32.const 9 i32.add i32.store
    local.get $v i32.const 3 i32.rem_u
    if
      i32.const {token("signal")} i32.const 128
      i32.const 16 i32.const 4 local.get $v i32.const 1 i32.and select
      i32.const 0 i32.const 0 call $publish drop
    end
    i32.const 0))'''
g={"abi":1,"budget":{"bytes":448,"invocations":1,"vertices":0},"resources":{
    "signal":{"kind":"buffer","bytes":16,"format":"vec4u","channel":"signal"},
    "measured":{"kind":"buffer","bytes":32,"format":"vec4u"}
},"passes":[{
    "id":"measure","stage":"compute","groups":[1,1,1],"workgroup":[1,1,1],
    "bindings":[{"resource":"signal","name":"cpu"},{"resource":"measured","name":"gpu","access":"readWrite"},
                {"resource":"@albedo:grass","name":"colorMap"},{"resource":"@response:grass","name":"responseMap"}],
    "source":"""@compute @workgroup_size(1) fn cs_main(){
      gpu[0]=cpu[0];
      let rgb=textureLoad(colorMap,vec2i(2,3),0);
      let orm=textureLoad(responseMap,vec2i(2,3),0);
      gpu[1]=vec4u(oe.ids.x,pack4x8unorm(rgb),pack4x8unorm(orm),textureDimensions(colorMap).x);
    }"""
}]}
caps=["channel.write","gpu.frame","gpu.channels","gpu.compute","gpu.storage","gpu.materials"]
op={"op":"plugin.install","id":"meter","wat":source,"manifest":{
    "abi":2,"profile":"simulation-v2","version":"1.0.0","targets":["headless","web"],
    "imports":["psy_v2.publish"],"capabilities":caps,"limits":{"fuel":10000,"memoryPages":1,"hostCalls":4,"outputs":4},
    "simulation":{"systems":["postPhysics"],"stateBytes":4,"channels":{"signal":{"maxBytes":16}}},
    "gpu":g},"grants":caps}
p=argparse.ArgumentParser()
p.add_argument("source",type=Path)
p.add_argument("out",type=Path)
p.add_argument("--engine",type=Path,default=root/"target/release/engine")
p.add_argument("--build-only",action="store_true")
args=p.parse_args()
base=args.source.resolve()
out=args.out.resolve()
if not (out/"author.json").exists():
    print(variant(base,out,[op],args.engine.resolve()),flush=True)
if not args.build_only:
    subprocess.run(["node","tests/gpu-channels.mjs",out],cwd=root,check=True)
