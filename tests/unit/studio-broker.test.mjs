// The studio's side of the host with a journal in memory: no engine, no page and no card.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createStudioBroker,createLiveControlQueue} from '../../tools/live/host.mjs'

/** Keeps revisions as the engine does: each has a parent, a message and the operations that made it. */
function journal(){
  const rows=[{revision:'r0',parent:null,message:'Start',ops:[]}]
  const log=[],refuse={apply:false,revert:false,build:null,slow:0,draft:true,other:null},told=[],settled=[]
  let live={build:'b_r0',revision:'r0'}
  const head=()=>rows.at(-1).revision
  const commit=(message,ops)=>{rows.push({revision:'r'+rows.length,parent:head(),message,ops});return head()}
  const runPe=async(op,args)=>{
    log.push([op,args])
    await new Promise(r=>refuse.stepDelay?setTimeout(r,refuse.stepDelay):setImmediate(r))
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
    if(op==='revision.diff'){
      const from=rows.findIndex(r=>r.revision===args.base),to=rows.findIndex(r=>r.revision===args.revision),found=new Map()
      for(const o of rows.slice(from+1,to+1).flatMap(r=>r.ops)){
        const path='/scene/entities/'+String(o.entity).replaceAll('/','~1')
        if(o.op==='remove')found.set(path,{path,kind:'remove'})
        if(o.op==='set')found.set(path+o.field,{path:`${path}/components/${o.component}/${o.field}`,kind:'replace',after:o.value})
        if(o.op==='parent')found.set(path+'/parent',{path:path+'/parent',kind:'replace',after:o.parent})
      }
      // Two pages, as in a project where much has changed.
      const all=[...found.values()],start=args.cursor?1:0
      return {rows:all.slice(start,start||all.length<2?all.length:1),...(!start&&all.length>1&&{cursor:'more'})}
    }
    if(op==='revision.list')return {rows:[...rows].reverse().slice(0,args.limit)}
    if(op==='build.create'){
      if(args.revision===refuse.build)throw Error('cannot be built')
      return {id:args.revision}
    }
    if(op==='job.wait'&&refuse.slow)await new Promise(r=>setTimeout(r,refuse.slow))
    if(op==='job.wait')return {state:'succeeded',result:{build:(args.job===refuse.other?'other_':'b_')+args.job}}
    if(op==='runtime.draft')return refuse.draft?{draft:false,reason:'it needs a whole build'}:{draft:true,build:'b_'+args.revision}
    if(op==='runtime.preflight')return {compatible:true}
    if(op==='runtime.apply'){if(refuse.apply)throw Error('no room on the card');return {applied:[]}}
    throw Error('unexpected '+op)
  }
  const broker=createStudioBroker({config:{session:'s'},runPe,ensureAttachment:async()=>'a',
    getLiveState:()=>({...live}),setLiveState:n=>{live={...live,...n}},tell:news=>told.push(news),
    settledPoseOps:async()=>settled})
  return {rows,log,refuse,told,settled,head,commit,live:()=>live,act:req=>broker.handleAction(req)}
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

test('a hand and an agent change the same object at the same time',async()=>{
  const set=(entity,component,field,value)=>({op:'set',entity,component,field,value})
  const at=(x,entity='desk')=>set(entity,'Transform','translation',[x,0,0])
  const was=(...x)=>Object.fromEntries(['desk','a/b'].slice(0,x.length).map((id,i)=>[id,{name:id==='desk'?'Desk':'',translation:[x[i],0,0],rotation:[0,0,0,1]}]))
  // Another part of the object, and another object: both stay, and the line says nothing.
  let j=journal()
  j.commit('An agent',[set('desk','Visual','color','#fff'),set('desk','Transform','rotation',[0,1,0,0]),at(9,'lamp')])
  assert.equal((await j.act({...move('Moved Desk by 1 m',1),seen:'r0',was:was(0)})).did,'Moved Desk by 1 m')
  // The next one by hand starts from what the hand wrote itself, though the picture is older.
  assert.equal((await j.act({...move('Moved Desk by 2 m',3),seen:'r0',was:was(1)})).did,'Moved Desk by 2 m')
  // The same part: the hand's place counts, the line says so, and undo leaves the agent's place.
  j.commit('An agent',[at(7)])
  const line='Moved Desk by 1 m, after somebody else had moved it'
  assert.equal((await j.act({...move('Moved Desk by 1 m',4),seen:'r0',was:was(3)})).did,line)
  assert.equal(j.rows.at(-1).message,line)
  assert.equal((await j.act({op:'undo'})).did,'Undid: '+line)
  assert.deepEqual(j.rows.at(-1).ops,[{undoes:j.rows.at(-2).revision}])
  // Of two objects one is gone: nothing is written, and the game then shows what the agent left.
  j=journal()
  j.commit('An agent',[at(5),{op:'remove',entity:'a/b'}])
  const res=await j.act({op:'patch',message:'Moved 2 objects: desk, a/b',ops:[at(1),at(1,'a/b')],seen:'r0',was:was(0,0)})
  assert.deepEqual([res.error,res.outdated],['Nothing was changed: somebody else has removed a/b.',true])
  assert.equal(j.head(),'r1');assert.equal(j.live().revision,'r0')
  assert.equal((await j.act({op:'showNewest'})).ok,true);assert.equal(j.live().revision,'r1')
  // It hangs on something else, so its numbers mean another place.
  j.commit('An agent',[{op:'parent',entity:'desk',parent:'room'}])
  assert.match((await j.act({...move('Moved Desk',2),seen:'r1',was:was(5)})).error,/somebody else has hung Desk \(desk\) on something else/)
})

test('a newest state that the game cannot show leaves the project and the picture',async()=>{
  const j=journal()
  j.commit('An agent',[{}]);j.refuse.apply=true
  assert.match((await j.act({op:'showNewest'})).error,/can't be shown: no room on the card/)
  assert.deepEqual([j.rows.length,j.live().revision],[2,'r0'])
})

test('a hand that meets an agent just then writes on top of it',async()=>{
  const j=journal();j.refuse.stepDelay=2
  const task=j.act({...move('Moved Desk',1),seen:'r0',was:{desk:{name:'Desk',translation:[0,0,0]}}})
  await new Promise(r=>setTimeout(r,1));j.commit('An agent',[move('',5).ops[0]])
  assert.equal((await task).did,'Moved Desk, after somebody else had moved it')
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
  const j=journal();j.refuse.slow=50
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
  j.refuse.build='r4';j.refuse.slow=50
  const all=await Promise.all([1,2,3,4].map(x=>j.act(move('Step '+x,x))))
  assert.deepEqual(all.map(r=>Boolean(r.ok)),[true,true,true,false])
  assert.match(all[3].error,/cannot be built/);assert.equal(all[3].rolledBack,true)
  assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r4'}]);assert.equal(j.live().revision,'r3')
  assert.equal((await j.act({op:'undo'})).did,'Undid: Step 3')
})

const until=async test=>{for(let i=0;i<500&&!test();i++)await new Promise(r=>setTimeout(r,5));assert.ok(test())}
const builds=j=>j.log.filter(([op])=>op==='build.create').map(([,a])=>a.revision)
const applied=j=>j.log.filter(([op])=>op==='runtime.apply').map(([,a])=>a.build)

test('a move shows before its build is finished',async()=>{
  const j=journal();j.refuse.draft=false;j.refuse.slow=80
  const first=await j.act(move('Moved desk',1))
  assert.equal(first.ok,true);assert.deepEqual(j.live(),{build:'b_r1',revision:'r1'})
  // Two more while the first is built. Only the newest is built after it.
  await j.act(move('Moved desk',2));await j.act(move('Moved desk',3))
  assert.deepEqual(builds(j),['r1'],'one build at a time')
  await until(()=>builds(j).length===2);await new Promise(r=>setTimeout(r,120))
  assert.deepEqual(builds(j),['r1','r3']);assert.deepEqual(applied(j),['b_r1','b_r2','b_r3'],'nothing is shown twice')
  assert.deepEqual(j.told,[]);assert.equal(j.rows.length,4)
  // One step for undo each.
  const undone=await j.act({op:'undo'})
  assert.equal(undone.ok,true);assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r3'}]);assert.equal(j.rows.length,5)
})

test('a change goes back if its build fails or gets another ID',async()=>{
  for(const kind of ['build','other']){
    const j=journal();j.refuse.draft=false;j.refuse.slow=20;j.refuse[kind]='r2'
    await j.act(move('Moved desk',1));await until(()=>builds(j).length===1);await new Promise(r=>setTimeout(r,40))
    assert.equal((await j.act(move('Moved lamp',2))).ok,true,'it shows first')
    await until(()=>j.told.length===1)
    assert.match(j.told[0].error,kind==='build'?/^"Moved lamp" was taken back, because the project can't be built \(cannot be built\)/:/^"Moved lamp" was taken back, because the project looks different once it is built/)
    assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r2'}]);assert.deepEqual(j.live(),{build:'b_r3',revision:'r3'})
    // Every later change waits for its build.
    const drafts=()=>j.log.filter(([op])=>op==='runtime.draft').length,before=drafts()
    j.refuse[kind]=null
    await j.act(move('Moved desk',4));assert.equal(drafts(),before);assert.deepEqual(j.live(),{build:'b_r4',revision:'r4'})
    // Undo knows nothing of the change that is gone.
    await j.act({op:'undo'});assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r4'}])
    await j.act({op:'undo'});assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r1'}])
  }
})

test('what others wrote stays in the project if it cannot be built',async()=>{
  const j=journal();j.refuse.draft=false;j.refuse.build='r1'
  j.commit('An agent moved the desk',[{op:'set',entity:'desk',component:'Transform',field:'translation',value:[1,0,0]}])
  assert.equal((await j.act({op:'showNewest'})).ok,true)
  await until(()=>j.told.length===1)
  assert.match(j.told[0].error,/^The newest state of the project can't be built/)
  assert.equal(j.rows.length,2);assert.deepEqual(j.live(),{build:'b_r0',revision:'r0'})
})

test('a change that needs its build does not wait for the one behind',async()=>{
  const j=journal();j.refuse.draft=false;j.refuse.slow=30
  await j.act(move('Moved desk',1))
  j.refuse.draft=true;j.refuse.slow=0;j.refuse.other='r1'
  assert.equal((await j.act(move('Another shape',2))).build,'b_r2')
  await new Promise(r=>setTimeout(r,60))
  assert.deepEqual(j.told,[],'a finished build has taken its place');assert.equal(j.rows.length,3)
})

test('baking writes down where things lie, as one step',async()=>{
  const j=journal()
  assert.deepEqual(await j.act({op:'bakePose'}),{ok:true,count:0});assert.equal(j.rows.length,1)
  j.settled.push({op:'component.set',entity:'crate',component:'Transform',value:{translation:[1,.5,0],rotation:[0,0,0,1],scale:[1,1,1]}})
  const res=await j.act({op:'bakePose'})
  assert.equal(res.ok,true);assert.equal(res.count,1);assert.equal(j.rows.at(-1).message,'Baked the poses of 1 object')
  assert.equal(j.log.findLast(([op])=>op==='runtime.apply')[1].poseMode,'bakeSettled')
  j.refuse.apply=true
  assert.match((await j.act({op:'bakePose'})).error,/^Bake Pose live-swap failed and rolled back cleanly: no room on the card/)
  assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r2'}])
  j.refuse.apply=false
  await j.act({op:'undo'});assert.deepEqual(j.rows.at(-1).ops,[{undoes:'r1'}])
})


test('a reused build carries the new revision before the receipt and retains its old revision on reversal', async () => {
  const before = { build: 'warm', revision: 'undo' }
  const after = { build: 'blue', revision: 'redo' }
  const plan = { fromBuild: before.build, fromRevision: 'initial', sceneBuild: after.build, sceneRevision: 'original-edit' }
  let live = before
  let observed = false
  const broker = createStudioBroker({
    config: { session: 'test' },
    getLiveState: () => live,
    setLiveState: next => { live = next },
    ensureAttachment: async () => 'control',
    runPe: async (op, args) => {
      if (op === 'session.attach') return before
      if (op === 'scene.patch') return after
      if (op === 'runtime.draft') return { draft: false }
      if (op === 'build.create') return { id: 'cached' }
      if (op === 'job.wait') return { state: 'succeeded', result: { build: after.build } }
      if (op === 'runtime.preflight') return { compatible: true }
      if (op === 'runtime.apply') {
        assert.equal(live, before)
        assert.deepEqual(broker.controlForEdit(plan), { ...plan, fromRevision: 'undo', sceneRevision: 'redo' })
        const back = broker.controlForEdit({ fromBuild: 'blue', programBuild: 'warm' })
        assert.equal(back.fromRevision, 'redo')
        assert.equal(back.programRevision, 'undo')
        const other = { modelBuild: 'other', modelRevision: 'separate' }
        assert.deepEqual(broker.controlForEdit(other), other)
        observed = true
        return { applied: [] }
      }
      throw Error('unexpected ' + op)
    },
  })
  const result = await broker.handleAction(move('Reapply blue'))
  assert.equal(result.ok, true, JSON.stringify(result))
  assert.ok(observed)
  assert.equal(live.revision, after.revision)
  assert.deepEqual(broker.controlForEdit(plan), plan)
})

test('a queued write prevents stale follow-up and rollback even when it only changes parameters',async()=>{
  let build='old',value='initial',release
  const queue=createLiveControlQueue(()=>build)
  const first=queue.swap({expectedBuild:'old',applyGroup:'edit'},async()=>{
    await new Promise(resolve=>{release=resolve})
    build='new';value='scene'
  })
  await Promise.resolve()
  const other=queue.swap({expectedBuild:'new',applyGroup:'another'},()=>{value='unrelated parameter'})
  const forward=queue.swap({expectedBuild:'new',applyGroup:'edit',continueApply:true},()=>{value='materials'})
  const reverse=queue.swap({applyGroup:'edit',continueApply:true},()=>{build='old';value='restored'})
  const checks=Promise.all([
    assert.rejects(forward,/controls changed/),
    assert.rejects(reverse,/controls changed/),
  ])
  release()
  await Promise.all([first,other,checks])
  assert.equal(build,'new')
  assert.equal(value,'unrelated parameter')
})

test('failed UI, parameter and scene consumers preserve the preceding writer for compensation',async()=>{
  let build='old'
  const queue=createLiveControlQueue(()=>build)
  const step=(expectedBuild,run)=>queue.swap({expectedBuild,applyGroup:'edit',continueApply:true},run)
  await queue.swap({expectedBuild:'old',applyGroup:'edit'},()=>{}) // outgoing parameter
  await step('old',()=>{build='ui-only'})
  await queue.input(()=>{})
  await assert.rejects(step('old',()=>{}),/Live build changed/)
  await assert.rejects(step('ui-only',()=>{throw Error('mount rejected')}),/mount rejected/)
  await step(undefined,()=>{build='old'})
  await step(undefined,()=>{})
  assert.equal(build,'old')
  await queue.swap({},()=>{}) // unrelated preview with no build change
  await assert.rejects(step(undefined,()=>{build='stale'}),/controls changed/)
  assert.equal(build,'old')
})
