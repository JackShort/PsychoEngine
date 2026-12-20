// Independently rebuild the ordered strips and inspect all 2,048 GPU
// neighbors and cumulative lengths, including unused rows after a drain.
import {fixture} from "../../../tests/runtime/harness.mjs"
import {readFile,writeFile} from "node:fs/promises"
import {createHash} from "node:crypto"
import assert from "node:assert/strict"
import {resolve,join} from "node:path"
const [root,profile="standard"]=process.argv.slice(2)
const out=resolve(root)
const data=async k=>JSON.parse(await readFile(join(out,k+".json")))
const [auth,native]=await Promise.all([data("author"),data("native")])
const compact=profile==="compact",width=800,height=450
const proof={build:auth.build,release:auth.release,profile,width,height,frames:[]}
await fixture(async page=>{
    proof.browser=page.context().browser().version()
    proof.device=await page.evaluate(async seed=>{
        await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
        g.reset(seed,0)
        globalThis.measure=async t=>{
            const slots=2048
            if(t<g.tick())g.restore(globalThis.saved)
            while(g.tick()<t){
                const start=g.tick()
                g.advance(Math.min(t-start,4))
                if(g.tick()===start)throw Error("Motion stalled at tick "+start)
            }
            if(t===14)globalThis.saved=g.save()
            const digest=g.digest()
            await draw({eye:[0,1.5,5.18],target:[0,1.5,0],fov:48,alpha:1,jitter:false,
                        seconds:t/60,cut:true,clearGi:true,exposure:1})
            const words=async (name,count)=>{
                const b=await r.extensionData("vfx",name,0,0,count*4,1)
                return new Uint32Array(b.buffer,b.byteOffset,count).slice()
            }
            const counts=await words("counters",96)
            const particles=await words("particles",slots*16)
            const links=await words("links",slots*2)
            const arc=await words("lengths",slots*2)
            const spans=new Float32Array(arc.buffer)
            const floats=new Float32Array(particles.buffer)
            if(counts[0]!==t||counts[1]!==r.frame_number()||digest!==g.digest())throw Error("Observation disagrees with rendered frame")
            const last=new Map(),expected=new Uint32Array(slots*2).fill(slots)
            const sum=new Float64Array(slots)
            let segments=0,maxError=0,longest=0,chains=0,maxChord=0
            for(let i=0;i<slots;i++){
                const flags=particles[i*16+14]
                if(i<counts[82]){
                    if(!(flags&4))throw Error("Missing ribbon row "+i)
                    const key=flags&0x0fff0000
                    const predecessor=last.get(key)
                    if(predecessor!==undefined&&!(flags&2048)){
                        const k=predecessor*16,j=i*16
                        const length=Math.hypot(floats[k]-floats[j],floats[k+1]-floats[j+1],floats[k+2]-floats[j+2])
                        if(length>.6)throw Error("Crossed a discontinuity at "+t+", row "+i+" by "+length)
                        maxChord=Math.max(maxChord,length)
                        sum[i]=sum[predecessor]+length
                        expected[i*2]=predecessor
                        expected[2*predecessor+1]=i
                        segments++
                    }else chains++
                    last.set(key,i)
                }
                maxError=Math.max(maxError,Math.abs(sum[i]-spans[2*i+1]))
                longest=Math.max(longest,sum[i])
            }
            let mismatches=0
            for(let i=0;i<slots*2;i++)mismatches+=Number(links[i]!==expected[i])
            return {tick:t,frame:counts[1],digest,segments,chains,longest,maxError,mismatches,maxChord,
                    instances:last.size,live:counts[2],knots:counts[82],edges:counts[83],cuts:counts[84]}
        }
        return JSON.parse(r.report()).device
    },native.seed)
    const sequence=native.commits.filter(x=>x.tick<=135)
    for(const {tick,digest} of [...sequence,sequence.find(v=>v.tick===42)]){
        const row=await page.evaluate(t=>measure(t),tick)
        const history=native.history.find(v=>v.tick===tick)
        assert.equal(row.digest,digest)
        assert.equal(row.live,history.live)
        assert.equal(row.knots,history.live)
        assert.equal(row.mismatches,0)
        assert.equal(row.segments,row.edges)
        assert(row.maxError<.00001)
        assert.equal(row.instances,tick===135?0:tick>=43?1:2)
        assert.equal(row.chains,tick===135?0:tick>=43?3:tick>=16?4:2)
        assert(row.maxChord<=1/256,"unexpected gap after pause, teleport or saturation")
        if(tick===42||tick===16||tick===43||tick===135){
            const png=await page.screenshot({path:join(out,profile+"-"+tick+".png")})
            row.image=createHash("sha256").update(png).digest("hex")
        }
        proof.frames.push(row)
    }
    const a=proof.frames.find(x=>x.tick===42),b=proof.frames.at(-1)
    assert.equal(a.image,b.image)
    assert.equal(a.knots,2048)
    assert.equal(proof.frames.at(-2).edges,0)
    await writeFile(join(out,profile+".json"),JSON.stringify(proof,null,2))
    console.log(profile,auth.build,"verified",proof.frames.length,"draws at 2048 slots,",a.edges,"segments,",a.chains,"strips.")
},{root:auth.export,client:auth.client,content:auth.client,width,height,compact})
