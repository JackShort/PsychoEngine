// Pure, deterministic authoring checks. Only generated records cross into a
// runtime invocation. No project access, project assets or engine internals.
import {buildHarness} from "../../../tools/cookcheck.mjs"
import assert from "node:assert/strict"
import {dirname, resolve} from "node:path"
import {fileURLToPath} from "node:url"
const root=resolve(dirname(fileURLToPath(import.meta.url)),"..")
const cook=buildHarness(root)
let count=0,pages=0,bytes=0
const run=(method,args={},files={})=>{
  const r=cook(method,args,files)
  count++
  pages=Math.max(pages,r.pages)
  bytes=Math.max(bytes,r.bytes)
  return r
}
const near=(a,b,epsilon=1e-7)=>assert.ok(Math.abs(a-b)<epsilon,[a,b].join(" vs. "))
const describe=run("describe").report
assert.equal(describe.version,1)
assert.equal(describe.runtime.config,false)
for (const [name,tool] of Object.entries(describe.methods)) run(name,tool.example)
assert.equal(run("create",{mesh:describe.meshExample}).report.counts.triangles,1)
const suite={}
for (const preset of ["banner","sheet","curtain","cape","sail","net"]){
  const {hashes,report,files}=run("create",{preset})
  const {source,records,probe}=files
  assert.equal(report.assetSha256,hashes.records)
  assert.equal(report.sourceSha256,hashes.source)
  assert.equal(report.probeAvailable,true)
  assert.deepEqual(probe.case.entities[0].components,records)
  assert.deepEqual(source,{schema:1,preset})
  const validated=run("validate",{},{source})
  assert.deepEqual(validated.report,report)
  assert.equal(Object.keys(validated.files).length,0)
  const compiled=run("compile",{source})
  const replay=run("compile",{},{source})
  assert.deepEqual(compiled.report,report)
  assert.deepEqual(compiled.hashes,replay.hashes)
  for (const [key,digest] of Object.entries(compiled.hashes)) assert.equal(digest,hashes[key])
  suite[preset]={sha256:report.assetSha256,counts:report.counts,massKg:report.massKg,areaM2:report.areaM2,cost:report.cost}
}
const sheet={schema:1,preset:"sheet",shape:{columns:2,rows:2}}
const initial=run("compile",{source:sheet})
const edited=run("edit",{patch:{material:{density:.38},maps:[
    {property:"density",group:"rail",value:.5},
    {property:"warp",edgeGroup:"hem",value:.9},
  ]},expected:initial.report.sourceSha256},{source:sheet})
assert.equal(edited.report.layout,"mini")
assert.equal(edited.report.binding,initial.report.binding)
assert.equal(edited.report.topology,initial.report.topology)
near(edited.report.massKg,.41)
assert.equal(edited.files.records.MiniTextile.compliance.filter(x=>x[1]===.9).length,2)
assert.equal(edited.files.records.MiniRender.mapB,undefined)
const undone=run("edit",{patch:{material:null,maps:null},source:edited.files.source})
assert.deepEqual(undone.report,initial.report)
const rebind=run("edit",{patch:{attachments:[]},source:sheet})
assert.equal(rebind.report.topology,initial.report.topology)
assert.notEqual(rebind.report.binding,initial.report.binding)
assert.equal(rebind.files.records.MiniAnchors,undefined)
const revised=run("edit",{patch:{shape:{width:1.1}},source:sheet})
assert.notEqual(revised.report.topology,initial.report.topology)
assert.notEqual(revised.report.binding,initial.report.binding)

const mesh={
  positions:[[0,0,0],[0,-1,0],[1,0,0],[1,-1,0]],
  ids:["a","b","c","d"],triangles:[[0,1,2],[2,1,3]],
  cornerUV:[[[0,0],[0,1],[.4,0]],[[.6,0],[.6,1],[1,1]]],
  groups:{top:{a:.65,c:1},base:["b","d"]},edgeGroups:{strap:[["b","c"]]}
}
const indexed=run("create",{attachments:[{id:"pin",group:"top",weight:.8}],
  maps:[{property:"bend",edgeGroup:"strap",value:.025}]},{mesh})
assert.equal(indexed.files.source.preset,"mesh")
assert.equal(indexed.report.counts.nodes,4)
assert.equal(indexed.report.counts.renderVertices,6)
assert.equal(indexed.report.diagnostics.uvSplitVertices,2)
near(indexed.files.records.MiniAnchors.weight[0],.52)
near(indexed.files.records.MiniTextile.bend[0],.025)
assert.equal(indexed.files.records.MiniAnchors.slots[3],0)
const rig={entity:"wearer",partKey:2,assetKey:5,meshId:"01020304".repeat(8),bone:{neck:{poseKey:0}}}
const neck={id:"neckline",group:"rail",target:"wearer",bone:"neck",transform:{offset:[0,.2,.05]}}
const animated=run("edit",{source:sheet,patch:{rig,attachments:[neck]}})
assert.equal(animated.report.probeAvailable,false)
assert.equal(animated.files.probe,undefined)
assert.equal(animated.files.records.MiniAnchors.nodes[0],0)
assert.equal(animated.files.records.MiniAnchors.meshWords[0],0x04030201)
assert.deepEqual(animated.report.dependencies,["wearer"])
const sail=run("create",{preset:"sail",shape:{breakLoad:125,duration:4}})
assert.equal(sail.report.counts.stitches,9)
assert.equal(sail.files.records.Stitches.load[8],125)
assert.equal(sail.files.records.Stitches.duration[8],4)
assert.equal(sail.files.records.Stitches.seam[8],sail.files.ids.seams.curved)
const full=run("create",{preset:"sheet",shape:{columns:11,rows:7}})
assert.equal(full.report.counts.nodes,96)
assert.equal(full.report.counts.triangles,154)
assert.equal(full.report.layout,"full")
const front=run("load",{source:sheet,wind:[0,0,8]}).report.load
const back=run("load",{source:sheet,wind:[0,0,-8]}).report.load
near(front.forceN[2],.6125*1.18*64)
near(front.forceN[2],-back.forceN[2])
near(front.torqueNm[0],-.5*front.forceN[2])
const edgeOn={...sheet,fabric:{skin:0,orientation:[0,Math.SQRT1_2,0,Math.SQRT1_2]}}
const edge=run("load",{source:edgeOn,wind:[0,0,8]}).report.load
near(Math.hypot(...edge.forceN),0)

let refused=0
const deny=(method,args,regex,files={})=>{
  assert.throws(()=>run(method,args,files),regex)
  refused++
}
deny("describe",{extra:1},/unknown field/)
deny("create",{mesh},/supply a file or inline object once/,{mesh})
deny("create",{solver:{bogus:0}},/unsupported control/)
deny("create",{fabric:{wind:[41,0,0]}},/outside/)
deny("create",{solver:{authority:false,returnImpulse:1}},/authoritative/)
deny("create",{solver:{authority:false},attachments:[{id:"rail",group:"rail",transfer:"auto"}]},/authoritative/)
deny("create",{preset:"cape",solver:{selfContact:true}},/work/)
deny("create",{preset:"sheet",shape:{columns:11,rows:7},solver:{sceneContact:true}},/scene casts/)
deny("create",{shape:{rows:47,columns:47}},/vertices/)
deny("create",{preset:"sail",compact:"mini"},/mini capacities/)
deny("create",{mesh:{...mesh,triangles:[[0,1,2],[1,2,3]]}},/same edge direction/)
deny("create",{mesh:{...mesh,ids:["a","b","b","c"]}},/duplicate ID/)
deny("create",{mesh:{...mesh,triangles:[[0,1,2],[2,1,0]]}},/duplicate face/)
deny("create",{mesh:{...mesh,triangles:[[0,1,2],[2,1,4]]}},/outside/)
deny("create",{mesh:{...mesh,positions:[[0,0,0],[0,-1,0],[0,-2,0],[1,0,0]]}},/degenerate/)
deny("create",{mesh:{...mesh,seams:[{id:"split",left:["a","d"],right:["c","b"]}]}},/boundary/)
deny("create",{attachments:[{id:"a",group:"rail"},{id:"b",group:"rail"}]},/already has an attachment/)
deny("create",{rig,attachments:[{...neck,target:"another"}]},/target must match/)
deny("create",{rig:{...rig,stale:true},attachments:[neck]},/stale/)
deny("create",{rig:{...rig,bound:false},attachments:[neck]},/unbound/)
deny("create",{rig,attachments:[{...neck,partKey:9}]},/partKey differs/)
deny("create",{rig:{...rig,meshId:"0".repeat(64)},attachments:[neck]},/zero is reserved/)
deny("create",{maps:[{property:"bend",edgeGroup:"hem",value:1}]},/no matching/)
deny("create",{maps:Array(2).fill({property:"warp",edgeGroup:"hem",value:1})},/overlapping/)
deny("edit",{source:sheet,patch:{schema:2}},/keep schema/)
deny("edit",{source:sheet,patch:{shape:{rows:4}},expected:"0".repeat(64)},/source changed/)
deny("validate",{source:sheet},/supply a file or inline object once/,{source:sheet})
deny("validate",{},/512 KiB/,{source:{...sheet,extra:"x".repeat(512*1024)}})
deny("validate",{},/only source/,{other:sheet})
deny("compile",{source:{schema:4}},/version 1/)
deny("load",{source:sheet,wind:[48,1,0]},/magnitude/)
console.log(JSON.stringify({suite,invocations:count,expectedRefusals:refused,maxOutputBytes:bytes,maxPages:pages,
  indexed:indexed.report.counts,boundary:full.report.counts,loads:{front,back,edge}}))
