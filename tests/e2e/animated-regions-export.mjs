// scripts/with-env node tests/e2e/animated-regions-export.mjs
// Neither script installs a simulation guest. An explicit rig binding must
// survive export for both region physics and standalone socket reads.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {existsSync,mkdirSync,mkdtempSync,readFileSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import test from 'node:test'
import {fileURLToPath,pathToFileURL} from 'node:url'
import {engineFile} from '../runtime/harness.mjs'

const root=fileURLToPath(new URL('../..',import.meta.url))
const regions=[{actor:'arm',layer:4,surface:'enamel',regions:[
  {name:'tip',bone:'elbow',offset:[0,.75,0],shape:{type:'sphere',radius:.125}}
]}]
const regionProbe=`    let tip_res = ci.field("results").field("tip").index(0) catch { _ => std.json.Cursor.new("{}") }
    let pose_raw = std.text.from_utf8_lossy(tip_res.field("translation").raw() catch { _ => std.text.from_utf8_lossy(cs.field("pose").raw() catch { _ => "null" }) })
    let px = tip_res.field("translation").index(0).as_f64() catch { _ => 0.0f64 }
    let py = tip_res.field("translation").index(1).as_f64() catch { _ => 0.0f64 }
    let pz = tip_res.field("translation").index(2).as_f64() catch { _ => 0.0f64 }
    let ray_z = pz + 2.0f64
    let ray_res = ci.field("results").field("ray").index(0) catch { _ => std.json.Cursor.new("{}") }
    let hit_id = ray_res.str_or("id", "") catch { _ => "" }
    let hit_raw = std.text.from_utf8_lossy(cs.field("hit").raw() catch { _ => "null" })
    if hit_id != "" {
        let hit_reg = ray_res.str_or("region", "") catch { _ => "" }
        let hit_bone = ray_res.str_or("bone", "") catch { _ => "" }
        let hit_surf = ray_res.str_or("surface", "") catch { _ => "" }
        hit_raw = "[\\"\${hit_id}\\",\\"\${hit_reg}\\",\\"\${hit_bone}\\",\\"\${hit_surf}\\"]"
    }
    let reqs = "{\\"tip\\":{\\"type\\":\\"hitRegions\\",\\"actor\\":\\"arm\\"},\\"ray\\":{\\"type\\":\\"ray\\",\\"origin\\":[\${px},\${py},\${ray_z}],\\"direction\\":[0,0,-1],\\"distance\\":3,\\"filter\\":{\\"terrain\\":false,\\"hitRegions\\":true,\\"mask\\":4,\\"limit\\":1}}}"`
const boneProbe=`    let joint_res = ci.field("results").field("joint") catch { _ => std.json.Cursor.new("null") }
    let pose_raw = std.text.from_utf8_lossy(joint_res.field("rotation").raw() catch { _ => std.text.from_utf8_lossy(cs.field("pose").raw() catch { _ => "null" }) })
    let hit_raw = "null"
    let reqs = "{\\"joint\\":{\\"type\\":\\"bone\\",\\"actor\\":\\"arm\\",\\"bone\\":\\"elbow\\"}}"`

// A project folder with its own daemon state, and a call that answers in JSON.
function workspace(){
  const work=mkdtempSync(join(tmpdir(),'pose-export-'))
  const project=join(work,'game')
  const env={...process.env,ENGINE_HOME:root,ENGINE_STATE:join(work,'state')}
  delete env.ENGINE_SESSION
  delete env.ENGINE_SOCKET
  let session
  function call(op,args){
    const input=JSON.stringify({session,...args})
    try{
      return JSON.parse(execFileSync(engineFile(root),[op,'-'],{cwd:root,input,env,encoding:'utf8'}))
    }catch(e){throw Error(op+': '+(e.stdout||e.message))}
  }
  call('project.create',{path:project,template:'blank',requestKey:'create'})
  const opened=call('session.open',{project,requestKey:'open'})
  session=opened.session
  mkdirSync(join(project,'assets'),{recursive:true})
  return {project,call,revision:opened.revision,close(){
    call('session.close',{requestKey:'close'})
    rmSync(work,{recursive:true,force:true})
  }}
}
function arm(project,path,options=''){
  execFileSync(process.platform==='win32'?'python':'python3',['-B','-c',
    `from pathlib import Path; from skinned_bend import bend; import sys; bend(Path(sys.argv[1]),around=12,along=24${options})`,
    join(project,path)],{cwd:join(root,'tests/e2e')})
  return path
}
// Export the revision and load its browser player.
async function player(call,project,revision,name=''){
  const job=call('build.create',{revision,requestKey:'build'+name})
  let result
  // A build shares the machine with other tests.
  for(let i=0;i<5&&result?.state!=='succeeded';i++)result=call('job.wait',{job:job.id,timeoutMs:120000})
  assert.equal(result.state,'succeeded',JSON.stringify(result))
  const {build}=result.result
  call('export.web',{build,path:'dist/web'+name,requestKey:'export'+name})
  const dir=join(project,'dist/web'+name,'app-'+build)
  const {Game,initSync}=await import(pathToFileURL(join(dir,'player.js')))
  initSync({module:readFileSync(join(dir,'player_bg.wasm'))})
  const world=readFileSync(join(dir,'world.json'),'utf8')
  const ordersPath=join(dir,'orders.venom')
  const ordersBytes=readFileSync(existsSync(ordersPath)?ordersPath:join(dir,'orders.psbc'))
  const game=new Game(world,ordersBytes)
  game.reset(JSON.parse(world).game.seed,0)
  return {game,build}
}

for(const region of [true,false])test(region?'animated hit region export':'standalone bone export',async t=>{
  const {project,call,revision:first,close}=workspace()
  let game
  try{
    const path=arm(project,'assets/arm.glb')
    const asset=call('asset.import',{base:first,requestKey:'import',id:'tube',path,
      settings:{visual:true},author:'Test',license:'Original generated geometry',distribute:true})
    const bound=call('plugin.animation.bind',{base:asset.revision,requestKey:'bind',asset:'tube'})
    assert.equal(bound.details.bound,true)
    const play={sdk:{version:1},state:{},controls:{move:false}}
    if(region)play.physics={hitRegions:regions}
    const source=`@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let cs = std.json.Cursor.new(state)
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let sec = tick.to_f64() / 60.0f64
${region?regionProbe:boneProbe}
    .Ok("{\\"state\\":{\\"pose\\":\${pose_raw},\\"hit\\":\${hit_raw}},\\"requests\\":\${reqs},\\"actors\\":{\\"arm\\":{\\"clip\\":\\"bend\\",\\"seconds\\":\${sec},\\"animation\\":{\\"rate\\":0}}}}")
}
`
    const {revision}=call('scene.patch',{base:bound.revision,requestKey:'scene',ops:[
      {op:'game.set',field:'play',value:play},
      {op:'game.set',field:'rules',value:'game'},
      {op:'script.set',id:'game',source},
      {op:'create',id:'arm',at:[0,0,0],components:{Driver:{receive:false},
        Visual:{kind:'model',asset:'tube',clip:'bend',gi:false}}}
    ]})
    const {run}=call('run.start',{revision,seat:0,requestKey:'start'})
    call('run.step',{run,expectedTick:0,ticks:5,requestKey:'early'})
    const early=call('play.inspect',{run}).state
    const {digest}=call('run.step',{run,expectedTick:5,ticks:10,requestKey:'late'})
    const last=call('play.inspect',{run}).state
    assert.ok(early.pose&&last.pose)
    assert.notDeepEqual(early.pose,last.pose,'Bend clip must move the sampled pose')
    if(region)assert.deepEqual(last.hit,['arm','tip','elbow','enamel'])

    const web=await player(call,project,revision)
    game=web.game
    game.advance(5)
    assert.deepEqual(JSON.parse(game.status()).play.state,early)
    game.advance(10)
    assert.deepEqual(JSON.parse(game.status()).play.state,last)
    assert.equal(game.digest(),digest)
    t.diagnostic(`build ${web.build} tick 15 digest ${digest}`)
  }finally{
    game?.free()
    close()
  }
})

test('reimported clip keeps its hit regions',async t=>{
  const {project,call,revision:opened,close}=workspace()
  let game
  try{
    let step=0
    const edit=(op,args)=>call(op,{requestKey:'edit'+step++,...args})
    const tube=(base,path,extra={})=>edit('asset.import',{base,id:'tube',path,settings:{visual:true},author:'Test',
      license:'Original generated geometry',distribute:true,...extra})
    const imported=tube(opened,arm(project,'assets/arm.glb'),{rebind:true})
    assert.equal(imported.details.binding.bound,true)
    assert.equal(imported.details.binding.lostNodes,undefined)
    // The actor is shared by two levels, and travels at tick 6.
    const {revision:before}=edit('scene.patch',{base:imported.revision,ops:[
      {op:'game.set',field:'play',value:{sdk:{version:1},state:{},controls:{move:false},physics:{hitRegions:regions}}},
      {op:'game.set',field:'rules',value:'game'},
      {op:'script.set',id:'game',source:`@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let cs = std.json.Cursor.new(state)
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let sec = tick.to_f64() / 60.0f64
    let lid = ci.field("level").str_or("id", "") catch { _ => "" }
${regionProbe}
    let out = std.bytes.Bytes.with_capacity(512u64)
    out.push_str("{\\"state\\":{\\"pose\\":\${pose_raw},\\"hit\\":\${hit_raw},\\"level\\":\\"\${lid}\\"},\\"requests\\":\${reqs},\\"actors\\":{\\"arm\\":{\\"clip\\":\\"bend\\",\\"seconds\\":\${sec},\\"animation\\":{\\"rate\\":0}}}")
    if tick == 4u64 {
        out.push_str(",\\"level\\":{\\"to\\":\\"vault\\"}")
    }
    out.push_str("}")
    .Ok(out.into_str_lossy())
}
`},
      {op:'create',id:'arm',at:[0,0,0],components:{Driver:{receive:false},
        Visual:{kind:'model',asset:'tube',clip:'bend',gi:false}}},
      {op:'level.configure',value:{version:1,initial:'shore',shared:['camera','arm'],references:['arm'],
        scenes:{shore:{},vault:{tags:['vault']}}}}
    ]})
    const play=revision=>{
      const {run}=call('run.start',{revision,seat:0,requestKey:'start'+step++})
      const {digest}=call('run.step',{run,expectedTick:0,ticks:30,requestKey:'run'+step++})
      const {state}=call('play.inspect',{run})
      assert.equal(state.level,'vault')
      assert.deepEqual(state.hit,['arm','tip','elbow','enamel'])
      return {digest,...state}
    }
    const old=play(before)
    assert.ok(old.pose[2]>.5,'the first clip bends toward +Z')

    const path=arm(project,'assets/back.glb',',turn=-1')
    assert.throws(()=>tube(before,path),/hitRegions\.arm.*rebind: true/)
    const renamed=arm(project,'assets/renamed.glb',',turn=-1,joint="forearm"')
    assert.throws(()=>tube(before,renamed,{rebind:true}),/hitRegions\.arm.*tube has no bone elbow/)
    const dry=call('asset.import',{base:before,id:'tube',path,settings:{visual:true},author:'Test',
      license:'Original generated geometry',distribute:true,rebind:true,dryRun:true})
    assert.equal(dry.details.binding.bound,true)
    assert.equal(dry.revision,undefined)

    // None of the attempts moved the head, so its base is still current.
    const {revision,details}=tube(before,path,{rebind:true})
    assert.equal(details.binding.stale,false)
    assert.deepEqual(details.binding.lostNodes,[])
    assert.equal(details.binding.meshId,dry.details.binding.meshId)
    const now=play(revision)
    assert.ok(now.pose[2]< -.5,'the hit volume follows the new clip')
    // What models.pose samples is what the renderer draws.
    const drawn=call('models.pose',{revision,id:'tube',clip:'bend',seconds:29/60,table:'nodes'}).rows.find(r=>r.name==='elbow')
    const at=[0,1,2].map(i=>drawn.matrix[4+i]*.75+drawn.matrix[12+i])
    for(let i=0;i<3;i++)assert.ok(Math.abs(at[i]-now.pose[i])<.05,`${at} is not ${now.pose}`)
    game=(await player(call,project,revision)).game
    game.advance(30)
    assert.equal(game.digest(),now.digest)
    // The same clip as a donor. A replacement keeps the pin on the same terms.
    const spares=tube(revision,'assets/arm.glb',{id:'old'}).revision
    const swap={id:'tube',replacement:'old'}
    const check=args=>call('models.compatibility',{revision:spares,...swap,...args})
    assert.match(JSON.stringify(check().issues),/hitRegions\.arm.*rebind: true/)
    assert.throws(()=>edit('models.replace',{base:spares,...swap}),/incompatible_replacement/)
    assert.equal(check({rebind:true}).compatible,true)
    const replaced=edit('models.replace',{base:spares,...swap,rebind:true})
    assert.deepEqual([replaced.details.binding.stale,replaced.details.binding.lostNodes],[false,[]])
    assert.deepEqual(play(replaced.revision).pose,old.pose)
    const away=edit('revision.revert',{base:replaced.revision,revision:replaced.revision})
    const undone=edit('revision.revert',{base:away.revision,revision})
    assert.equal(play(undone.revision).digest,old.digest)

    // Without a hit region nothing refuses a lost pin, so the import says so.
    const free=edit('scene.patch',{base:undone.revision,ops:[{op:'game.set',field:'play',value:{sdk:{version:1},state:{},controls:{move:false}}},
      {op:'script.set',id:'game',source:'@deterministic\npub fn step(state: str, _input: str) -> Result<str, str> {\n    .Ok("{\\"state\\":${state}}")\n}\n'}]})
    assert.equal(tube(free.revision,path,{dryRun:true,requestKey:undefined}).details.binding.dropped,true)
    assert.deepEqual(tube(free.revision,renamed,{dryRun:true,rebind:true,requestKey:undefined}).details.binding.lostNodes,['elbow'])
    t.diagnostic(`tip ${old.pose} then ${now.pose}`)
  }finally{
    game?.free()
    close()
  }
})

test('a cutscene poses an actor as a film does',async t=>{
  const {project,call,revision:first,close}=workspace()
  let game
  try{
    const path=arm(project,'assets/arm.glb')
    const asset=call('asset.import',{base:first,requestKey:'import',id:'tube',path,rebind:true,
      settings:{visual:true},author:'Test',license:'Original generated geometry',distribute:true})
    const keys=(...rows)=>({keys:rows.map(([frame,value])=>({frame,value}))})
    const pose={
      look:[{node:'elbow',axis:[0,1,0],limit:3,target:keys([0,[2,1,0]],[30,[-1,3,1]]),weight:keys([0,0],[10,1])}],
      joints:[{node:'elbow',additive:true,rotation:[0,.6,0,.8],weight:keys([10,0],[30,1])}]
    }
    const sequence={version:1,fps:[60,1],bindings:{tip:{entity:'arm',rig:{node:'elbow'},offset:[0,.75,0]}},
      shots:[{id:'point',range:[0,40],tracks:{eye:[0,1,6],target:[0,1,0],focalMm:50},actors:{arm:{pose}}}]}
    const play={sdk:{version:1},state:{},controls:{move:false},sequences:{point:sequence}}
    // The film looks at the ticks before the game shows the same as a cutscene.
    const source=`@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let cs = std.json.Cursor.new(state)
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let joint_res = ci.field("results").field("joint") catch { _ => std.json.Cursor.new("null") }
    let matrix_raw = std.text.from_utf8_lossy(joint_res.field("matrix").raw() catch { _ => std.text.from_utf8_lossy(cs.field("matrix").raw() catch { _ => "null" }) })
    let own_raw = std.text.from_utf8_lossy(ci.field("actors").field("arm").field("animation").raw() catch { _ => "null" })
    let out = std.bytes.Bytes.with_capacity(512u64)
    out.push_str("{\\"state\\":{\\"matrix\\":\${matrix_raw},\\"own\\":\${own_raw}},\\"requests\\":{\\"joint\\":{\\"type\\":\\"bone\\",\\"actor\\":\\"arm\\",\\"bone\\":\\"elbow\\"}},\\"actors\\":{\\"arm\\":{\\"clip\\":\\"bend\\",\\"seconds\\":0.4,\\"animation\\":{\\"rate\\":0}}}")
    if tick == 59u64 {
        out.push_str(",\\"sequence\\":{\\"play\\":\\"point\\",\\"skip\\":true}")
    } else if tick == 95u64 {
        out.push_str(",\\"sequence\\":{\\"skip\\":true}")
    }
    out.push_str("}")
    .Ok(out.into_str_lossy())
}
`
    const {revision}=call('scene.patch',{base:asset.revision,requestKey:'scene',ops:[
      {op:'game.set',field:'play',value:play},
      {op:'game.set',field:'rules',value:'game'},
      {op:'script.set',id:'game',source},
      {op:'create',id:'arm',at:[0,0,0],components:{Driver:{},
        Visual:{kind:'model',asset:'tube',clip:'bend',gi:false}}}
    ]})
    const {run}=call('run.start',{revision,seat:0,requestKey:'start'})
    // Scripts see the pose of the tick before. Tick 60 shows frame 0.
    const tips=[]
    let tick=0
    const upTo=n=>{
      const {digest,error}=call('run.step',{run,expectedTick:tick,ticks:n-tick,requestKey:'to'+n})
      assert.ok(!error,error)
      tick=n
      const {matrix:m,own}=call('play.inspect',{run}).state
      return {digest,own,tip:[0,1,2].map(i=>m[4+i]*.75+m[12+i])}
    }
    const before=upTo(50)
    const frames=[0,5,10,20,30,34]
    for(const f of frames)tips.push(upTo(61+f))
    // The skip was asked for in tick 95 and is carried out in tick 96.
    const after=upTo(97)
    assert.deepEqual(after.tip,before.tip,'the actor is given back')
    for(const at of tips)assert.deepEqual(at.own,before.own,'the script sees its own animation')

    const web=await player(call,project,revision)
    game=web.game
    game.advance(97)
    assert.equal(game.digest(),after.digest)
    const film={...sequence,shots:[{...sequence.shots[0],startTick:10}]}
    const {artifact,rows}=call('sequence.sample',{build:web.build,sequence:film,subjects:['tip'],measures:['screenBounds'],frames,width:320,height:180})
    const list=rows??call('artifact.read',{id:artifact}).data.rows
    assert.equal(list.length,frames.length)
    let worst=0
    list.forEach((row,i)=>{
      const at=row.views[0].subjects.find(s=>s.id==='tip').worldAnchor
      const away=Math.hypot(...at.map((v,k)=>v-tips[i].tip[k]))
      worst=Math.max(worst,away)
      assert.ok(away<1e-4,`frame ${frames[i]}: ${tips[i].tip} in the game and ${at} in the film`)
    })
    assert.ok(Math.hypot(...tips[0].tip.map((v,k)=>v-before.tip[k]))<1e-6,'no weight yet')
    assert.ok(Math.hypot(...tips[4].tip.map((v,k)=>v-before.tip[k]))>.3,'the arm points elsewhere')
    t.diagnostic(`film and game are at most ${worst} m apart`)
  }finally{
    game?.free()
    close()
  }
})
