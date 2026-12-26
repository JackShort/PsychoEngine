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
/** A small model for the list: a box of 0.8 by 1.1 by 0.6 m that stands on its point. */
function chair(){
  const lo=[-.4,0,-.3],hi=[.4,1.1,.3],faces=[]
  for(const axis of [0,1,2])for(const side of [0,1]){
    const [j,k]=[0,1,2].filter(i=>i!==axis),quad=[[0,0],[1,0],[1,1],[0,1]].map(([a,b])=>{const p=[];p[axis]=side?hi[axis]:lo[axis];p[j]=a?hi[j]:lo[j];p[k]=b?hi[k]:lo[k];return p})
    const flip=(side===1)!==(axis!==1),n=[0,0,0];n[axis]=side?1:-1
    faces.push({quad:flip?[...quad].reverse():quad,n})
  }
  const pos=new Float32Array(faces.flatMap(f=>f.quad.flat())),nor=new Float32Array(faces.flatMap(f=>f.quad.flatMap(()=>f.n)))
  const idx=new Uint16Array(faces.flatMap((_,i)=>[0,1,2,0,2,3].map(v=>v+i*4)))
  const bin=Buffer.concat([pos,nor,idx].map(a=>Buffer.from(a.buffer)))
  const json={asset:{version:'2.0'},scene:0,scenes:[{nodes:[0]}],nodes:[{mesh:0}],materials:[{pbrMetallicRoughness:{baseColorFactor:[.2,.5,.8,1],metallicFactor:0}}],
    meshes:[{primitives:[{attributes:{POSITION:0,NORMAL:1},indices:2,material:0}]}],buffers:[{byteLength:bin.length}],
    bufferViews:[{buffer:0,byteOffset:0,byteLength:288},{buffer:0,byteOffset:288,byteLength:288},{buffer:0,byteOffset:576,byteLength:72}],
    accessors:[{bufferView:0,componentType:5126,count:24,type:'VEC3',min:lo,max:hi},{bufferView:1,componentType:5126,count:24,type:'VEC3'},{bufferView:2,componentType:5123,count:36,type:'SCALAR'}]}
  const text=Buffer.from(JSON.stringify(json)),pad=Buffer.concat([text,Buffer.alloc((4-text.length%4)%4,32)]),head=Buffer.alloc(20),mid=Buffer.alloc(8)
  head.write('glTF',0);head.writeUInt32LE(2,4);head.writeUInt32LE(28+pad.length+bin.length,8);head.writeUInt32LE(pad.length,12);head.write('JSON',16)
  mid.writeUInt32LE(bin.length,0);mid.write('BIN\0',4)
  return Buffer.concat([head,pad,mid,bin])
}
const near=(a,b,eps,note)=>a.forEach((v,i)=>assert.ok(Math.abs(v-b[i])<=eps,`${note}: [${a}] is not [${b}]`))

test('objects are edited by hand like an agent edits them',{timeout:700_000},async t=>{
  const work=await fs.mkdtemp(path.join(os.tmpdir(),'pe-hand-'))
  let sid,instance,attachment
  try{
    await pe('project.create',{path:path.join(work,'desks'),template:'blank',id:'desks',name:'Desks',requestKey:key()})
    const session=await pe('session.open',{project:path.join(work,'desks'),branch:'main',requestKey:key()})
    sid=session.session
    const source=path.join(work,'desks','assets','chair.glb')
    await fs.mkdir(path.dirname(source),{recursive:true});await fs.writeFile(source,chair())
    const model=await pe('asset.import',{base:session.revision,requestKey:key(),id:'office-chair',path:source,settings:{visual:true},
      author:'Test',license:'Original generated geometry',distribute:true},sid)
    const {revision}=await pe('scene.patch',{base:model.revision,requestKey:key(),message:'Three desks',ops:[
      {op:'component.set',entity:'camera',component:'Transform',value:at([2,4,8])},
      {op:'component.set',entity:'camera',component:'Camera',value:{target:[0,.6,0],fov:48}},
      {op:'prefab.define',prefab:'crate',components:{Transform:at([0,0,0]),Visual:{kind:'box',size:[.5,.5,.5],color:'#777766'}}},
      box('ramp','Ramp',[4.6,.4,-3],[2,.2,3],'#667788'),
      {op:'set',entity:'ramp',component:'Transform',field:'rotation',value:[0,0,Math.sin(Math.PI/12),Math.cos(Math.PI/12)]},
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
      assert.ok(!start.hand.notice?.error,'the editor opens without an error: '+start.hand.notice?.message)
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

    await t.test('an agent changes the object while the hand holds it',async()=>{
      const agent=async(message,...ops)=>pe('scene.patch',{base:(await pe('session.attach',{},sid)).revision,requestKey:key(),message,ops},sid)
      const set=(component,field,value)=>({op:'set',entity:'desk-1',component,field,value})
      const start=await stands('desk-1')
      // Holds the handle, lets the agent write, and lets go.
      const during=async work=>{
        await choose('desk-1');await press('g')
        const [x,y]=await handle('X')
        await input({type:'pointer',x,y},{type:'pointerdown'},{type:'pointer',x:x-40,y,steps:8})
        await work()
        await input({type:'pointer',x:x-50,y,steps:3},{type:'pointerup'})
        return settled()
      }
      // Another part of it: both stay, and the line says nothing.
      await during(()=>agent('An agent turns the desk',set('Transform','rotation',[0,1,0,0])))
      let now=await stands('desk-1')
      near(now.rotation,[0,1,0,0],1e-6,'the turn of the agent');assert.ok(now.translation[0]<start.translation[0]-.05,'pulled')
      assert.doesNotMatch((await history())[0],/somebody else/)
      // The same part: the hand's place counts, and undo brings back the agent's.
      const theirs=[now.translation[0],now.translation[1],now.translation[2]-1]
      const after=await during(()=>agent('An agent moves the desk',set('Transform','translation',theirs)))
      assert.match((await history())[0],/^Moved Desk 1 \(desk-1\) by .* along X, after somebody else had moved it$/)
      assert.match(after.hand.notice.message,/after somebody else had moved it/)
      near([(await stands('desk-1')).translation[2]],[theirs[2]+1],1e-4,'the place of the hand')
      await input({type:'down',key:'Control'},{type:'press',key:'z'},{type:'up',key:'Control'});await settled()
      near((await stands('desk-1')).translation,theirs,1e-5,'the place of the agent')
      // It is gone: nothing is written, the line says so by name, and the picture follows the agent.
      const gone=await during(()=>agent('An agent removes the desk',{op:'remove',entity:'desk-1',recursive:true}))
      assert.deepEqual([gone.hand.notice.message,gone.hand.notice.error],['Nothing was changed: somebody else has removed Desk 1 (desk-1).',true])
      assert.equal((await history())[0],'An agent removes the desk')
      assert.deepEqual(gone.hand.objects,[]);assert.equal(gone.revision,(await pe('session.attach',{},sid)).revision,'the picture shows the newest state')
      const {revision}=await pe('session.attach',{},sid)
      await pe('revision.revert',{base:revision,revision,requestKey:key()},sid)
      await agent('An agent puts the desk back',{op:'component.set',entity:'desk-1',component:'Transform',value:start})
      await press('Escape')
    })

    await t.test('a model from the list is put where the mouse points',async()=>{
      const rows=async()=>(await pe('scene.query',{limit:100},sid)).rows
      const list=async(...keys)=>{
        await press('p');await delay(1200)
        await input(...keys.map(k=>({type:'press',key:k})));await delay(1200)
        return (await pe('runtime.selection',{attachment},sid)).hand.placing
      }
      // The ramp stood where the list opens, and now it looks at the camera. The next change by hand brings the agent's into the picture.
      const {revision}=await pe('session.attach',{},sid)
      await pe('scene.patch',{base:revision,requestKey:key(),ops:[{op:'set',entity:'ramp',component:'Transform',field:'translation',value:[-4.2,.6,-3]},
        {op:'set',entity:'ramp',component:'Transform',field:'rotation',value:[0,0,-Math.sin(Math.PI/12),Math.cos(Math.PI/12)]}]},sid)
      const start=(await rows()).length
      assert.equal((await list('c','h','a','i','r','ArrowDown')).chosen,'office-chair')
      // Seen under the mouse before anything is written.
      await input({type:'pointer',x:560,y:560,steps:4});await delay(600)
      const shown=(await pe('runtime.selection',{attachment},sid)).hand.placing
      assert.ok(shown.spot,'it follows the mouse');assert.equal(shown.spot.on,null)
      assert.ok(Math.abs(shown.spot.at[1])<.05,'on the ground: '+shown.spot.at)
      assert.equal((await rows()).length,start)
      await press('r','r')
      await input({type:'pointerdown'},{type:'pointerup'});await delay(600)
      const after=await settled()
      assert.deepEqual(after.hand.objects,['office-chair'],'what was put down is chosen');assert.equal(after.hand.placing,null)
      const chair=(await rows()).find(r=>r.id==='office-chair')
      assert.equal(chair.name,'Office chair');assert.equal(chair.components.Visual.asset,'office-chair')
      near(chair.components.Transform.translation,shown.spot.at,.05,'where the mouse was')
      near(chair.components.Transform.rotation,[0,Math.sin(Math.PI/12),0,Math.cos(Math.PI/12)],1e-4,'turned by twice 15 degrees')
      assert.match((await history())[0],/^Placed Office chair \(office-chair\) at X [-\d.]+, Y [-\d.]+, Z [-\d.]+$/)

      // A prefab on a desk. Its point is its middle, and it stands on the top all the same.
      await choose('desk-3')
      const desk=(await settled()).hand.handles.find(h=>h.name==='all').at,top=await stands('desk-3')
      await press('Escape')
      assert.equal((await list('c','r','a','t','e','ArrowDown')).chosen,'crate')
      // Up from the middle of the desk until the mouse is over its top.
      const height=top.translation[1]+.4*top.scale[1]
      let on
      for(let up=20;up<140;up+=8){
        await input({type:'pointer',x:desk[0],y:desk[1]-up});await delay(400)
        on=(await pe('runtime.selection',{attachment},sid)).hand.placing.spot
        if(on?.on==='desk-3'&&Math.abs(on.at[1]-height)<2e-3)break
      }
      assert.equal(on.on,'desk-3');near([on.at[1]],[height],2e-3,'over the top')
      await input({type:'pointerdown'},{type:'pointerup'});await delay(600);await settled()
      const crate=(await rows()).find(r=>r.id==='crate')
      assert.ok(Math.abs(crate.components.Transform.translation[1]-height-.25)<3e-3,'it stands on the desk')
      assert.match((await history())[0],/^Placed Crate \(crate\) at .* on desk-3$/)

      // Along the slope it leans with the ramp.
      await choose('ramp')
      const ramp=(await settled()).hand.handles.find(h=>h.name==='all').at
      await press('Escape')
      await list('c','r','a','t','e','ArrowDown')
      await input({type:'pointer',x:ramp[0],y:ramp[1],steps:4});await press('o');await delay(900)
      await input({type:'pointerdown'},{type:'pointerup'});await delay(900);await settled()
      const lean=(await stands('crate-2')).rotation
      near(lean.map(v=>v*Math.sign(lean[3])),[0,0,-Math.sin(Math.PI/12),Math.cos(Math.PI/12)],.02,'it leans by 30 degrees')

      // Without a mouse it goes to the middle of the picture.
      const before=(await rows()).length
      await list('c','h','a','i','r','ArrowDown','Enter');await delay(600)
      assert.deepEqual((await settled()).hand.objects,['office-chair-2']);assert.equal((await rows()).length,before+1)
      await press('Escape')
    })

    await t.test('objects hold on to a grid, to edges and to the ground',async()=>{
      const steps=(v,g)=>Math.abs(v/g-Math.round(v/g))<2e-3
      await press('Escape','Escape')
      // What was placed before would be in the way of the edges.
      const extra=(await pe('scene.query',{limit:100},sid)).rows.map(r=>r.id).filter(id=>/^(office-chair|crate|ramp)/.test(id))
      await pe('scene.patch',{base:(await pe('session.attach',{},sid)).revision,requestKey:key(),ops:extra.map(entity=>({op:'remove',entity}))},sid)
      await choose('desk-1');await press('g','b')
      const on=await settled()
      assert.equal(on.hand.grid,.5)
      await press('ArrowRight','Enter');await settled()
      assert.ok(steps((await stands('desk-1')).translation[0],.5),'an arrow key goes to the next line')
      await pull('all',-60,40)
      const at=(await stands('desk-1')).translation
      assert.ok(steps(at[0],.5)&&steps(at[2],.5),'on the grid: '+at)
      await press('b');assert.equal((await settled()).hand.grid,0)

      // Two desks side by side, 0.04 m apart from being flush at the front.
      const {revision}=await pe('session.attach',{},sid)
      const put=(id,translation)=>[['translation',translation],['rotation',[0,0,0,1]],['scale',[1,1,1]]].map(([field,value])=>({op:'set',entity:id,component:'Transform',field,value}))
      await pe('scene.patch',{base:revision,requestKey:key(),ops:[...put('desk-1',[-1.7,.4,1]),...put('desk-2',[0,.4,1.04]),...put('lamp-1',[.4,2,0])]},sid)
      // The next change by hand brings the agent's into the picture.
      await choose('desk-3');await press('PageUp','Enter');await settled()
      await choose('desk-1');await press('v');assert.equal((await settled()).hand.edges,true)
      await pull('X',3,0)
      near((await stands('desk-1')).translation,[-1.6,.4,1],1e-3,'its side meets the other')
      await pull('Z',-1,1)
      near((await stands('desk-1')).translation,[-1.6,.4,1.04],1e-3,'flush at the front')
      await press('v')

      // Up to the next object with the keyboard, and down on what is below.
      await press('ArrowLeft','ArrowLeft','ArrowLeft','Enter');await settled()
      await input({type:'down',key:'Control'},{type:'press',key:'ArrowRight'},{type:'up',key:'Control'});await settled()
      near((await stands('desk-1')).translation,[-1.6,.4,1.04],1e-3,'touching again')
      assert.match((await history())[0],/^Moved Desk 1 \(desk-1\) by 0\.3 m along X up to desk-2$/)
      await choose('lamp-1');await press('End');await settled()
      near((await stands('lamp-1')).translation,[.4,.7,0],1e-3,'on its desk')
      assert.equal((await history())[0],'Set Lamp (lamp-1) down on desk-2')
      await choose('desk-3');await press('End');await settled()
      assert.ok(Math.abs((await stands('desk-3')).translation[1]-.4*(await stands('desk-3')).scale[1])<1e-3,'on the ground')
      assert.match((await history())[0],/^Set Desk 3 \(desk-3\) down on the ground$/)
    })

    await t.test('the hand need not wait until a change is in the picture',async()=>{
      await choose('desk-3');await press('g')
      const total=(await pe('revision.list',{limit:1},sid)).total,from=(await stands('desk-3')).translation
      const [x,y]=await handle('Y')
      // Three pulls, each from where the one before has left the handle.
      const actions=[]
      for(let i=0;i<3;i++)actions.push({type:'pointer',x,y:y-i*30},{type:'pointerdown'},{type:'pointer',x,y:y-(i+1)*30,steps:4},{type:'pointerup'},{type:'wait',ms:60})
      await input(...actions)
      const after=await settled(),to=(await stands('desk-3')).translation
      assert.equal((await pe('revision.list',{limit:1},sid)).total,total+3,'each pull is a revision')
      assert.ok(to[1]-from[1]>.5,'they add up: '+(to[1]-from[1]))
      near(after.hand.numbers.translation,to,2e-3,'the numbers are those of the project')
      assert.equal(after.liveRevision,after.headRevision)
      await press('Escape')
    })

    await t.test('a fallen barrel goes where the hand puts it, and Bake Pose keeps where it lies',async()=>{
      const {revision}=await pe('session.attach',{},sid)
      const made=await pe('scene.patch',{base:revision,requestKey:key(),ops:[{op:'create',id:'barrel',name:'Barrel',components:{Transform:at([1.2,3,3]),
        Visual:{kind:'box',size:[.5,.5,.5],color:'#885533'},Body:{kind:'dynamic',mass:20,shape:{type:'box',halfExtents:[.25,.25,.25]}}}}]},sid)
      const job=await pe('build.create',{revision:made.revision,requestKey:key()},sid)
      const {build}=(await pe('job.wait',{job:job.id,timeoutMs:120000},sid)).result
      await pe('runtime.apply',{attachment,fromBuild:(await settled()).liveBuild,build,requestKey:key()},sid)
      const lies=async()=>(await pe('runtime.query',{attachment,parts:['physics'],entity:'barrel'},sid)).physics.bodies.barrel.pose.translation
      const fall=()=>input({type:'press',key:'F1'},{type:'wait',ms:2500},{type:'press',key:'F1'},{type:'wait',ms:300})
      await fall()
      const down=await lies();assert.ok(down[1]<1,'it fell: '+down)
      // Along the ground from where it lies, not from where it began.
      await choose('barrel');await press('g','ArrowRight','ArrowRight','ArrowRight','Enter');await settled()
      let now=await lies()
      assert.ok(Math.abs(Math.hypot(now[0]-down[0],now[2]-down[2])-.3)<.02,`${down} to ${now}`)
      assert.ok(Math.abs(now[1]-down[1])<.02)
      // Up by hand, and it falls again.
      await press('PageUp','PageUp','PageUp','PageUp','PageUp','PageUp','Enter');await settled()
      assert.ok((await lies())[1]>now[1]+.5);await fall()
      now=await lies();assert.ok(Math.abs(now[1]-down[1])<.05)
      const before=(await stands('barrel')).translation;assert.ok(before[1]>now[1]+.5)
      await press('k');await delay(300);await settled()
      assert.equal((await history())[0],'Baked the poses of 1 object')
      near((await stands('barrel')).translation,now,5e-3,'the project has it where it lies')
      near(await lies(),now,1e-3,'and it stays there')
      await input({type:'down',key:'Control'},{type:'press',key:'z'},{type:'up',key:'Control'});await settled()
      near((await stands('barrel')).translation,before,1e-6,'one step for undo')
      await press('Escape')
    })

    await t.test('the picture shows the object in the hand, and a capture shows the project',async()=>{
      const start=await choose('desk-3');await press('g')
      const {build}=start,total=(await pe('revision.list',{limit:1},sid)).total
      const under=async([x,y])=>(await pe('runtime.edit',{attachment,pick:{u:x/1280,v:y/720},requestKey:key()},sid)).hover?.entity
      const light=async([x,y])=>(await pe('runtime.query',{attachment,parts:['camera'],hdrPoints:[[x/1280,y/720]]},sid)).hdr.samples[0].rgb
      const from=await handle('all'),[x,y]=await handle('X'),to=[from[0]+230,from[1]]
      assert.equal(await under(from),'desk-3');assert.notEqual(await under(to),'desk-3')
      const before=await light(to)
      await input({type:'pointer',x,y},{type:'pointerdown'},{type:'pointer',x:x+230,y,steps:8},{type:'wait',ms:300})
      assert.equal(await under(to),'desk-3','the object follows the mouse');assert.notEqual(await under(from),'desk-3')
      const during=await light(to)
      near(during,before,.05*Math.max(...before)+.01,'nobody else sees it');await delay(600)
      assert.equal(await under(to),'desk-3','it is back in the hand')
      await press('Escape');await input({type:'pointerup'});await settled()
      assert.equal(await under(from),'desk-3','it is where it was');assert.notEqual(await under(to),'desk-3')
      assert.equal((await pe('revision.list',{limit:1},sid)).total,total);assert.equal((await settled()).build,build)
      await press('Escape')
    })

    const builds=path.join(work,'desks/.engine/builds')
    /** Wait until the build of what the editor shows is on the drive. */
    const finished=async build=>{
      for(let i=0;i<400;i++){if(await fs.stat(path.join(builds,build)).catch(()=>null))return build;await delay(100)}
      throw Error('No finished build '+build)
    }

    await t.test('a move shows before its build is finished, and the build has the same ID',async()=>{
      const start=await finished((await settled()).liveBuild)
      await choose('desk-3');await press('g','ArrowRight','Enter')
      const shown=await settled(),{revision}=await pe('session.attach',{},sid)
      assert.notEqual(shown.liveBuild,start);assert.equal(shown.liveRevision,revision)
      // An agent that builds the same state gets a finished build, whoever is first.
      const job=await pe('build.create',{revision,requestKey:key()},sid)
      const mine=(await pe('job.wait',{job:job.id,timeoutMs:120000},sid)).result
      assert.equal(mine.build,shown.liveBuild)
      assert.equal((await pe('build.verify',{build:mine.build},sid)).build,mine.build)
      const world=async build=>fs.readFile(path.join(builds,build,'app-'+build,'world.json'))
      const draft=path.join(work,'desks/.engine/drafts',mine.build)
      assert.deepEqual(await world(mine.build),await fs.readFile(path.join(draft,'app-'+mine.build,'world.json')))
      await press('Escape')
    })

    await t.test('a move goes back if its build is not what was shown',async()=>{
      const live=await finished((await settled()).liveBuild),from=(await stands('desk-3')).translation
      const total=(await pe('revision.list',{limit:1},sid)).total
      // One digest that the build has kept is wrong, so the draft gets the wrong ID.
      const file=path.join(builds,live,'parts.b3'),bytes=await fs.readFile(file)
      bytes[bytes.length-1]^=1;await fs.rm(file);await fs.writeFile(file,bytes)
      await choose('desk-3');await press('g','ArrowRight','ArrowRight','Enter');await settled()
      let s
      for(let i=0;i<400;i++){s=await pe('runtime.selection',{attachment},sid);if(/taken back/.test(s.hand?.notice?.message))break;await delay(100)}
      assert.match(s.hand?.notice?.message??'',/^"Moved Desk 3 .*" was taken back, because the project looks different once it is built/)
      s=await settled()
      near((await stands('desk-3')).translation,from,1e-6,'the desk is back')
      const rows=(await pe('revision.list',{limit:2},sid))
      assert.equal(rows.total,total+2);assert.match(rows.rows[0].message,/^Studio rollback after failed build of Moved Desk 3/)
      assert.equal(s.liveRevision,s.headRevision);await finished(s.liveBuild)
      // From now on every change waits for its build.
      await choose('desk-3');await press('g','ArrowLeft','Enter')
      s=await settled();assert.ok(await fs.stat(path.join(builds,s.liveBuild)));assert.equal(s.liveRevision,s.headRevision)
      await press('Escape')
    })

    await t.test('a damaged file never gets into the picture',async()=>{
      const {revision}=await pe('session.attach',{},sid),live=await finished((await settled()).liveBuild)
      const moved=await pe('scene.patch',{base:revision,requestKey:key(),ops:[{op:'set',entity:'desk-3',component:'Transform',field:'translation',value:[2,.4,-1]}]},sid)
      const job=await pe('build.create',{revision:moved.revision,requestKey:key()},sid)
      const {build}=(await pe('job.wait',{job:job.id,timeoutMs:120000},sid)).result
      const apply=()=>pe('runtime.apply',{attachment,fromBuild:live,build,requestKey:key()},sid)
      const digests=async id=>JSON.parse(await fs.readFile(path.join(builds,id,'manifest.json'))).files
      const [old,next]=[await digests(live),await digests(build)]
      // The same length with one other byte. The file is a name of the one in other builds, so it is replaced.
      const damage=async name=>{
        const file=path.join(builds,build,'app-'+build,name),bytes=await fs.readFile(file),bad=Buffer.from(bytes)
        bad[bad.length>>1]^=1;await fs.rm(file);await fs.writeFile(file,bad)
        return async()=>{await fs.rm(file);await fs.writeFile(file,bytes)}
      }
      // What changed is read before the swap.
      assert.notEqual(old['world.json'].sha256,next['world.json'].sha256)
      let mend=await damage('world.json')
      await assert.rejects(pe('runtime.preflight',{fromBuild:live,build},sid),/digest mismatch/)
      await assert.rejects(apply(),/digest mismatch/)
      await mend()
      // What did not change is found when the game loads it.
      const mesh='scenery/foundation.mesh'
      assert.equal(old[mesh].sha256,next[mesh].sha256)
      mend=await damage(mesh)
      assert.equal((await pe('runtime.preflight',{fromBuild:live,build},sid)).compatible,true)
      // Here only an object moves, so the game keeps the meshes that it has and never reads the file.
      await apply()
      assert.equal((await pe('runtime.selection',{attachment},sid)).liveBuild,build)
      // A game that starts from this build reads it, and refuses.
      await assert.rejects(pe('runtime.open',{build,width:640,height:360,visible:false,controls:true,editable:true,requestKey:key()},sid).then(async other=>{
        await pe('runtime.close',{instance:other.instance,requestKey:key()},sid);return other}),/could not start[^]*Content has changed • scenery.*foundation\.mesh/)
      await mend()
    })

  }finally{
    if(instance)await pe('runtime.close',{instance,requestKey:key()},sid).catch(()=>{})
    if(sid)await pe('session.close',{requestKey:key()},sid).catch(()=>{})
    await fs.rm(work,{recursive:true,force:true}).catch(()=>{})
  }
})
