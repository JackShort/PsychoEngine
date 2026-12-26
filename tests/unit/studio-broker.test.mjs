// The studio's side of the host with a journal in memory: no engine, no page and no card.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createStudioBroker} from '../../tools/live/host.mjs'

/** Keeps revisions as the engine does: each has a parent, a message and the operations that made it. */
function journal(){
  const rows=[{revision:'r0',parent:null,message:'Start',ops:[]}]
  const log=[],refuse={apply:false,revert:false}
  let live={build:'b_r0',revision:'r0'}
  const head=()=>rows.at(-1).revision
  const commit=(message,ops)=>{rows.push({revision:'r'+rows.length,parent:head(),message,ops});return head()}
  const runPe=async(op,args)=>{
    log.push([op,args])
    await new Promise(r=>setTimeout(r,2))
    if(op==='session.attach')return {revision:head()}
    if(op==='scene.patch'){
      if(args.base!==head())throw Error('revision_conflict')
      return {revision:commit(args.message??'scene.patch',args.ops)}
    }
    if(op==='revision.revert'){
      if(args.base!==head())throw Error('revision_conflict')
      if(refuse.revert)throw Error('revert refused')
      return {revision:commit(args.message??'Revert '+args.revision,[{undoes:args.revision}])}
    }
    if(op==='revision.list')return {rows:[...rows].reverse().slice(0,args.limit)}
    if(op==='build.create')return {id:args.revision}
    if(op==='job.wait')return {state:'succeeded',result:{build:'b_'+args.job}}
    if(op==='runtime.preflight')return {compatible:true}
    if(op==='runtime.apply'){if(refuse.apply)throw Error('no room on the card');return {applied:[]}}
    throw Error('unexpected '+op)
  }
  const broker=createStudioBroker({config:{session:'s'},runPe,ensureAttachment:async()=>'a',
    getLiveState:()=>({...live}),setLiveState:n=>{live={...live,...n}}})
  return {rows,log,refuse,head,commit,live:()=>live,act:req=>broker.handleAction(req)}
}
const move=(message,x=1)=>({op:'patch',message,ops:[{op:'set',entity:'desk',component:'Transform',field:'translation',value:[x,0,0]}]})

test('an edit carries its line for the history',async()=>{
  const j=journal()
  const res=await j.act(move('Moved desk by 1 m along X'))
  assert.equal(res.ok,true);assert.equal(res.revision,'r1')
  assert.equal(j.rows[1].message,'Moved desk by 1 m along X');assert.equal(j.live().revision,'r1')
  await j.act({op:'patch',ops:[]})
  assert.equal(j.rows[2].message,'scene.patch')
})

test('edits that come at the same time wait for each other',async()=>{
  const j=journal()
  const all=await Promise.all([1,2,3,4].map(x=>j.act(move('Step '+x,x))))
  assert.deepEqual(all.map(r=>r.revision),['r1','r2','r3','r4'])
  assert.deepEqual(j.rows.map(r=>r.message),['Start','Step 1','Step 2','Step 3','Step 4'])
})

test('the project gives back an edit that the running game cannot take',async()=>{
  const j=journal()
  await j.act(move('First'))
  j.refuse.apply=true
  const res=await j.act(move('Second'))
  assert.match(res.error,/no room on the card/);assert.equal(res.rolledBack,true)
  assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r2'}])
  assert.deepEqual(j.live(),{build:'b_r1',revision:'r1'})
  j.refuse.revert=true
  const both=await j.act(move('Third'))
  assert.equal(both.rolledBack,false);assert.match(both.error,/rollback error/)
})
