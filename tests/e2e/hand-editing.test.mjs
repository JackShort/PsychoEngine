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

  }finally{
    if(instance)await pe('runtime.close',{instance,requestKey:key()},sid).catch(()=>{})
    if(sid)await pe('session.close',{requestKey:key()},sid).catch(()=>{})
    await fs.rm(work,{recursive:true,force:true}).catch(()=>{})
  }
})
