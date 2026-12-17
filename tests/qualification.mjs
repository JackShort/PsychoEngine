// Run after the native oracle. Paths default to target/{client,verification,
// qualification}. See docs/qualification.md for the full reproduction steps.
import {serve,openGPU,observe} from "./harness.mjs"
import {certify,measureBoundary} from "./qualification.browser.mjs"
import fs from "node:fs"
import path from "node:path"
import os from "node:os"
import assert from "node:assert/strict"
import crypto from "node:crypto"
import {execFileSync} from "node:child_process"

const directory=process.env.QUALIFICATION_DIR||"target/qualification"
const target=path.resolve("target")
function relative(value){
  const name=path.relative(target,path.resolve(value))
  assert.ok(name&&!name.startsWith("..")&&!path.isAbsolute(name),"Use a path below target/")
  return name.replaceAll(path.sep,"/")
}
const folder=relative(directory)
const release=relative(path.join(target,process.env.CLIENT||"client"))
const verification=relative(path.join(target,process.env.VERIFICATION||"verification"))
assert.notEqual(release,verification)
const sha=p=>crypto.createHash("sha256").update(fs.readFileSync(p)).digest("hex")
const hash=dir=>sha(path.join(target,dir,"player_bg.wasm"))
const read=p=>JSON.parse(fs.readFileSync(path.join(directory,p)))
const run={started:new Date().toISOString(),platform:os.platform(),os:os.release(),arch:os.arch(),
  cpu:os.cpus()[0]?.model??null,node:process.version,conditions:process.env.QUALIFICATION_NOTES||null}
const checkRows=rows=>{
  assert.equal(rows.length,24)
  for(const runner of ["rust","psychoscript-native","psychoscript-wasm"]){
    for(const actors of [1,100,200,1000]){
      for(const batched of [false,true]){
        const item=rows.find(r=>r.runner===runner&&r.actors===actors&&r.batched===batched)
        assert.ok(item,runner+" missing size "+actors)
        const expected=Math.ceil(1000/actors)
        assert.equal(item.repetitions,expected)
        assert.equal(item.callsPerSample,expected*(batched?1:actors))
        assert.equal(item.decisionsPerSample,actors*expected)
        assert.equal(item.samplesMs.length,21)
        assert.ok([item.firstMs,...item.samplesMs].every(ms=>Number.isFinite(ms)&&ms>0),"insufficient timing resolution")
        const sorted=[...item.samplesMs].sort((a,b)=>a-b)
        assert.equal(item.p50,sorted[10])
        assert.equal(item.p95,sorted[19])
      }
    }
  }
}
let server,browser
try{
  const native=read("native.json")
  assert.equal(native.summary.suffixes.length,4)
  for(const samples of Object.values(native.samples))assert.equal(samples.length,10000)
  assert.equal(native.failures.length,2)
  const sha256=hash(release),verificationSha256=hash(verification)
  assert.notEqual(sha256,verificationSha256)
  Object.assign(run,{sha256,verificationSha256,nativeSha256:sha(path.join(directory,"native.json"))})
  if(process.env.QUALIFICATION_PREPARED!=="1"){
    execFileSync(process.env.PYTHON||"python3",["-B","tests/qualification.py",
      "--engine",process.env.ENGINE||"target/release/engine","--client",path.join(target,release)],
      {stdio:"inherit",timeout:150000})
  }
  const sdk=read("gameplay/native.json")
  assert.equal(sdk.artifacts["player_bg.wasm"],sha256,"public project used another player")
  for(const name of ["orders.psbc","world.json"])assert.equal(sdk.artifacts[name],sha(path.join(directory,"gameplay",name)))
  server=await serve("target",{fixture:true})
  browser=await openGPU({args:["--disable-gpu"]})
  const page=await browser.newPage()
  const errors=observe(page)
  // The standalone fixture page is same-origin. Ask Chromium for its finer
  // isolated clock and still amortize short call durations over fixed blocks.
  await page.route(server.url,async route=>{
    const response=await route.fetch()
    await route.fulfill({response,headers:{...response.headers(),
      "cross-origin-opener-policy":"same-origin","cross-origin-embedder-policy":"require-corp"}})
  })
  await page.goto(server.url)
  const comparison=await page.evaluate(certify,{release,folder})
  assert.deepEqual(comparison.suffixesWasm.map(s=>[s.from,s.states,s.digest]),
    native.summary.suffixes.map(s=>[s.from,s.states,s.digest]))
  const costs=await page.evaluate(measureBoundary,{verification,folder})
  assert.deepEqual(errors,[])
  const benchmark=native.benchmark.concat(costs)
  checkRows(benchmark)
  assert.equal(hash(release),sha256)
  assert.equal(hash(verification),verificationSha256)
  assert.equal(sha(path.join(directory,"native.json")),run.nativeSha256)
  const report={verdict:"pass",browser:browser.version(),...run,...comparison,benchmark}
  fs.writeFileSync(path.join(directory,"checked.json"),JSON.stringify(report))
  console.log(report.verdict,report.compared,"states",report.digest)
  console.log("Replay states",report.suffixesWasm.map(s=>s.states),"worker recovery",report.worker)
  console.log("Atomic faults",report.failures,report.gameplay.faults)
  for(const row of benchmark)console.log(row.runner,row.actors,row.batched?"batch":"single",
    row.p50.toFixed(6),row.p95.toFixed(6))
}catch(error){
  const report={verdict:"failed",...run,error:String(error),stack:error.stack}
  if(fs.existsSync(directory))fs.writeFileSync(path.join(directory,"last-failure.json"),JSON.stringify(report,null,2))
  throw error
}finally{
  await browser?.close()
  await server?.close()
}
