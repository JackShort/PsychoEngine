// The ground of a landscape in a browser (highland.venom, docs/terrain.md).
// Seen straight down, a hole must show the floor of the room below it, and
// painted ground its material. Along two even camera moves no part of the
// picture may change in one step far more than in the steps beside it: that
// is how bounce light, shadows or a switching mesh would show. Colours are
// linear and come without jitter and screen effects.
//
// node tests/e2e/landscape.mjs EXPORT, where EXPORT holds author.json
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const width=960,height=540
const plain={jitter:false,effects:false}

// Mean colour of a small square in the middle of a view.
const middle=(page,lens)=>page.evaluate(async lens=>{
  const c={...lens,seconds:g.tick()/60}
  await draw({...c,cut:true,clearGi:true},1);await draw(c,24)
  const [w,h]=JSON.parse(r.report()).internal.slice(2),n=16
  const px=await r.linearPixels((w-n)>>1,(h-n)>>1,n,n)
  return [0,1,2].map(k=>{let s=0;for(let i=k;i<px.length;i+=3)s+=px[i];return s*3/px.length})
},{...plain,...lens})

// The largest change of a 32 pixel block in one step, over its change in the
// two steps before and after, as a share of the picture's mean light.
const move=(page,{from,to,look,steps})=>page.evaluate(async({from,to,look,steps,plain})=>{
  const at=t=>{const eye=from.map((v,i)=>v+(to[i]-v)*t);return {...plain,eye,target:eye.map((v,i)=>v+look[i]),fov:55,seconds:g.tick()/60}}
  await draw({...at(0),cut:true,clearGi:true},1);await draw(at(0),60)
  const [w,h]=JSON.parse(r.report()).internal.slice(2),B=32,W=w/B|0,H=h/B|0
  let last,light=0;const change=[]
  for(let k=0;k<=steps;k++){
    await draw(at(k/steps),4)
    const px=await r.linearPixels(0,0,w,h),a=new Float32Array(W*H)
    for(let y=0;y<H*B;y++)for(let x=0;x<W*B;x++){const i=3*(y*w+x);a[(y/B|0)*W+(x/B|0)]+=(px[i]+px[i+1]+px[i+2])/3/B/B}
    light+=a.reduce((s,v)=>s+v,0)/a.length/(steps+1)
    if(last)change.push(a.map((v,i)=>Math.abs(v-last[i])))
    last=a
  }
  let worst={over:0}
  for(let j=0;j<W*H;j++){
    const v=change.map(c=>c[j])
    v.forEach((q,step)=>{
      const beside=Math.max(...[-2,-1,1,2].map(k=>v[step+k]??0))
      if((q-beside)/light>worst.over)worst={over:(q-beside)/light,beside:beside/light,step,column:j%W,row:j/W|0}
    })
  }
  return worst
},{from,to,look,steps,plain})

const results={}
await fixture(async page=>{
  await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id);g.advance(60)})
  const down=(x,z)=>({eye:[x,10,z+.01],target:[x,-20,z],fov:30})
  const [room,sand,grass]=[await middle(page,down(22,14)),await middle(page,down(-29,-10)),await middle(page,down(60,40))]
  Object.assign(results,{room,sand,grass})
  check.ok(room[0]>1.5*room[1],`the room's brown floor shows through the hole: ${room}`)
  check.ok(sand[0]>sand[1]&&sand[1]>sand[2],`painted sand: ${sand}`)
  check.ok(grass[1]>1.2*grass[0],`grass: ${grass}`)

  results.moves={
    along:await move(page,{from:[300,150,300],to:[300,150,270],look:[60,-40,-120],steps:30}),
    upward:await move(page,{from:[60,45,-300],to:[60,75,-300],look:[-40,-10,-120],steps:30}),
  }
  await writeFile(join(folder,'landscape.json'),JSON.stringify(results,null,1))
  console.log(JSON.stringify(results))
  for(const [name,worst] of Object.entries(results.moves))check.ok(worst.over<.1,`${name}: ${JSON.stringify(worst)}`)
},{root:game.export,client:content,content,width,height})
