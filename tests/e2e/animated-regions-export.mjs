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

for(const region of [true,false])test(region?'animated hit region export':'standalone bone export',async t=>{
  const work=mkdtempSync(join(tmpdir(),'pose-export-'))
  const project=join(work,'game')
  const env={...process.env,ENGINE_HOME:root,ENGINE_STATE:join(work,'state')}
  delete env.ENGINE_SESSION
  delete env.ENGINE_SOCKET
  let session,game
  function call(op,args){
    const input=JSON.stringify({session,...args})
    try{
      return JSON.parse(execFileSync(engineFile(root),[op,'-'],{cwd:root,input,env,encoding:'utf8'}))
    }catch(e){throw Error(op+': '+(e.stdout||e.message))}
  }
  try{
    call('project.create',{path:project,template:'blank',requestKey:'create'})
    const opened=call('session.open',{project,requestKey:'open'})
    session=opened.session
    mkdirSync(join(project,'assets'),{recursive:true})
    const path='assets/arm.glb'
    execFileSync(process.platform==='win32'?'python':'python3',['-B','-c',
      'from pathlib import Path; from skinned_bend import bend; import sys; bend(Path(sys.argv[1]),around=12,along=24)',
      join(project,path)],{cwd:join(root,'tests/e2e')})
    const asset=call('asset.import',{base:opened.revision,requestKey:'import',id:'tube',path,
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
    const first=call('play.inspect',{run}).state
    const {digest}=call('run.step',{run,expectedTick:5,ticks:10,requestKey:'late'})
    const last=call('play.inspect',{run}).state
    assert.ok(first.pose&&last.pose)
    assert.notDeepEqual(first.pose,last.pose,'Bend clip must move the sampled pose')
    if(region)assert.deepEqual(last.hit,['arm','tip','elbow','enamel'])

    const job=call('build.create',{revision,requestKey:'build'})
    const result=call('job.wait',{job:job.id,timeoutMs:120000})
    assert.equal(result.state,'succeeded',JSON.stringify(result))
    const {build}=result.result
    call('export.web',{build,path:'dist/web',requestKey:'export'})
    const dir=join(project,'dist/web/app-'+build)
    const {Game,initSync}=await import(pathToFileURL(join(dir,'player.js')))
    initSync({module:readFileSync(join(dir,'player_bg.wasm'))})
    const world=readFileSync(join(dir,'world.json'),'utf8')
    game=new Game(world,readFileSync(join(dir,'orders.psbc')))
    game.reset(JSON.parse(world).game.seed,0)
    game.advance(5)
    assert.deepEqual(JSON.parse(game.status()).play.state,first)
    game.advance(10)
    assert.deepEqual(JSON.parse(game.status()).play.state,last)
    assert.equal(game.digest(),digest)
    t.diagnostic(`build ${build} tick 15 digest ${digest}`)
  }finally{
    game?.free()
    if(session)call('session.close',{requestKey:'close'})
    rmSync(work,{recursive:true,force:true})
  }
})
