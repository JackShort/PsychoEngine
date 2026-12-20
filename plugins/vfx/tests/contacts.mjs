// Read the renderer's committed contact points at tick 2 on both sides
// of a restore. Shader work and extra draws cannot change the simulation.
import {fixture} from "../../../tests/runtime/harness.mjs"
import {readFile,writeFile} from "node:fs/promises"
import {resolve,join} from "node:path"
import assert from "node:assert/strict"
const [root,profile="standard"]=process.argv.slice(2)
const out=resolve(root)
const read=async name=>JSON.parse(await readFile(join(out,name+".json")))
const [auth,native]=await Promise.all([read("author"),read("states")])
const compact=profile==="compact",width=640,height=360,client=auth.client
const proof={release:auth.release,build:auth.build,revision:auth.revision,profile,width,height}
await fixture(async page=>{
    proof.browser=page.context().browser().version()
    const test=await page.evaluate(async seed=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(seed,0)
        async function sample(){
            const before=g.digest()
            await draw({eye:[0,1.5,5],target:[0,.6,0],fov:48,alpha:1,jitter:false,
                seconds:g.tick()/60,exposure:1,cut:true,clearGi:true})
            const b=await r.extensionData("vfx","particles",0,0,5*64,1)
            const v=new Float32Array(b.buffer,b.byteOffset,80)
            const report=JSON.parse(r.report())
            return {before,after:g.digest(),tick:g.tick(),frame:r.frame_number(),
                heights:[1,17,33,49,65].map(i=>v[i]),device:report.device}
        }
        const states=[],views=[]
        let snap
        for(let tick=1;tick<=8;tick++){
            g.advance(1)
            states.push({tick:g.tick(),digest:g.digest()})
            if(tick===1)snap=g.save()
            if(tick===2)views.push(await sample())
        }
        g.restore(snap)
        g.advance(1)
        views.push(await sample())
        return {states,views}
    },native.seed)
    Object.assign(proof,test)
    await writeFile(join(out,profile+".json"),JSON.stringify(proof,null,2))
    assert.deepEqual(test.states,native.timeline)
    for(const r of test.views){
        assert.equal(r.tick,2)
        assert.equal(r.before,native.timeline[1].digest)
        assert.equal(r.before,r.after)
        const values=["ray","sweep","field","filtered","outside"].map(name=>native.samples[1][name].y)
        r.heights.forEach((y,i)=>assert(Math.abs(y-values[i])<.00001,JSON.stringify(r)))
    }
    assert.deepEqual(test.views[0].heights,test.views[1].heights)
    console.log(profile,auth.build,"8 commits, restored GPU heights",test.views[0].heights)
},{root:auth.export,client,content:client,width,height,compact})
