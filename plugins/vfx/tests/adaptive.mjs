// Read back the actual published GPU flags, opacity and IDs and compare
// to same-tick PS observations. Restore an earlier checkpoint across tiers.
import {fixture} from "../../../tests/runtime/harness.mjs"
import {readFile,writeFile} from "node:fs/promises"
import {createHash} from "node:crypto"
import assert from "node:assert/strict"
import {resolve,join} from "node:path"
const [root,profile="standard"]=process.argv.slice(2)
const out=resolve(root)
const data=async k=>JSON.parse(await readFile(join(out,k+".json")))
const [auth,native]=await Promise.all([data("author"),data("native")])
const compact=profile==="compact",width=640,height=360
const read=[],commits=[]
const proof={profile,width,height,build:auth.build,package:auth.release,read,commits}
await fixture(async page=>{
    proof.browser=page.context().browser().version()
    proof.device=await page.evaluate(async seed=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(seed,0)
        globalThis.capture=async t=>{
            if(t<g.tick())g.restore(globalThis.checkpoint)
            while(g.tick()<t){
                const prior=g.tick()
                g.advance(Math.min(6,t-prior))
                if(g.tick()===prior)throw Error("Simulation stalled at "+prior)
            }
            if(t===60)globalThis.checkpoint=g.save()
            const digest=g.digest()
            if(t>180)return {tick:t,digest}
            await draw({eye:[0,1.24,3.32],target:[0,1.08,0],fov:48,alpha:1,jitter:false,
                        seconds:t/60,cut:true,clearGi:true,exposure:1})
            const b=await r.extensionData("vfx","counters",0,0,384,1)
            const counts=new Uint32Array(b.buffer,b.byteOffset,96)
            const rows=[]
            for(const offset of [0,counts[16]]){
                const data=await r.extensionData("vfx","particles",offset*64,0,64,1)
                const words=new Uint32Array(data.buffer,data.byteOffset,16)
                const vals=new Float32Array(data.buffer,data.byteOffset,16)
                rows.push({flags:words[14]&0xf7ff,id:words[15],alpha:vals[11]})
            }
            if(counts[0]!==t||counts[1]!==r.frame_number()||digest!==g.digest())throw Error("Frame mismatch")
            return {tick:t,digest,frame:counts[1],rows,live:[counts[16],counts[20]],
                mesh:counts[80],lights:counts[86],segments:counts[83],sprites:counts[6]+counts[7],additive:counts[7]}
        }
        return JSON.parse(r.report()).device
    },native.seed)
    for(const {tick:t,digest} of [...native.commits,native.commits[1]]){
        const x=await page.evaluate(t=>capture(t),t)
        assert.equal(x.digest,digest)
        commits.push({tick:t,digest})
        if(!x.rows)continue
        const expected=native.history.find(h=>h.tick===t)
        const {tier,emitters}=expected
        assert.deepEqual(x.live,emitters.map(v=>v.live))
        // The CLI emits shortest-roundtrip f32 decimals. Compare each at its native width.
        assert.deepEqual(x.rows,emitters.map(({alpha,id,flags})=>({alpha:Math.fround(alpha),id,flags})))
        if(expected.reducedFlash)assert.equal(x.additive,0)
        if(tier<=1||expected.reducedFlash){
            assert.equal(x.mesh+x.lights,0)
            assert(x.sprites>0)
        }else assert(x.mesh>0&&x.lights>0)
        const shot=await page.screenshot({path:join(out,profile+"-"+t+".png")})
        read.push({...x,tier,sha256:createHash("sha256").update(shot).digest("hex")})
    }
    assert.equal(read[1].sha256,read.at(-1).sha256,"Restored tier comparison")
    await writeFile(join(out,profile+".json"),JSON.stringify(proof,null,2))
    console.log(profile,auth.build,"matched",commits.length,"checkpoints and",read.length,"draws")
},{root:auth.export,client:auth.client,content:auth.client,width,height,compact})
