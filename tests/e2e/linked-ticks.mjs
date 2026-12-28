// A linked program must keep its authoritative dispatcher. Run against a
// sealed player's own client or specify a second, threaded build of the same game.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join,resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {setTimeout as delay} from 'node:timers/promises'
import {isMainThread,Worker,workerData} from 'node:worker_threads'

const [app,client=app]=workerData?.paths??process.argv.slice(2).map(x=>resolve(x))
const player=await import(pathToFileURL(join(client,'player.js')))
const {Game,initSync}=player
const module=workerData?.module??new WebAssembly.Module(readFileSync(join(client,'player_bg.wasm')))
const {exports:e,memory}=initSync({module,memory:workerData?.memory,thread:workerData?.thread})

function exercise(pending){
  const world=readFileSync(join(app,'world.json'),'utf8')
  const orders=readFileSync(join(app,'orders.venom'))
  const start=seed=>{
    const g=new Game(world,orders)
    g.reset(seed,0)
    return g
  }
  function ownerStep(g){
    const tick=g.tick()+1
    const job=e.pe_tick_begin(g._handle)
    const row=e.pe_tick_record(g._handle,tick)
    const commands=e.pe_tick_commands(g._handle,tick)
    let result=0
    try{
      if(job&&row){
        assert.ok(e.pe_tick_calculate(job,row))
        result=e.pe_tick_publish(g._handle,row)
      }else if(row)e.pe_tick_drop(row)
    }finally{if(job)e.pe_tick_close(job)}
    if(!result){
      if(pending){
        assert.equal(pending.can_predict(g),false)
        assert.equal(pending.start(g,4),false)
        assert.equal(pending.advance_live(g,1),tick)
      }else g.advance(1)
    }
    return {job:!!job,row:!!row,commands:Number(commands),result}
  }
  for(const seed of [1,7,924]){
    for(const first of [false,true]){
      const ordered=start(seed),scheduled=start(seed)
      try{
        for(let tick=1;tick<=8;tick++){
          // Start with no inputs. Then exercise a pending press and release.
          if(tick===4||tick===7){
            const input=tick===4?{turn:1}:{}
            for(const g of [ordered,scheduled])assert.equal(g.controls(input),tick)
          }
          if(!first)ordered.advance(1)
          const result=ownerStep(scheduled)
          if(first)ordered.advance(1)
          const hud=JSON.parse(scheduled.hud())
          if(result.result)console.log(JSON.stringify({seed,tick,first,result,actual:hud,expected:JSON.parse(ordered.hud())}))
          assert.equal(scheduled.digest(),ordered.digest())
          assert.deepEqual(hud,JSON.parse(ordered.hud()))
          assert.equal(hud.play.steps,tick)
          assert.equal(hud.play.held,Math.max(0,Math.min(3,tick-3)))
          assert.deepEqual(result,{job:false,row:false,commands:-1,result:0})
        }
        const recording=ordered.save()
        assert.deepEqual(JSON.parse(scheduled.save()),JSON.parse(recording))
        scheduled.reset(seed+1,0)
        scheduled.restore(recording)
        assert.deepEqual(JSON.parse(scheduled.hud()),JSON.parse(ordered.hud()))
        assert.deepEqual(ownerStep(scheduled),{job:false,row:false,commands:-1,result:0})
        ordered.advance(1)
        assert.equal(scheduled.digest(),ordered.digest())
        assert.deepEqual(JSON.parse(scheduled.hud()),JSON.parse(ordered.hud()))
      }finally{scheduled.free();ordered.free()}
    }
  }
}

if(!isMainThread)player.pe_cpu_run()
else if(player.PE_WEB_THREADS){
  const cpu=new Int32Array(memory.buffer,e.pe_thread_control(),192)
  const worker=new Worker(new URL(import.meta.url),{
    workerData:{paths:[app,client],module,memory,thread:player.pe_thread_stack(1)}
  })
  const exited=new Promise((accept,reject)=>{
    worker.on('error',reject)
    worker.on('exit',code=>code?reject(Error('tick worker exit '+code)):accept())
  })
  const pending=new player.PendingTick()
  try{
    const deadline=performance.now()+30000
    while(!player.pe_cpu_async()){
      if(performance.now()>deadline)throw Error('Tick worker failed to register')
      await delay(5)
    }
    const before=Atomics.load(cpu,10)
    exercise(pending)
    assert.equal(Atomics.load(cpu,10),before,'linked gameplay must run on its owner')
    console.log('PASS live tick worker deferred to the linked owner')
  }finally{
    pending.free()
    Atomics.store(cpu,2,1)
    Atomics.add(cpu,6,1)
    Atomics.notify(cpu,6)
    await exited
  }
}else exercise(null)
if(isMainThread)console.log('PASS linked gameplay, pending input, seeds, HUD and replay')
