// Capture exact exported WebGPU poses. Independent headless answers must match.
import {strict as check} from 'node:assert'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const root=path.resolve(process.argv[2])
const name=process.argv[3]||'voyage'
const info=JSON.parse(await readFile(path.join(root,name+'.json')))
const client='app-'+info.build
const dist=(a,b)=>Math.hypot(...a.map((v,i)=>v-b[i]))
// Socket labels are independent of the authored names in the rig.
const names=['pelvis','spine','neck','head','upperArm.L','lowerArm.L','hand.L','thigh.L',
  'calf.L','foot.L','upperArm.R','lowerArm.R','hand.R','thigh.R','calf.R','foot.R']
function point(m,p) {
  return [0,1,2].map(i=>m[12+i]+m[i]*p[0]+m[4+i]*p[1]+m[8+i]*p[2])
}
function checkPose(row,data) {
  const p=data.posture
  const errors=names.map((name,j)=>{
    const goal=p.achieved[j].slice(0,3)
    goal[1]+=.4
    return dist(row.joints[name].slice(12,15),goal)
  })
  row.jointErrorsM=errors
  row.maxJointM=Math.max(...errors)
  check(row.maxJointM<.00002,JSON.stringify({tick:row.tick,errors}))
  const pointers=['foot.L','foot.R','hand.L']
  row.tipErrorsM=pointers.map((name,i)=>{
    if (p.targets[i][3]<.999)return null
    const offset=i===2?[0,-.04,.03]:[0,-.13,.072]
    const m=row.joints[name]
    const goal=p.targets[i].slice(0,3)
    goal[1]+=.4
    const [x,y,z,w]=p.rotation[i]
    const [a,b,c]=offset
    const u=y*c-z*b,v=z*a-x*c,d=x*b-y*a
    goal[0]+=a+2*(w*u+y*d-z*v)
    goal[1]+=b+2*(w*v+z*u-x*d)
    goal[2]+=c+2*(w*d+x*v-y*u)
    return dist(point(m,offset),goal)
  })
  check(Math.max(...row.tipErrorsM)<.001,JSON.stringify(row.tipErrorsM))
  row.soles=pointers.slice(0,2).map(name=>point(row.joints[name],[0,-.13,.072]))
  const deckY=.4+.012*Math.sin(row.tick/60*2.72)
  check(Math.max(...row.soles.map(v=>Math.abs(v[1]-deckY)))<.001)
}
function render(){
  return async({tick,view})=>{
    if(tick>g.tick())g.advance(tick-g.tick())
    if(tick!==g.tick())throw Error('Clock mismatch')
    if(tick===27)globalThis.mid=g.save()
    const digest=g.digest()
    const cameras={
      full:{eye:[-1.66,1.96,4.26],target:[.14,1.47,.08],fov:35},
      lips:{eye:[.0,2.21,1.98],target:[0,2.14,.20],fov:24},
      shoes:{eye:[-.49,.62,1.22],target:[.08,.54,.04],fov:27},
      grip:{eye:[1.46,1.86,1.63],target:[.51,1.51,.35],fov:27}}
    const camera=cameras[view]
    await draw({...camera,sun:[.60,.74,.49],strength:3.0,fog:.013,exposure:1,
       audit:true,cut:true,clearGi:true,seconds:tick/60,jitter:false,alpha:1},3)
    const report=JSON.parse(r.report())
    const geometry=report.geometry.visuals
    const actor=geometry.audit.find(v=>v.id==='pilot')
    if(report.tick!==tick||report.frame!==r.frame_number()||actor?.status!=='submitted'||
       geometry.missingClips || geometry.unresolvedTargets) throw Error('Unresolved character')
    const data=await r.diagnosticFrame(g,JSON.stringify({low:actor.tag,high:actor.tag,
      passes:['emission'],overlays:[]}))
    const pose=JSON.parse(data.report).pose
    const joints=Object.fromEntries(pose.joints.filter(v=>v.socket).map(v=>[v.socket,v.matrix]))
    if(g.digest()!==digest) throw Error('Diagnostic render modified simulation')
    return {tick,digest,frame:report.frame,camera,view,joints,
      morphs:actor.morphs,clip:actor.clips[0],vertices:pose.vertexSamples}
  }
}
for(const compact of [false,true]){
  const width=compact?720:960,height=compact?480:640
  const dir=path.join(root,compact?'compact':'standard',name)
  await mkdir(dir,{recursive:true})
  await fixture(async page=>{
    await page.evaluate(async()=>{await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))})
    const rows=[]
    for(const [tick,view] of [[12,'full'],[15,'lips'],[21,'lips'],[24,'lips'],[27,'lips'],
      [35,'shoes'],[45,'grip'],[53,'full'],[65,'full'],[86,'full']]){
      const expected=info.checks[tick]
      if(!expected)continue
      const row=await page.evaluate(render(),{tick,view})
      check.equal(row.digest,expected.digest,'native/browser mismatch at '+tick)
      if(expected.posture) checkPose(row,expected)
      row.image=tick+'-'+view+'.png'
      const image=await page.screenshot({path:path.join(dir,row.image)})
      row.sha256=createHash('sha256').update(image).digest('hex')
      rows.push(row)
    }
    if(info.checks[86] && info.checks[27]){
      const replay=await page.evaluate(()=>{g.restore(mid);g.advance(59);return g.digest()})
      check.equal(replay,info.checks[86].digest)
    }
    await writeFile(path.join(dir,'frames.json'),JSON.stringify(rows,null,2))
    console.log(name,rows.length,compact?'compact':'standard','native and WebGPU match')
  },{root:info.export,client,content:client,width,height,compact})
}
