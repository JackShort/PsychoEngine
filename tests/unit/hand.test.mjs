// What a pull at a handle means for the project, without a page, a card or the engine.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {handMath} from '../../tools/live/hand.mjs'

const H=handMath()
const near=(a,b,eps=1e-3,note='')=>{assert.equal(a.length,b.length);a.forEach((v,i)=>assert.ok(Math.abs(v-b[i])<=eps,`${note} [${a}] is not [${b}]`))}
const row=(id,t,more={})=>({id,name:id,parent:null,t,r:[0,0,0,1],s:[1,1,1],lo:[-.5,-.5,-.5],hi:[.5,.5,.5],...more})
const yaw=d=>H.qaxis([0,1,0],d*Math.PI/180)
const flat=entities=>H.scene({entities,ground:{flat:0}})
// Ground that rises by half a metre for each metre of X.
const slope=entities=>{
  const size=17,step=1,heights=[]
  for(let z=0;z<size;z++)for(let x=0;x<size;x++)heights.push((x-8)*.5)
  return H.scene({entities,ground:{heights,size,step}})
}

test('degrees go to a turn and back',()=>{
  for(const e of [[0,0,0],[10,20,30],[-35,170,5],[0,90,0],[80,-120,-60],[90,30,0],[-90,-45,0]]){
    const q=H.fromEuler(e),back=H.fromEuler(H.toEuler(q))
    const same=Math.abs(q.reduce((s,v,i)=>s+v*back[i],0))
    assert.ok(same>1-1e-6,`${e} came back as ${H.toEuler(q)}`)
  }
  near(H.toEuler(H.fromEuler([10,20,30])),[10,20,30])
})

test('an object stands above the ground, and a child in the space of its parent',()=>{
  const s=slope([row('desk',[4,1,0],{r:yaw(90),s:[2,2,2]}),row('lamp',[1,1,0],{parent:'desk'})])
  near(s.world('desk').p,[4,3,0])
  near(s.world('lamp').p,[4,5,-2])
  near(s.stored('lamp',[4,5,-2]),[1,1,0])
  near(s.stored('desk',[4,3,0]),[4,1,0])
})

test('moving keeps the height above the ground, or the height in the world',()=>{
  const s=slope([row('desk',[0,1,0])])
  const by=[2,0,0]
  near(H.change(s,['desk'],{kind:'move',by}).get('desk').translation,[2,1,0])
  near(H.change(s,['desk'],{kind:'move',by,follow:false}).get('desk').translation,[2,0,0])
  // Nobody knows the ground past the table, so there the height above it stays.
  near(H.change(s,['desk'],{kind:'move',by:[50,0,0],follow:false}).get('desk').translation,[50,1,0])
})

test('a child of a turned and scaled parent moves along the axes of the world',()=>{
  const s=flat([row('desk',[4,1,0],{r:yaw(37),s:[2,1,3]}),row('lamp',[1,1,0],{parent:'desk'})])
  const from=s.world('lamp').p
  s.place(H.change(s,['lamp'],{kind:'move',by:[1,.5,-2]}))
  near(s.world('lamp').p,H.add(from,[1,.5,-2]))
})

test('one object turns and grows about its own point',()=>{
  const s=flat([row('desk',[4,1,0],{r:yaw(20)})])
  const turned=H.change(s,['desk'],{kind:'turn',by:yaw(45),pivot:s.middle(['desk'])}).get('desk')
  assert.equal(turned.translation,undefined)
  near(H.toEuler(turned.rotation),[0,65,0])
  const grown=H.change(s,['desk'],{kind:'size',by:[2,1,1],pivot:s.middle(['desk'])}).get('desk')
  near(grown.scale,[2,1,1]);assert.equal(grown.translation,undefined)
})

test('a child of a turned parent turns about the axis of the world',()=>{
  const s=flat([row('desk',[0,1,0],{r:H.fromEuler([30,40,0])}),row('lamp',[1,1,0],{parent:'desk',r:yaw(15)})])
  const before=s.world('lamp').q,by=H.qaxis([1,0,0],.6)
  s.place(H.change(s,['lamp'],{kind:'turn',by,pivot:s.world('lamp').p}))
  near(s.world('lamp').q,H.qnorm(H.qmul(by,before)))
})

test('several objects turn and grow about their common middle',()=>{
  const s=flat([row('a',[-2,.5,0]),row('b',[2,.5,0],{r:yaw(90)}),row('c',[0,0,1],{parent:'a'})])
  // What hangs on an object of the selection follows it and is not moved twice.
  assert.deepEqual(s.topmost(['c','a','b','gone']),['a','b'])
  const two=['a','b'],pivot=[0,.5,0]
  const turned=H.change(s,two,{kind:'turn',by:yaw(90),pivot})
  near(turned.get('a').translation,[0,.5,2]);near(turned.get('b').translation,[0,.5,-2])
  const grown=H.change(s,two,{kind:'size',by:[2,1,1],pivot})
  near(grown.get('a').translation,[-4,.5,0]);near(grown.get('b').translation,[4,.5,0])
  // The second lies across, so its own Z runs along the X of the world.
  near(grown.get('a').scale,[2,1,1]);near(grown.get('b').scale,[1,1,2])
})

test('an object that the running game has taken elsewhere is changed from there',()=>{
  const live={t:[3,.5,1],r:yaw(90),s:[1,1,1]},s=flat([row('crate',[0,2,0],{live})])
  near(s.middle(['crate']),live.t)
  const next=H.change(s,['crate'],{kind:'move',by:[1,0,0]}).get('crate')
  near(next.translation,[4,.5,1]);near(H.toEuler(next.rotation),[0,90,0])
  near(H.change(s,['crate'],{kind:'size',by:[2,2,2],pivot:live.t}).get('crate').translation,live.t)
})

test('a preview leaves the scene as it is',()=>{
  const s=flat([row('desk',[0,1,0]),row('lamp',[0,1,0],{parent:'desk'}),row('chair',[2,1,1])])
  const after=s.preview(new Map([['desk',{translation:[5,1,0]}]]))
  near(after.world('lamp').p,[5,2,0]);near(after.world('chair').p,[2,1,1])
  near(s.world('lamp').p,[0,2,0])
  near(after.around(['desk']).hi,[5.5,2.5,.5])
})

test('rows take boxes from models, parts and props, and poses from the game',()=>{
  const T=(translation,more={})=>({translation,rotation:[0,0,0,1],scale:[1,1,1],...more})
  const entities=[
    {id:'group',name:'Group',components:{Transform:T([0,0,0]),Visual:{kind:'group',translation:[0,1,0],parts:[
      {kind:'box',size:[2,1,1]},{kind:'model',asset:'chair',translation:[3,0,0],scale:[2,2,2]}]}}},
    {id:'plate',name:'Plate',components:{Transform:T([0,1,0]),Visual:{kind:'plane',size:[4,1,2]}}},
    {id:'rock',name:'Rock',components:{Transform:T([5,0,0],{scale:[2,2,2]}),Prop:{kind:'rock'}}},
    {id:'crate',name:'Crate',components:{Transform:T([0,4,0]),Prop:{kind:'box',size:[1,2,3]},Body:{kind:'dynamic'}}},
    {id:'lamp',name:'Lamp',parent:'crate',components:{Transform:T([0,1,0]),Light:{}}},
  ]
  const scenery={labels:{2000:'group',2001:'plate',2002:'rock',2003:'crate',2004:'lamp'},
    proxies:[{min:[4,0,-1,-2002],max:[6,2,1,0]}],
    visuals:{slots:[0,1,2],models:[{pieces:[{min:[-.5,-.5,-.5],max:[.5,.5,.5]}]},{pieces:[{min:[0,0,0],max:[1,1,1]},{min:[0,1,0],max:[1,2,1]}]},{pieces:[]}]}}
  const poses={crate:{translation:[0,1,0],rotation:[0,0,0,1]},rock:{translation:[5,0,0]}}
  const rows=Object.fromEntries(H.rowsOf({entities,scenery,poses,ground:{flat:0}}).map(r=>[r.id,r]))
  near(rows.group.lo,[-1,.5,-.5]);near(rows.group.hi,[5,5,2])
  near(rows.plate.lo,[-2,0,-1]);near(rows.plate.hi,[2,0,1])
  near(rows.rock.lo,[-.5,0,-.5]);near(rows.rock.hi,[.5,1,.5])
  near(rows.crate.hi,[.5,1,1.5]);near(rows.crate.live.t,[0,1,0]);assert.equal(rows.crate.body,'dynamic')
  assert.equal(rows.rock.live,undefined);assert.equal(rows.lamp.lo,undefined)
  near(H.scene({entities:Object.values(rows),ground:{flat:0}}).world('lamp').p,[0,2,0])
  // A scene of props alone comes without a list of models.
  const [crate]=H.rowsOf({entities:[entities[3]],scenery:{labels:{}},poses:{},ground:{flat:0}})
  near(crate.hi,[.5,1,1.5]);assert.equal(crate.tag,2000)
})

test('a frame takes what lies wholly inside, the nearest first',()=>{
  const f=1/Math.tan(.4),aspect=16/9,m=[f/aspect,0,0,0, 0,f,0,0, 0,0,0,-1, 0,-2*f,.05,10]
  const s=flat([row('far',[1,1,-6]),row('desk',[0,1,0]),row('lamp',[0,1,0],{parent:'desk'}),row('wall',[0,0,-9],{lo:[-40,-1,0],hi:[40,20,1]}),
    row('light',[-1,2,0],{lo:undefined,hi:undefined,light:true}),row('camera',[0,2,2],{lo:undefined,hi:undefined}),row('behind',[0,1,30])])
  assert.deepEqual(H.within(s,[0,0,1280,720],m,1280,720),['desk','light','far'])
  const [x,y]=H.project([0,1,0],m,1280,720)
  assert.deepEqual(H.within(s,[x-60,y-60,x+60,y+60],m,1280,720),['desk'])
  assert.deepEqual(H.within(s,[x-40,y-60,x+40,y+60],m,1280,720),[])
})

test('operations name only what changed',()=>{
  const s=flat([row('desk',[1,1,1]),row('chair',[2,1,1])])
  const ops=H.operations(s,new Map([['desk',{translation:[3,1,1],rotation:[0,0,0,1]}],['chair',{scale:[1,1,1]}]]))
  assert.deepEqual(ops,[{op:'set',entity:'desk',component:'Transform',field:'translation',value:[3,1,1]}])
})

test('a line of the history says what was done with what',()=>{
  const desk=n=>({id:'desk-'+n,name:'Desk '+n})
  assert.equal(H.sentence('move',[2,0,0],[1,2,3].map(desk)),'Moved 3 × Desk by 2 m along X: desk-1, desk-2, desk-3')
  assert.equal(H.sentence('move',[1.25,0,-3],[desk(1)]),'Moved Desk 1 (desk-1) by X 1.25, Z -3 m')
  assert.equal(H.sentence('turn',[0,45,0],[{id:'lamp',name:'lamp'}]),'Turned lamp by 45° about Y')
  assert.equal(H.sentence('size',[2,2,2],[desk(1),{id:'cup',name:'Cup'}]),'Scaled 2 objects by 2: desk-1, cup')
  assert.equal(H.sentence('size',[1,.5,1],[desk(1)]),'Scaled Desk 1 (desk-1) by Y 0.5')
  assert.equal(H.sentence('set',{field:'rotation',value:[0,45,0],unit:'°'},[desk(1)]),'Set the rotation of Desk 1 (desk-1) to X 0, Y 45, Z 0°')
  assert.ok(H.sentence('move',[1,0,0],Array.from({length:40},(_,i)=>desk(i))).endsWith('and 32 more'))
})

test('a line says what somebody else had changed, or why nothing was',()=>{
  const row=(id,name=id)=>({id,name}),desks=[1,2,3,4,5].map(n=>row('desk-'+n,'Desk '+n))
  assert.equal(H.overtaken('Moved Desk 1 (desk-1) by 2 m along X',[desks[0]],['translation'],1),'Moved Desk 1 (desk-1) by 2 m along X, after somebody else had moved it')
  assert.equal(H.overtaken('Turned 5 × Desk by 15° about Y: desk-1, desk-2',[desks[1]],['rotation'],5),'Turned 5 × Desk by 15° about Y, after somebody else had turned Desk 2 (desk-2): desk-1, desk-2')
  assert.equal(H.overtaken('Moved 5 × Desk: desk-1',desks.slice(1),['translation','scale'],5),'Moved 5 × Desk, after somebody else had changed desk-2, desk-3, desk-4 and 1 more: desk-1')
  assert.equal(H.missing([desks[0]]),'Nothing was changed: somebody else has removed Desk 1 (desk-1).')
  assert.equal(H.rehung([row('lamp')]),'Nothing was changed: somebody else has hung lamp on something else.')
})
test('copies get the next free name, and the history says from what',()=>{
  const used=new Set(['desk-1','desk-2','desk-4','lamp','row_09'])
  assert.deepEqual(['desk-1','desk-1','lamp','lamp','row_09'].map(n=>H.nextName(n,used)),['desk-3','desk-5','lamp-2','lamp-3','row_10'])
  assert.equal(H.nextName('Desk',new Set(['Desk']),' '),'Desk 2')
  const two=[{id:'desk-1',name:'Desk 1'},{id:'desk-2',name:'Desk 2'}]
  assert.equal(H.copied(two,['desk-3','desk-4'],[2,0,0]),'Copied 2 × Desk by 2 m along X: desk-1 → desk-3, desk-2 → desk-4')
  assert.equal(H.copied(two.slice(0,1),['desk-3'],[0,0,1.5]),'Copied Desk 1 by 1.5 m along Z: desk-1 → desk-3')
  assert.equal(H.deleted(two,0),'Deleted 2 × Desk: desk-1, desk-2')
  assert.equal(H.deleted(two.slice(0,1),1),'Deleted Desk 1 (desk-1) with 1 object on it')
})

test('a prefab has a box around all it brings',()=>{
  const prefabs={crate:{Transform:{scale:[2,2,2]},Visual:{kind:'box',size:[1,1,1]}},
    lamp:{Transform:{},Light:{lumens:100}},
    table:{tree:{components:{Visual:{kind:'model',asset:'top'}},children:{on:{prefab:'crate',at:[0,2,0]},lamp:{prefab:'lamp',at:[9,9,9]}}}}}
  const models=name=>name==='top'?{lo:[-1,0,-1],hi:[1,.5,1]}:null
  const crate=H.prefabBox(prefabs,'crate',models)
  near(crate.box.hi,[.5,.5,.5]);assert.deepEqual(crate.scale,[2,2,2])
  const table=H.prefabBox(prefabs,'table',models)
  near(table.box.lo,[-1,0,-1]);near(table.box.hi,[1,3,1])
  assert.equal(H.prefabBox(prefabs,'lamp',models).box,null)
})

test('what is placed gets a free name',()=>{
  const used=new Set(['chair'])
  assert.equal(H.free('chair',used),'chair-2');assert.equal(H.free('desk',used),'desk')
  assert.equal(H.title('office-chair_b'),'Office chair b')
  assert.equal(H.placed([{id:'chair-2',name:'Chair 2'}],[{translation:[1,0,2.456],on:'desk-1'}]),'Placed Chair 2 (chair-2) at X 1, Y 0, Z 2.46 on desk-1')
  assert.equal(H.placed([{id:'a',name:'Tree'},{id:'b',name:'Tree 2'}],[{},{}]),'Placed 2 × Tree: a, b')
})

test('sides line up with those of an object nearby',()=>{
  const boxes=[{id:'desk',lo:[2,0,-1],hi:[4,1,1]},{id:'far',lo:[1.05,0,40],hi:[2,1,41]}]
  const near1=H.meet({lo:[0,0,-.9],hi:[1.9,1,.5]},boxes,[0,2],.15)
  near(near1.by,[.1,0,-.1])
  assert.deepEqual(near1.edges.map(e=>[e.axis,e.id]),[[0,'desk'],[2,'desk']])
  near(near1.edges[0].from,[2,0,-1]);near(near1.edges[0].to,[2,0,1])
  assert.deepEqual(H.meet({lo:[0,0,-.7],hi:[1.5,1,.3]},boxes,[0,2],.15).edges,[],'none is near enough')
  // Its middle lines up too.
  near(H.meet({lo:[0,0,-.55],hi:[1,1,.45]},boxes,[2],.15).by,[0,0,.05])
})

test('a second pull lines up the touching desks before the edges of a distant desk',()=>{
  // F1: after moving along X, the desks meet at x=-.8. A rotated third
  // desk has an edge closer to the pointer in Z, but over 1.5 m away in X.
  const held={lo:[-2.4,0,.61987],hi:[-.8,.8,1.41987]}
  const beside={id:'desk-2',lo:[-.8,0,.64],hi:[.8,.8,1.44]}
  const apart={id:'desk-3',lo:[.78729,-.32176,-1.55271],hi:[2.96631,1.32176,.62631]}
  for(const boxes of [[beside,apart],[apart,beside]]){
    const flush=H.meet(held,boxes,[2],.10438)
    near(flush.by,[0,0,.02013],1e-6)
    assert.equal(flush.edges[0].id,'desk-2')
    // Once the neighbouring edge is out of tolerance the other still works.
    const other=H.meet(held,boxes,[2],.01)
    near(other.by,[0,0,.00644],1e-6)
    assert.equal(other.edges[0].id,'desk-3')
  }
})

test('an object goes up to the next one, and down on what is below its middle',()=>{
  const boxes=[{id:'desk',lo:[2,0,-1],hi:[4,1,1]},{id:'shelf',lo:[6,0,-1],hi:[7,3,1]}],box={lo:[0,2,-.5],hi:[1,3,.5]}
  assert.deepEqual(H.until(box,boxes,0,1),{by:5,id:'shelf'},'the desk is lower')
  assert.equal(H.until(box,boxes,0,-1),null)
  assert.deepEqual(H.settle(box,boxes,0),{by:-2,on:null})
  assert.deepEqual(H.settle({lo:[2.5,2,-.5],hi:[3.5,3,.5]},boxes,0),{by:-1,on:'desk'})
  assert.deepEqual(H.settle({lo:[2.5,.8,-.5],hi:[3.5,1.8,.5]},boxes,0),{by:.19999999999999996,on:'desk'},'one that has sunk in comes up')
  assert.deepEqual(H.settle({lo:[2.5,.1,-.5],hi:[3.5,1.1,.5]},boxes,0),{by:-.1,on:null},'under a desk it stays below')
  assert.equal(H.settle(box,[],null),null)
  assert.equal(H.sentence('put',{on:'desk-1'},[{id:'lamp',name:'Lamp'}]),'Set Lamp (lamp) down on desk-1')
})

test('a pixel, its ray and the place behind it agree',()=>{
  // A camera at [0, 2, 10] that looks along -Z, with depth running backwards as in the renderer.
  const f=1/Math.tan(.4),aspect=16/9,n=.05
  const m=[f/aspect,0,0,0, 0,f,0,0, 0,0,0,-1, 0,-2*f,n,10]
  const w=1280,h=720,p=[1.5,.25,-3]
  const [x,y,depth]=H.project(p,m,w,h)
  assert.ok(Math.abs(depth-13)<1e-9)
  const r=H.ray(x,y,m,w,h)
  near(r.o,[0,2,10]);near(H.add(r.o,H.mul(r.d,Math.hypot(...H.sub(p,r.o)))),p)
  near(H.across(r,[0,.25,0],[0,1,0]),p)
  near([H.along(r,[0,.25,-3],[1,0,0])],[1.5])
  assert.equal(H.along(r,[0,0,0],r.d),null)
  // A metre at that depth takes this many pixels.
  near([H.pixels(p,m,h)],[H.project([1.5,-.75,-3],m,w,h)[1]-y],1e-6)
  // An edge that runs past the camera is cut off there, and one behind it is left out.
  assert.ok(H.edge([0,0,0],[0,0,20],m,w,h).every(q=>q.every(Number.isFinite)))
  assert.equal(H.edge([0,0,11],[0,0,20],m,w,h),null)
})
