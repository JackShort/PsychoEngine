// Domain sweep for the Psychoscript attachment path. The in-engine test in
// attention_route.py checks real mesh resolution, binding and committed poses.
import {readFileSync} from "node:fs"
import assert from "node:assert/strict"
import {createHash} from "node:crypto"
const read=path=>readFileSync(new URL(path,import.meta.url),"utf8")
const execute=Object.getPrototypeOf(async function(){}).constructor
const paths=["../author/attention.psy","../cook/attention.psy"]
const programs=paths.map(name=>new execute('ctx','call',read(name)))
const labels=j=>'cast'+String(j).padStart(3,'0')
let state=0x9eaafe5
const num=()=>{state=(Math.imul(state,1664525)+1013904223)>>>0;return state/4294967296}
const totals={seed:state,sources:paths.map(p=>createHash('sha256').update(read(p)).digest('hex')),
 trajectories:0,epochs:0,roster:0,pairs:0,retained:0,selections:0,invalid:0,assignments:0}
async function attach(fn,actors,plan,route){
  let bindings
  const cfg={plan,actors,profiles:{body:{joint:'head'}},cadences:[1,3,5,7,11],apply:true}
  if(route!==undefined)cfg.route=route
  const rows=actors.map(entity=>({entity,asset:'body',bound:true,meshId:'pin',partKey:11,assetKey:16,meshWords:[1,2,3,4,5,6,7,8]}))
  // Stable, intentionally different from numeric or source order.
  rows.reverse()
  const result=await fn({input:cfg,revision:7,task:'check'},async(op,p)=>{
    if(op==='plugin.subjects')return {rows:[]}
    if(op==='plugin.animation.inspect'){
      if(p.asset)return {binding:{bound:true,poseKeys:[{name:'head',joint:true,poseKey:44}],meshId:'pin'}}
      const i=p.cursor||0
      return {rows:rows.slice(i,i+27),cursor:i+27<actors.length?i+27:null}
    }
    assert.equal(op,'plugin.bind')
    assert.equal(p.base,7)
    bindings=p.bindings
    return {revision:8}
  })
  assert.equal(result.mode,'attached')
  assert.equal(result.count,Object.keys(bindings).length)
  return {result,bindings}
}
function leaders(plan,cast,frame,active){
  // Exhaustive independent reference. Every tied score is stable by id.
  const paired=new Map()
  for(const [a,b]of plan.pairs||[]) {paired.set(a,b);paired.set(b,a)}
  const list=[]
  for(const id of cast){
    if(paired.has(id)&&id>paired.get(id))continue
    const group=paired.has(id)?[id,paired.get(id)]:[id]
    const d=group.map(v=>Math.hypot(...frame.positions[v].map((x,i)=>x-frame.focus[i])))
    const score=group.some(x=>plan.keep.includes(x))?-1:
      Math.max(0,Math.min(...d)-(active.includes(id)?plan.margin:0))
    if(score<=plan.radius)list.push({group,score})
  }
  list.sort((a,b)=>a.score-b.score||a.group[0].localeCompare(b.group[0]))
  const chosen=[]
  for(const item of list.slice(0,plan.slots))
    if(chosen.length+item.group.length<=plan.slots)chosen.push(...item.group)
  return chosen
}
for(let round=0;round<64;round++){
  const cast=Array.from({length:96},(_,i)=>labels(i))
  const pairs=Array.from({length:16},(_,i)=>[labels(6*i),labels(6*i+1)])
  const k=round%4
  const plan={owner:cast[5],anchor:'beacon',pairs,keep:[cast[1],cast[9]],slots:6+2*k,
    interval:8+k,fade:4+k,radius:.5+k*1.25,margin:.25+k*.22}
  const n=28
  const positions=cast.map(()=>[num()*21-10,num()*3,num()*21-10])
  const samples=Array.from({length:n},(_,i)=>{
    for(const p of positions){p[0]+=num()-.5;p[1]+=(num()-.5)*.2;p[2]+=num()-.5}
    return {tick:1+i*plan.interval,focus:[i/4-3,1.4,Math.sin(i*.2)*1.9],
      positions:Object.fromEntries(cast.map((a,j)=>[a,positions[j].slice()]))}
  })
  const route={through:n*plan.interval,padding:round%2?.2:0,samples}
  const [a,b]=await Promise.all(programs.map(fn=>attach(fn,cast,plan,route)))
  assert.deepEqual(a,b)
  const base=await attach(programs[1],cast,plan)
  const wide=await attach(programs[1],cast,plan,{...route,padding:1.6})
  const trace=a.result.route
  assert.equal(trace.ranks,n)
  assert.equal(trace.roster,cast.length)
  for(const [i,id] of trace.actors.entries()){
    assert(wide.result.route.actors.includes(id))
    assert.deepEqual(a.bindings[id].Attention,base.bindings[id].Attention)
    assert.equal(a.bindings[id].Attention.cadence,trace.cadences[i])
    totals.assignments++
  }
  assert(trace.actors.includes(plan.owner))
  assert(plan.keep.every(x=>trace.actors.includes(x)))
  const subset=pairs.filter(([x,y])=>{
    assert.equal(trace.actors.includes(x),trace.actors.includes(y))
    return trace.actors.includes(x)
  })
  assert.deepEqual(a.bindings[plan.owner].AttentionPlan.pairs.filter(Boolean),subset.flat())
  let full=[],limited=[]
  for(const row of samples){
    full=leaders(plan,cast,row,full)
    limited=leaders({...plan,pairs:subset},trace.actors,row,limited)
    assert.deepEqual(full,limited)
    totals.selections+=full.length;totals.epochs++
  }
  totals.trajectories++;totals.roster+=cast.length;totals.retained+=trace.actors.length;totals.pairs+=pairs.length
}
const cast=['a','b','c','d']
const plan={owner:'a',pairs:[['b','c']],interval:4,fade:8,radius:2}
const row={tick:1,focus:[0,0,0],positions:{a:[0,1,0],b:[3.25,0,0],c:[99,0,0],d:[9,0,0]}}
const valid={samples:[row,{...row,tick:9}],through:15}
for(const fn of programs){
  const a=await attach(fn,cast,plan,valid)
  assert.equal(a.result.route.period,8)
  assert.equal(a.result.route.limit,3.25)
  assert.deepEqual(a.result.route.actors.slice().sort(),['a','b','c'])
  const fail=async(p,r=valid,c=cast)=>{await assert.rejects(attach(fn,c,p,r));totals.invalid++}
  await fail({...plan,radius:0})
  await fail({...plan,owner:'absent'})
  await fail({...plan,pairs:[...plan.pairs,['b','d']]})
  await fail({...plan,margin:-1})
  await fail({...plan,interval:.5})
  await fail({...plan,fade:0})
  await fail(plan,{...valid,through:17})
  await fail(plan,{...valid,through:8})
  await fail(plan,{...valid,samples:[row,row]})
  await fail(plan,{...valid,padding:-1})
  await fail(plan,{...valid,samples:[{...row,focus:[0,NaN,0]},valid.samples[1]]})
  await fail(plan,{...valid,samples:[{...row,focus:[0,0,1]},valid.samples[1]]})
  await fail(plan,{...valid,samples:[{...row,positions:{}},valid.samples[1]]})
}
console.log(JSON.stringify(totals,null,2))

