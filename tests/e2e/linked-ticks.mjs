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

function exercise(){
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
    assert.ok(job && row)
    assert.notEqual(commands,-1n)
    try{
      assert.ok(e.pe_tick_calculate(job,row))
      assert.equal(e.pe_tick_calculate(job,row),0,'packet already computed')
      assert.equal(g.tick(),tick-1)
      assert.equal(e.pe_tick_publish(g._handle,row),1)
      assert.equal(e.pe_tick_publish(g._handle,row),0)
    }finally{e.pe_tick_close(job)}
  }
  // A different host can use the handle API without the JS queue. A
  // descendant must not overwrite a recomputed predecessor, even when
  // the descendant itself had no commands.
  const revised=start(31)
  const stale=e.pe_tick_begin(revised._handle)
  try{
    const first=e.pe_tick_record(revised._handle,1)
    const second=e.pe_tick_record(revised._handle,2)
    assert.ok(e.pe_tick_calculate(stale,first) && e.pe_tick_calculate(stale,second))
    assert.equal(revised.controls({turn:1}),1)
    assert.equal(e.pe_tick_publish(revised._handle,first),0)
    revised.advance(1)
    assert.equal(e.pe_tick_publish(revised._handle,second),0,'old command prefix')
    const third=e.pe_tick_record(revised._handle,3)
    e.pe_tick_calculate(stale,third)
    revised.advance(1)
    assert.equal(e.pe_tick_publish(revised._handle,third),0,'already stale worker')
    assert.equal(JSON.parse(revised.hud()).play.held,2)
  }finally{e.pe_tick_close(stale);revised.free()}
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
          ownerStep(scheduled)
          if(first)ordered.advance(1)
          const hud=JSON.parse(scheduled.hud())
          assert.deepEqual(JSON.parse(scheduled.status()).script,JSON.parse(ordered.status()).script)
          assert.equal(scheduled.digest(),ordered.digest())
          assert.deepEqual(hud,JSON.parse(ordered.hud()))
          assert.equal(hud.play.steps,tick)
          assert.equal(hud.play.held,Math.max(0,Math.min(3,tick-3)))
        }
        const recording=ordered.save()
        assert.deepEqual(JSON.parse(scheduled.save()),JSON.parse(recording))
        scheduled.reset(seed+1,0)
        scheduled.restore(recording)
        assert.deepEqual(JSON.parse(scheduled.hud()),JSON.parse(ordered.hud()))
        ownerStep(scheduled)
        ordered.advance(1)
        assert.equal(scheduled.digest(),ordered.digest())
        assert.deepEqual(JSON.parse(scheduled.hud()),JSON.parse(ordered.hud()))
      }finally{scheduled.free();ordered.free()}
    }
  }
}

// Run several ticks on a real worker before the owner accepts even one.
// Compare the private game, public reports and renderer state at each release.
async function exerciseWorker(pending,cpu){
  const world=readFileSync(join(app,'world.json'),'utf8')
  const orders=readFileSync(join(app,'orders.venom'))
  const live=new Game(world,orders),serial=new Game(world,orders)
  const same=()=>{
    assert.equal(live.tick(),serial.tick())
    assert.equal(live.digest(),serial.digest())
    assert.deepEqual(JSON.parse(live.hud()),JSON.parse(serial.hud()))
    assert.deepEqual(JSON.parse(live.status()).script,JSON.parse(serial.status()).script)
    assert.deepEqual(JSON.parse(live.save()),JSON.parse(serial.save()))
  }
  function timings(...expected){
    const rows=live.timings()
    assert.equal(rows.length,7*expected.length,'one CPU sample per committed tick')
    for(const [i,tick] of expected.entries()){
      const row=rows.subarray(i*7,i*7+7)
      assert.equal(row[0],tick)
      assert.ok(row[1]>0 && row.slice(1).every(value=>Number.isFinite(value)&&value>=0),
        'invalid phase durations '+JSON.stringify([...row]))
      assert.ok(Math.abs(row[1]-row[3]-row[4]-row[5]-row[6])<0.01)
    }
    assert.equal(live.timings().length,0,'a CPU row must drain once')
    return rows
  }
  async function ready(n){
    assert.equal(pending.can_predict(live),true)
    assert.equal(pending.start(live,n),true)
    assert.equal(pending.outstanding.length,n)
    const deadline=performance.now()+30000
    while(!pending.outstanding.every(row=>Atomics.load(cpu,row.slot)===2)){
      if(performance.now()>deadline)throw Error('Timed out awaiting linked worker rows')
      await delay(2)
    }
    same()
    timings()
  }
  try{
    for(const game of [live,serial])game.reset(924,0)
    await ready(4)
    // Completed results can be held for many frames while the app is
    // paused. No part of that interval belongs to simulation.
    await delay(250)
    for(let tick=1;tick<=4;tick++){
      assert.equal(pending.advance_live(live,1),tick)
      serial.advance(1)
      same()
      assert.ok(timings(tick)[1]<250,'mailbox wait counted as CPU time')
    }
    // Force rejection after the worker has run the guest. None of its
    // already-computed descendants may be applied to the changed timeline.
    await ready(4)
    for(const game of [live,serial])assert.equal(game.controls({turn:1}),5)
    assert.equal(pending.advance_live(live,1),5)
    serial.advance(1)
    same()
    assert.equal(pending.outstanding.length,0)
    timings(5)
    await ready(3)
    assert.equal(pending.queue_live(live,JSON.stringify({}),0),9)
    assert.equal(pending.advance_live(live,3),8)
    serial.advance(3)
    assert.equal(serial.controls({}),9)
    same()
    timings(6,7,8)
    await ready(2)
    for(const game of [live,serial])game.seek(3)
    assert.equal(pending.advance_live(live,1),4)
    serial.advance(1)
    same()
    timings(4)
    pending.stop()
    for(const game of [live,serial])game.advance(6)
    timings()
    const restored=live.save()
    for(const game of [live,serial])game.restore(restored)
    await ready(2)
    assert.equal(pending.advance(live,2),12)
    serial.advance(2)
    timings(11,12)
    same()
  }finally{pending.stop();serial.free();live.free()}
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
    exercise()
    await exerciseWorker(pending,cpu)
    assert.ok(Atomics.load(cpu,10)>=before+13,'expected thirteen linked worker calculations')
    console.log('PASS linked worker checkpoints, release order and late input')
  }finally{
    pending.free()
    Atomics.store(cpu,2,1)
    Atomics.add(cpu,6,1)
    Atomics.notify(cpu,6)
    await exited
  }
}else exercise()
if(isMainThread)console.log('PASS linked gameplay, pending input, seeds, HUD and replay')
