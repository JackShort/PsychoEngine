// Restore the same scene with no fluid allocator or live gas light.
import {readFile,mkdir,writeFile} from "node:fs/promises"
import {createHash} from "node:crypto"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"

const sdk=process.env.ENGINE_HOME
const {fixture}=await import(pathToFileURL(join(sdk,"tests/runtime/harness.mjs")))
const root=resolve(process.argv[2])
const read=async p=>JSON.parse(await readFile(p,"utf8"))
const digest=buf=>createHash("sha256").update(buf).digest("hex")
const manifest=await read(join(root,"verified.json"))
assert.equal(manifest.sdk.sha256,digest(await readFile(join(sdk,"sdk.json"))))
const profiles=process.argv[3]&&process.argv[3]!=="both"?[process.argv[3]]:["standard","compact"]
for(const profile of profiles){
  assert(["standard","compact"].includes(profile))
  const compact=profile==="compact"
  const width=compact?768:1152,height=compact?432:648
  const dir=join(process.argv[4]?resolve(process.argv[4]):root,profile)
  await mkdir(dir)
  const evidence={profile,width,height,sha256:manifest.sha256,sdk:manifest.sdk}
  for(const tag of ["core","active","removed"]){
    const expected=await read(join(root,tag,"control.json"))
    const active=tag==="active"
    assert.equal(expected.build,active?manifest.active:manifest.released)
    const web=join(root,tag,"web"),client="app-"+expected.build
    for(const [p,h] of Object.entries(expected.files))assert.equal(digest(await readFile(join(web,p))),h)
    const observed=evidence[tag]=[]
    await fixture(async(page,errors)=>{
      await page.evaluate(async()=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(world.game.seed,0)
      })
      for(const {tick,digest:ref,state} of expected.rows){
        const r=await page.evaluate(async tick=>{
          g.advance(tick-g.tick())
          const head=g.digest()
          const camera=JSON.parse(g.game_camera(1))
          await draw({...camera,alpha:1,seconds:tick/60,cut:true,jitter:false},8)
          const report=JSON.parse(r.report())
          const graph=JSON.parse(r.frame_graph())
          const sim=report.effects.simulation
          const play=JSON.parse(g.ledger()).play
          if(g.digest()!==head||g.tick()!==tick)throw Error("Draw changed simulation")
          return {tick,digest:head,state:play.state,weather:play.weather,
            frame:report.frame,packages:(report.extensions?.packages||[]).map(p=>p.id),
            systems:Object.keys(play.extensions||{}),extension:!!report.extensions,
            passes:(report.extensions?.packages||[]).flatMap(p=>p.passes.filter(s=>s.executed).map(s=>s.name)),
            occupied:Object.keys(graph).filter(k=>JSON.stringify(graph[k]).includes("fluids")),
            memory:report.memoryEstimate??null,lights:report.pluginLights??null,
            local:report.localLights,capacity:sim.capacity,submitted:sim.modeled.submitted}
        },tick)
        await writeFile(join(dir,"latest.json"),JSON.stringify({tag,...r},null,2)+"\n")
        assert.equal(r.digest,ref)
        assert.equal(r.state.ticks,tick)
        assert.ok(Math.abs(r.state.water.height-state.water.height)<1e-6)
        assert.deepEqual(r.packages,active?["fluids"]:[])
        assert.deepEqual(r.systems,active?["fluids"]:[])
        assert.equal(r.extension,active)
        assert.equal(r.capacity,256)
        assert(r.memory!==null)
        assert(Math.abs(r.weather.rain-.32)<.00001)
        assert(Math.abs(r.weather.wind-1.42)<.00001)
        if(active){
          assert(r.passes.some(s=>s.startsWith("plugin.fluids.")))
          assert.equal(r.lights.admitted,1)
          assert.equal(r.lights.rows[0].plugin,"fluids")
        }else{
          assert(!r.occupied.length&&!r.passes.length)
          assert(!r.lights?.admitted&&!r.lights?.sources?.length)
          assert(!r.local.some(s=>s.plugin))
        }
        const image=join(dir,tag+"-"+tick+".png")
        r.hash=digest(await page.screenshot({path:image}))
        observed.push(r)
        await writeFile(join(dir,"observations.json"),JSON.stringify(evidence,null,2)+"\n")
      }
      assert.deepEqual(errors,[])
      assert.equal(observed.at(-1).submitted,256)
    },{root:web,content:client,client,compact,width,height})
  }
  assert.deepEqual(evidence.core,evidence.removed)
  assert(evidence.active.some((r,i)=>r.hash!==evidence.core[i].hash))
  assert(evidence.active.some((r,i)=>r.memory>evidence.core[i].memory))
  evidence.verified=true
  await writeFile(join(dir,"observations.json"),JSON.stringify(evidence,null,2)+"\n")
  console.log("PASS",profile,evidence.core.length,"equivalent core frames, bytes",
      evidence.core.at(-1).memory,"→",evidence.active.at(-1).memory,"→",evidence.removed.at(-1).memory)
}
