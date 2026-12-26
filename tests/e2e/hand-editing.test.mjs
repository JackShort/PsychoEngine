// Editing by hand in a live game: a mouse and a keyboard on the handles of the studio,
// and what the project and its history say afterwards.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {execFile} from 'node:child_process'
import {promisify} from 'node:util'
import fs from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {setTimeout as delay} from 'node:timers/promises'
import {fileURLToPath} from 'node:url'
import {engineFile} from '../runtime/harness.mjs'

const run=promisify(execFile)
const ROOT=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
let calls=0
const key=()=>'hand-'+(++calls)
async function pe(op,args={},session=null){
  try{
    const {stdout}=await run(engineFile(ROOT),[...(session?['--session',session]:[]),op,JSON.stringify(args)],
      {cwd:ROOT,env:{...process.env,ENGINE_HOME:ROOT,HEADLESS:'1'},maxBuffer:32*1024*1024})
    return JSON.parse(stdout)
  }catch(e){throw Error(`${op}: ${e.stdout||e.message}`)}
}
const at=(translation,more={})=>({translation,rotation:[0,0,0,1],scale:[1,1,1],...more})
const box=(id,name,place,size,color,parent)=>({op:'create',id,name,...(parent&&{parent}),components:{Transform:at(place),Visual:{kind:'box',size,color}}})
const near=(a,b,eps,note)=>a.forEach((v,i)=>assert.ok(Math.abs(v-b[i])<=eps,`${note}: [${a}] is not [${b}]`))

test('objects are edited by hand like an agent edits them',{timeout:400_000},async t=>{
  const work=await fs.mkdtemp(path.join(os.tmpdir(),'pe-hand-'))
  let sid,instance,attachment
  try{
    await pe('project.create',{path:path.join(work,'desks'),template:'blank',id:'desks',name:'Desks',requestKey:key()})
    const session=await pe('session.open',{project:path.join(work,'desks'),branch:'main',requestKey:key()})
    sid=session.session
    const {revision}=await pe('scene.patch',{base:session.revision,requestKey:key(),message:'Three desks',ops:[
      {op:'component.set',entity:'camera',component:'Transform',value:at([2,4,8])},
      {op:'component.set',entity:'camera',component:'Camera',value:{target:[0,.6,0],fov:48}},
      box('desk-1','Desk 1',[-2.4,.4,0],[1.6,.8,.8],'#b5723c'),
      box('desk-2','Desk 2',[0,.4,0],[1.6,.8,.8],'#8c5a34'),
      box('desk-3','Desk 3',[2.4,.4,0],[1.6,.8,.8],'#d8a068'),
      box('lamp-1','Lamp',[.4,.7,0],[.2,.6,.2],'#e7c23a','desk-2'),
      {op:'create',id:'light',name:'Light',components:{Transform:at([0,4.5,3]),Light:{color:'#fff4e0',lumens:4500,radius:14}}},
    ]},sid)
    const job=await pe('build.create',{revision,requestKey:key()},sid)
    const built=await pe('job.wait',{job:job.id,timeoutMs:120000},sid)
    assert.equal(built.state,'succeeded',JSON.stringify(built))
    ;({instance}=await pe('runtime.open',{build:built.result.build,width:1280,height:720,visible:false,controls:true,editable:true,requestKey:key()},sid))
    ;({attachment}=await pe('runtime.attach',{instance,access:'control',requestKey:key()},sid))

    const input=(...actions)=>pe('runtime.input',{attachment,actions,requestKey:key()},sid)
    const press=(...keys)=>input(...keys.map(k=>({type:'press',key:k})))
    /** What the editor shows, once it has nothing left to do. */
    const settled=async()=>{
      for(let i=0;i<200;i++){
        const s=await pe('runtime.selection',{attachment},sid)
        if(s.hand&&!s.hand.busy)return s
        await delay(150)
      }
      throw Error('The editor did not come to rest')
    }
    const choose=async(...ids)=>{await pe('runtime.edit',{attachment,select:ids,requestKey:key()},sid);await delay(200);return settled()}
    const handle=async name=>{const h=(await settled()).hand.handles.find(h=>h.name===name);assert.ok(h,'handle '+name);return h.at}
    /** Pull a handle by some pixels. `held` is a key that is down meanwhile. */
    const pull=async(name,dx,dy,held)=>{
      const [x,y]=await handle(name)
      await input({type:'pointer',x,y},{type:'pointerdown'},...(held?[{type:'down',key:held}]:[]),
        {type:'pointer',x:x+dx,y:y+dy,steps:8},{type:'pointerup'},...(held?[{type:'up',key:held}]:[]))
      return settled()
    }
    const stands=async id=>(await pe('scene.query',{id},sid)).rows[0].components.Transform
    const history=async(limit=1)=>(await pe('revision.list',{limit},sid)).rows.map(r=>r.message)

    await press('Enter')
    await input({type:'wait',ms:300},{type:'press',key:'F1'},{type:'wait',ms:800})
    await pe('runtime.edit',{attachment,camera:{eye:[2,4,8],target:[0,.6,0],fov:48},requestKey:key()},sid)

    await t.test('one object is moved, turned and scaled at its handles',async()=>{
      const start=await choose('desk-1')
      assert.deepEqual(start.hand.objects,['desk-1']);assert.equal(start.hand.tool,'move')
      assert.deepEqual(start.hand.handles.map(h=>h.name),['all','X','Y','Z'])
      const after=await pull('X',80,3,'Control')
      const moved=(await stands('desk-1')).translation
      assert.ok(moved[0]>-2.3&&Math.abs(moved[0]*10-Math.round(moved[0]*10))<1e-3,`snapped to tenths: ${moved}`)
      near(moved.slice(1),[.4,0],1e-4,'the other axes stay')
      assert.match((await history())[0],/^Moved Desk 1 \(desk-1\) by [\d.]+ m along X$/)
      near(after.hand.numbers.translation,moved,1e-3,'the numbers are those of the project')
      assert.equal(after.liveRevision,after.headRevision)

      await choose('desk-2');await press('r')
      assert.deepEqual((await settled()).hand.handles.map(h=>h.name),['X','Y','Z'])
      await pull('Y',-70,20,'Control')
      const {rotation,translation}=await stands('desk-2')
      const degrees=2*Math.atan2(rotation[1],rotation[3])*180/Math.PI
      assert.ok(Math.abs(degrees)>10&&Math.abs(degrees/15-Math.round(degrees/15))<1e-3,`snapped to 15 degrees: ${degrees}`)
      near(translation,[0,.4,0],1e-6,'it turns about its own point')
      assert.match((await history())[0],/^Turned Desk 2 \(desk-2\) by -?\d+° about Y$/)

      await choose('desk-3');await press('t')
      await pull('Y',0,-60,'Control')
      const {scale}=await stands('desk-3')
      assert.ok(scale[1]>1.1&&Math.abs(scale[1]*10-Math.round(scale[1]*10))<1e-3,`snapped to tenths: ${scale}`)
      near([scale[0],scale[2]],[1,1],1e-6,'the other sizes stay')
      await pull('all',40,0)
      const all=(await stands('desk-3')).scale
      near([all[0]/scale[0],all[1]/scale[1]],[all[2]/scale[2],all[2]/scale[2]],1e-2,'its middle changes all sizes alike')
    })

    await t.test('the keyboard alone does the same',async()=>{
      await choose('lamp-1')
      const before=(await pe('revision.list',{limit:1},sid)).total
      await press('g','ArrowRight','ArrowRight','PageUp','Enter')
      await settled()
      assert.equal((await history())[0],'Moved Lamp (lamp-1) by X 0.2, Y 0.1 m')
      assert.equal((await pe('revision.list',{limit:1},sid)).total,before+1,'presses in a row are one revision')
      // Escape gives up what the arrows have shown but nobody has confirmed.
      await press('ArrowRight','Escape')
      await settled()
      assert.equal((await pe('revision.list',{limit:1},sid)).total,before+1)
      await press('Escape')
      assert.deepEqual((await settled()).hand.objects,[])
      await press('n');await delay(300)
      const first=(await settled()).hand.objects
      await press('n');await delay(300)
      const second=(await settled()).hand.objects
      assert.equal(first.length,1);assert.equal(second.length,1);assert.notDeepEqual(first,second)
    })

    await t.test('several objects are chosen with a frame and changed as one',async()=>{
      const ids=['desk-1','desk-2','desk-3'],places=async()=>Promise.all(ids.map(async id=>(await stands(id)).translation))
      await choose();await press('g')
      /** Pull a frame over a part of the page. */
      const frame=async(x0,y0,x1,y1,held)=>{
        await input({type:'pointer',x:x0,y:y0},...(held?[{type:'down',key:held}]:[]),{type:'pointerdown'},
          {type:'pointer',x:x1,y:y1,steps:8},{type:'pointerup'},...(held?[{type:'up',key:held}]:[]))
        await delay(400)
        return settled()
      }
      const middle=[]
      for(const id of ids)middle.push((await choose(id)).hand.handles.find(h=>h.name==='all').at)
      await choose()
      const all=await frame(20,200,1100,600)
      assert.deepEqual([...all.hand.objects].sort(),ids,'a child comes with its parent')
      // Around the left one alone, then the right one as well.
      const [l,,r]=middle
      assert.deepEqual((await frame(20,200,l[0]+100,600)).hand.objects,['desk-1'])
      assert.deepEqual([...(await frame(r[0]-150,200,1100,600,'Shift')).hand.objects].sort(),['desk-1','desk-3'])
      assert.deepEqual((await frame(20,200,60,260)).hand.objects,[],'an empty frame chooses nothing')

      await choose(...ids)
      const before=await places(),total=(await pe('revision.list',{limit:1},sid)).total
      await pull('Z',-30,30,'Control')
      const after=await places(),by=after[0][2]-before[0][2]
      assert.ok(Math.abs(by)>.05,'it moved by '+by)
      after.forEach((p,i)=>near(p,[before[i][0],before[i][1],before[i][2]+by],2e-3,ids[i]))
      assert.equal((await pe('revision.list',{limit:1},sid)).total,total+1,'one change for all')
      assert.match((await history())[0],/^Moved 3 × Desk by -?[\d.]+ m along Z: desk-/)

      await press('r','ArrowRight','ArrowRight','ArrowRight','Enter');await settled()
      assert.match((await history())[0],/^Turned 3 × Desk by 45° about Y: desk-/)
      const turned=await places(),gap=(a,b)=>Math.hypot(a[0]-b[0],a[2]-b[2])
      for(const [i,k] of [[0,1],[1,2],[0,2]])assert.ok(Math.abs(gap(turned[i],turned[k])-gap(after[i],after[k]))<2e-3,'the distances stay')
      assert.ok(Math.abs(turned[0][2]-after[0][2])>.5,'they turn about their common middle')

      // Without a mouse: by name, or all that is in the picture.
      await press('Slash');await input({type:'press',key:'l'},{type:'press',key:'a'},{type:'press',key:'m'},{type:'press',key:'Enter'});await delay(400)
      assert.deepEqual((await settled()).hand.objects,['lamp-1'])
      await input({type:'down',key:'Control'},{type:'press',key:'a'},{type:'up',key:'Control'});await delay(400)
      const seen=(await settled()).hand.objects
      assert.ok(ids.every(id=>seen.includes(id)),'chosen: '+seen)
      await press('Escape')
    })

    await t.test('copying and deleting many objects are one step each to undo and redo',async()=>{
      const ids=async()=>(await pe('scene.query',{limit:100},sid)).rows.map(r=>r.id).sort()
      const total=async()=>(await pe('revision.list',{limit:1},sid)).total
      const combo=async(...keys)=>{const k=keys.pop();await input(...keys.map(key=>({type:'down',key})),{type:'press',key:k},...keys.map(key=>({type:'up',key})));return settled()}
      const start=await ids(),count=await total()
      await choose('desk-1','desk-2')
      const copies=(await combo('Control','d')).hand.objects
      assert.deepEqual([...copies].sort(),['desk-4','desk-5'],'the copies are chosen')
      assert.equal(await total(),count+1)
      assert.match((await history())[0],/^Copied 2 × Desk by .*: desk-1 → desk-4, desk-2 → desk-5$/)
      const now=await ids()
      assert.equal(now.length,start.length+3,'the lamp on a desk is copied too')
      const [a,b]=[(await stands('desk-1')).translation,(await stands('desk-4')).translation]
      assert.ok(Math.hypot(a[0]-b[0],a[2]-b[2])>1,'they stand beside the objects')

      await press('Delete');await settled()
      assert.deepEqual(await ids(),start);assert.equal(await total(),count+2)
      assert.equal((await history())[0],'Deleted 2 × Desk with 1 object on them: desk-4, desk-5')
      await combo('Control','z');assert.deepEqual(await ids(),now)
      assert.match((await history())[0],/^Undid: Deleted 2 × Desk/)
      await combo('Control','z');assert.deepEqual(await ids(),start)
      await combo('Control','y');assert.deepEqual(await ids(),now)
      await combo('Control','y');assert.deepEqual(await ids(),start)
      assert.match((await history())[0],/^Did again: Deleted 2 × Desk/)

      // Pulled with Alt, the object stays and its copy goes.
      await choose('desk-3');await press('g')
      const from=await stands('desk-3'),after=await pull('Z',-25,25,'Alt')
      assert.deepEqual((await stands('desk-3')).translation,from.translation)
      assert.equal(after.hand.objects.length,1);assert.equal((await ids()).length,start.length+1)
      assert.ok(Math.abs((await stands(after.hand.objects[0])).translation[2]-from.translation[2])>.05)
      await combo('Control','z');assert.deepEqual(await ids(),start)
    })

    await t.test('an agent that writes meanwhile keeps its work',async()=>{
      await choose('desk-1');await press('g')
      const {revision}=await pe('session.attach',{},sid)
      await pe('scene.patch',{base:revision,requestKey:key(),message:'An agent raises the lamp',ops:[{op:'set',entity:'lamp-1',component:'Transform',field:'translation',value:[.4,.9,0]}]},sid)
      const before=(await stands('desk-1')).translation
      await pull('X',-40,0,'Control')
      assert.notDeepEqual((await stands('desk-1')).translation,before)
      near((await stands('lamp-1')).translation,[.4,.9,0],1e-6,'the lamp')
      // Undo takes back what the hand has done, not what the agent has.
      await input({type:'down',key:'Control'},{type:'press',key:'z'},{type:'up',key:'Control'});await settled()
      near((await stands('desk-1')).translation,before,1e-6,'back where it was')
      near((await stands('lamp-1')).translation,[.4,.9,0],1e-6,'the lamp')
      await press('Escape')
    })

  }finally{
    if(instance)await pe('runtime.close',{instance,requestKey:key()},sid).catch(()=>{})
    if(sid)await pe('session.close',{requestKey:key()},sid).catch(()=>{})
    await fs.rm(work,{recursive:true,force:true}).catch(()=>{})
  }
})
