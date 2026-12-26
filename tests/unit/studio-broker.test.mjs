// The studio's side of the host with a journal in memory: no engine, no page and no card.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createStudioBroker} from '../../tools/live/host.mjs'

/** Keeps revisions as the engine does: each has a parent, a message and the operations that made it. */
function journal(){
  const rows=[{revision:'r0',parent:null,message:'Start',ops:[]}]
  const log=[],refuse={apply:false,revert:false,build:null,slow:0}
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
      if(refuse.meanwhile){refuse.meanwhile();refuse.meanwhile=null;throw Error('revision_conflict')}
      if(refuse.revert===true||refuse.revert===args.revision)throw Error('revert refused')
      if(rows.some(r=>r.ops[0]?.undoes===args.revision))return {unchanged:true,revision:head()}
      return {revision:commit(args.message??'Revert '+args.revision,[{undoes:args.revision}])}
    }
    if(op==='revision.list')return {rows:[...rows].reverse().slice(0,args.limit)}
    if(op==='build.create'){
      if(args.revision===refuse.build)throw Error('cannot be built')
      return {id:args.revision}
    }
    if(op==='job.wait'&&refuse.slow)await new Promise(r=>setTimeout(r,refuse.slow))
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

test('undo and redo walk through the edits, however many',async()=>{
  const j=journal()
  for(const n of [1,2,3])await j.act(move('Step '+n,n))
  const undone=[]
  for(let i=0;i<3;i++)undone.push((await j.act({op:'undo'})).did)
  assert.deepEqual(undone,['Undid: Step 3','Undid: Step 2','Undid: Step 1'])
  assert.deepEqual(j.rows.slice(4).map(r=>r.ops[0].undoes),['r3','r2','r1'])
  assert.equal(j.rows.at(-1).message,'Undid: Step 1')
  assert.equal((await j.act({op:'redo'})).did,'Did again: Step 1')
  assert.equal((await j.act({op:'redo'})).did,'Did again: Step 2')
  assert.equal((await j.act({op:'undo'})).did,'Undid: Step 2')
  // A new edit ends what could be done again.
  await j.act(move('Other'))
  assert.match((await j.act({op:'redo'})).error,/Nothing to redo/)
})

test('without an edit of its own, undo goes back through what others did and never to and fro',async()=>{
  const j=journal()
  j.commit('An agent paints',[{}]);j.commit('An agent moves',[{}])
  assert.equal((await j.act({op:'undo'})).did,'Undid: An agent moves')
  assert.equal((await j.act({op:'undo'})).did,'Undid: An agent paints')
  assert.match((await j.act({op:'undo'})).error,/Nothing to undo/)
  assert.equal((await j.act({op:'redo'})).did,'Did again: An agent paints')
  // An edit by hand comes first, also when an agent has written since.
  await j.act(move('By hand'));j.commit('An agent again',[{}])
  // and so does what was done again here.
  assert.equal((await j.act({op:'undo'})).did,'Undid: By hand')
  assert.equal((await j.act({op:'undo'})).did,'Undid: An agent paints')
  assert.equal((await j.act({op:'undo'})).did,'Undid: An agent again')
  assert.match((await j.act({op:'undo'})).error,/Nothing to undo/)
})

test('an undo that meets the change of an agent just then is tried again',async()=>{
  const j=journal()
  await j.act(move('By hand'))
  j.refuse.meanwhile=()=>j.commit('An agent',[{}])
  assert.equal((await j.act({op:'undo'})).did,'Undid: By hand')
  assert.deepEqual(j.rows.slice(2).map(r=>r.message),['An agent','Undid: By hand'])
})

test('an undo that the game cannot show stays to be tried again, and one in conflict makes way',async()=>{
  const j=journal()
  await j.act(move('First'));await j.act(move('Second'))
  j.refuse.apply=true
  assert.match((await j.act({op:'undo'})).error,/rolled back cleanly/)
  j.refuse.apply=false;j.refuse.revert='r2'
  assert.match((await j.act({op:'undo'})).error,/^Second can't be undone: revert refused$/)
  assert.equal((await j.act({op:'undo'})).did,'Undid: First')
})

test('the list of what can be placed has the models and prefabs, and their sizes',async()=>{
  const assets={desk:{format:'model',settings:{report:{min:[-1,0,-.5],max:[1,.8,.5]}}},tone:{format:'audio'}}
  const broker=createStudioBroker({config:{session:'s'},getLiveState:()=>({}),setLiveState(){},runPe:async(op,a)=>{
    if(op==='asset.list')return {rows:Object.entries(assets).map(([id,v])=>({id,format:v.format})),cursor:null}
    if(op==='asset.inspect')return {asset:assets[a.id]}
    if(op==='prefab.list')return {prefabs:{seat:{Transform:{scale:[1,2,1]},Visual:{kind:'model',asset:'desk'}}}}
    throw Error('unexpected '+op)
  }})
  const ask=more=>broker.handleAction({op:'placeable',...more})
  assert.deepEqual((await ask()).items,[{kind:'model',id:'desk'},{kind:'prefab',id:'seat'}])
  assert.deepEqual((await ask({kind:'model',id:'desk'})).box,{lo:[-1,0,-.5],hi:[1,.8,.5]})
  const seat=await ask({kind:'prefab',id:'seat'})
  assert.deepEqual([seat.box,seat.scale],[{lo:[-1,0,-.5],hi:[1,.8,.5]},[1,2,1]])
})

test('edits that come while the game builds are written at once and shown together',async()=>{
  const j=journal();j.refuse.slow=400
  const built=()=>j.log.filter(([op])=>op==='build.create').map(([,a])=>a.revision)
  const all=[1,2,3,4].map(x=>j.act(move('Step '+x,x)))
  const undo=j.act({op:'undo'})
  assert.deepEqual((await Promise.all(all)).map(r=>r.revision),['r1','r2','r3','r4'])
  assert.deepEqual(built().slice(0,2),['r1','r4'],'what came between is not built')
  assert.equal((await undo).did,'Undid: Step 4','an undo waits for the edits before it')
  assert.equal(j.live().revision,'r5')
})

test('of edits that are shown together only the one that fails goes back',async()=>{
  const j=journal()
  j.refuse.build='r4';j.refuse.slow=400
  const all=await Promise.all([1,2,3,4].map(x=>j.act(move('Step '+x,x))))
  assert.deepEqual(all.map(r=>Boolean(r.ok)),[true,true,true,false])
  assert.match(all[3].error,/cannot be built/);assert.equal(all[3].rolledBack,true)
  assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r4'}]);assert.equal(j.live().revision,'r3')
  assert.equal((await j.act({op:'undo'})).did,'Undid: Step 3')
})
