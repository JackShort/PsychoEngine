// scripts/with-env node tests/e2e/animated-regions-export.mjs
// Neither script installs a simulation guest. An explicit rig binding must
// survive export for both region physics and standalone socket reads.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdirSync,mkdtempSync,readFileSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import test from 'node:test'
import {fileURLToPath,pathToFileURL} from 'node:url'
import {engineFile} from '../runtime/harness.mjs'

const root=fileURLToPath(new URL('../..',import.meta.url))
const regions=[{actor:'arm',layer:4,surface:'enamel',regions:[
  {name:'tip',bone:'elbow',offset:[0,.75,0],shape:{type:'sphere',radius:.125}}
]}]
const regionProbe=`
  const tip=f.scene({type:'hitRegions',actor:'arm'})[0]
  f.state.pose=tip.translation
  const [x,y,z]=tip.translation
  const h=f.scene({type:'ray',origin:[x,y,z+2],direction:[0,0,-1],distance:3,
    filter:{terrain:false,hitRegions:true,mask:4,limit:1}})[0]
  f.state.hit=[h.id,h.region,h.bone,h.surface]`
const boneProbe=`
  const joint=f.scene({type:'bone',actor:'arm',bone:'elbow'})
  f.state.pose=joint?joint.rotation:null`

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
  const game=new Game(world,readFileSync(join(dir,'orders.psbc')))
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
    const source=`function step(f){
      ${region?regionProbe:boneProbe}
      return {actors:{arm:{clip:'bend',seconds:f.tick/60,animation:{rate:0}}}}
    }return {step}`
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
      {op:'script.set',id:'game',source:`function step(f){
        ${regionProbe}
        f.state.level=f.level.id
        return {actors:{arm:{clip:'bend',seconds:f.tick/60,animation:{rate:0}}},
          ...f.tick===4?{level:{to:'vault'}}:{}}
      }return {step}`},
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
      {op:'script.set',id:'game',source:'function step(f){return {}}return {step}'}]})
    assert.equal(tube(free.revision,path,{dryRun:true,requestKey:undefined}).details.binding.dropped,true)
    assert.deepEqual(tube(free.revision,renamed,{dryRun:true,rebind:true,requestKey:undefined}).details.binding.lostNodes,['elbow'])
    t.diagnostic(`tip ${old.pose} then ${now.pose}`)
  }finally{
    game?.free()
    close()
  }
})
