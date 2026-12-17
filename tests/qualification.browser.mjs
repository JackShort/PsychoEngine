// Passed as a self-contained page.evaluate callback. Load the ordinary shipped
// Game API here. Only the separate timing pass uses verification-only exports.
export async function certify({release,folder}){
  const check=(ok,where)=>{if(!ok)throw Error("Qualification failed at "+where)}
  const equal=(a,b)=>JSON.stringify(a)===JSON.stringify(b)
  const load=async path=>{
    const response=await fetch("./"+folder+"/"+path)
    check(response.ok,"loading "+path)
    return response
  }
  const bytes=async path=>new Uint8Array(await (await load(path)).arrayBuffer())
  const read=async path=>(await load(path)).text()
  const {Game,default:initialize}=await import("./"+release+"/player.js")
  check(!Game.prototype.rule_time,"verification export in shipping module")
  const [module,world,code,reference,sdkWorld,sdkCode,sdk]=await Promise.all([
    WebAssembly.compileStreaming(fetch("./"+release+"/player_bg.wasm")),
    read("fixture.json"),bytes("orders.psbc"),read("native.json").then(JSON.parse),
    read("gameplay/world.json"),bytes("gameplay/orders.psbc"),read("gameplay/native.json").then(JSON.parse)
  ])
  const {memory}=await initialize({module_or_path:module})
  const {recording,digests}=reference
  const make=(rules=code)=>{
    const game=new Game(world,rules)
    game.reset(recording.seed,recording.seat)
    for(const action of recording.inputs)game.command(JSON.stringify(action))
    return game
  }
  const committed=g=>[g.tick(),g.horizon(),g.save(),g.ledger(),g.receipts(),g.events(0)]
  function stop(g,reason,at){
    const prior=committed(g)
    let message
    for(let i=0;i<2;i++){
      let failure
      try{g.advance(1)}catch(e){failure=String(e)}
      check(failure?.includes(reason)&&failure.includes("tick "+at),"expected "+reason+" at "+at+", got "+failure)
      check(equal(committed(g),prior),reason+" rollback")
      const status=JSON.parse(g.status())
      check(status.error===failure&&status.script.heap===0,"failed VM was not retired")
      if(i)check(message===failure,"paused retry")
      message=failure
    }
    return message
  }
  const g=make(),elapsed=[],checks=[],suffixes=[]
  const compare=(game,tick)=>{
    if(game.tick()!==tick||game.digest()!==digests[tick]){
      throw Error("First Wasm tick mismatch "+tick+" ("+game.digest()+" vs "+digests[tick]+")")
    }
  }
  const end=recording.ticks
  check(end===10000&&digests.length===10001,"native length")
  const begin=performance.now()
  for(let i=0;i<=end;i++){
    if(i){
      const start=performance.now()
      g.advance(1)
      elapsed.push(performance.now()-start)
    }
    compare(g,i)
    const checkpoint=reference.checkpoints.find(c=>c.ticks===i)
    if(checkpoint)check(equal(JSON.parse(g.save()),checkpoint),"save "+i)
  }
  const durationMs=performance.now()-begin
  const terminal=committed(g)
  check(equal(JSON.parse(terminal[2]),recording),"terminal recording")
  check(equal(JSON.parse(terminal[3]),reference.ledger),"terminal ledger")
  check(equal(JSON.parse(terminal[4]),reference.receipts),"order receipts")
  check(equal(JSON.parse(terminal[5]),reference.events),"terminal events")
  // Second full replay, then all suffixes with a new VM. Check every
  // intermediate state so a transient divergence cannot hide at the end.
  for(const checkpoint of [null,...reference.checkpoints]){
    const again=make()
    const start=checkpoint?.ticks??0
    if(checkpoint){
      again.restore(JSON.stringify(checkpoint))
      checks.push(start)
    }
    compare(again,start)
    for(let t=start+1;t<=end;t++){
      again.advance(1)
      compare(again,t)
    }
    check(equal(committed(again),terminal),"effects from checkpoint "+start)
    suffixes.push({from:start,states:end-start+1,digest:again.digest()})
    again.free()
  }
  g.seek(775)
  compare(g,775)
  const held=recording.inputs.find(c=>c.id==="held")
  g.command(JSON.stringify(held))
  g.advance(1)
  compare(g,776)
  g.seek(775)
  compare(g,775)
  g.command(JSON.stringify({...held,id:"alternate",action:"regroup"}))
  g.advance(1)
  check(g.digest()===reference.changedAt776&&g.digest()!==digests[776],"branch")
  g.restore(terminal[2])
  check(equal(committed(g),terminal),"returning to pinned route")
  g.free()
  const failures=[]
  for(const fault of reference.failures){
    const broken=make(await bytes(fault.kind+".psbc"))
    broken.advance(fault.lastValid)
    compare(broken,fault.lastValid)
    const before=JSON.parse(broken.ledger())
    check(equal(JSON.parse(broken.save()),fault.checkpoint),"fault checkpoint")
    check(equal(before.groups.map(g=>g.morale),fault.morale)&&before.orders===fault.orders,"prior morale and actions")
    check(JSON.parse(broken.receipts()).length===fault.receipts&&JSON.parse(broken.events(0)).length===fault.events,"prior effects")
    const message=stop(broken,fault.expected,fault.failedAt)
    check(fault.error===message,"different fault across targets "+message)
    broken.seek(fault.lastValid)
    check(stop(broken,fault.expected,fault.failedAt)===message,"failure after seek")
    broken.restore(JSON.stringify(fault.checkpoint))
    check(stop(broken,fault.expected,fault.failedAt)===message,"failure after restore")
    failures.push({kind:fault.kind,error:message,lastValid:broken.tick(),digest:broken.digest()})
    broken.free()
  }
  // Only a checkpoint may enter the public journal. A test-only progress
  // message proves the disposable worker executed the held order privately.
  // Recovery gets a fresh worker, the committed prefix and an input suffix.
  async function boot({data:m}){
    try{
      const {initSync,Game}=await import(m.api)
      initSync({module:m.module})
      const game=new Game(m.world,m.code)
      if(m.checkpoint){
        game.restore(m.checkpoint)
      }else{
        game.reset(m.seed,m.seat)
        for(const command of m.prefix)game.command(JSON.stringify(command))
        game.advance(775)
        postMessage({kind:"checkpoint",save:game.save(),digest:game.digest(),tick:game.tick()})
        m.suffix=await new Promise(resolve=>{onmessage=e=>resolve(e.data)})
      }
      for(const command of m.suffix)game.command(JSON.stringify(command))
      game.advance(1)
      if(!m.checkpoint)postMessage({kind:"progress",tick:game.tick(),digest:game.digest()})
      game.advance(10000)
      postMessage({kind:"terminal",data:[game.tick(),game.horizon(),game.save(),game.ledger(),game.receipts(),game.events(0)]})
      game.free()
    }catch(e){postMessage({kind:"error",message:String(e)})}
  }
  const prefix=recording.inputs.filter(c=>c.tick<=775)
  const suffix=recording.inputs.filter(c=>c.tick>775)
  const url=URL.createObjectURL(new Blob(["onmessage="+boot.toString()],{type:"text/javascript"}))
  const api=new URL("./"+release+"/player.js",location.href).href
  let journal,interrupted
  async function workerPass(recovery){
    const worker=new Worker(url)
    try{
      await new Promise((resolve,reject)=>{
        const timer=setTimeout(()=>reject(Error("worker verification timed out")),90000)
        const done=(error=null)=>{clearTimeout(timer);worker.terminate();error?reject(error):resolve()}
        worker.onerror=e=>done(Error(e.message))
        worker.onmessage=({data:m})=>{
          try{
            if(m.kind==="error")throw Error(m.message)
            if(!recovery&&m.kind==="checkpoint"){
              check(!journal&&m.tick===775&&m.digest===digests[775],"last committed worker prefix")
              check(equal(JSON.parse(m.save).inputs,prefix),"future input leaked into checkpoint")
              journal=m.save
              worker.postMessage(suffix)
            }else if(!recovery&&m.kind==="progress"){
              check(journal&&m.tick===776&&m.digest===digests[776],"worker interruption before publication")
              interrupted=m.tick
              done()
            }else if(recovery&&m.kind==="terminal"){
              check(equal(terminal,m.data),"worker recovery effects")
              done()
            }else throw Error("Unexpected worker publication "+m.kind)
          }catch(e){done(e)}
        }
        worker.postMessage({api,module,world,code,seed:recording.seed,seat:recording.seat,
          ...(recovery?{checkpoint:journal,suffix}:{prefix})})
      })
    }finally{worker.terminate()}
  }
  try{await workerPass(false);await workerPass(true)}
  finally{URL.revokeObjectURL(url)}
  const worker={lastValid:JSON.parse(journal).ticks,interrupted,uncommittedInputs:suffix.length,
    recovered:recording.digest,receipts:reference.receipts.length,events:reference.events.length}
  // A different, public blank-project fixture checks stateful behavior
  // scheduling, keyed random streams and typed effects on both sides.
  const actor=new Game(sdkWorld,sdkCode)
  actor.reset(sdk.checkpoint.seed,sdk.checkpoint.seat)
  for(const action of sdk.checkpoint.inputs)actor.command(JSON.stringify(action))
  const expected=t=>check(actor.tick()===t&&actor.digest()===sdk.digests[t],"SDK state "+t)
  const streams=()=>{
    const {play}=JSON.parse(actor.ledger())
    return {world:play.sdk.streams.world,
      sender:play.sdk.members.sender.bindings.guard.streams.meter,
      probe:play.sdk.members.probe.bindings.guard.streams.meter}
  }
  expected(0)
  for(let t=1;t<=8;t++){actor.advance(1);expected(t)}
  check(equal(JSON.parse(actor.save()),sdk.checkpoint),"SDK checkpoint")
  const prefixStreams=streams()
  check(Object.values(prefixStreams).every(n=>Number.isInteger(n)&&n>0),"SDK keyed draws")
  const prior=JSON.parse(actor.ledger()).play
  check(prior.sdk.queue.length===1&&Object.keys(prior.sdk.timers).length===3,"pending timers and message")
  check(prior.state.roll===sdk.draws.before&&prior.sdk.members.probe.bindings.guard.state.draw===sdk.draws.probeBefore,"initial draws")
  const faults=[]
  for(const fault of sdk.failures){
    actor.restore(JSON.stringify(fault.prior))
    expected(8)
    const reason=fault.id==="overrun"?"StepExceeded":"controlled behavior"
    const message=stop(actor,reason,9)
    check(message===fault.error,"behavior diagnostic differs from native "+message)
    check(equal(streams(),prefixStreams)&&JSON.parse(actor.events(0)).length===sdk.events.before,"failed draws and events")
    actor.seek(8)
    check(stop(actor,reason,9)===message&&equal(streams(),prefixStreams),"SDK fault after seek")
    faults.push({id:fault.id,error:message,lastValid:actor.tick(),digest:actor.digest()})
  }
  actor.restore(JSON.stringify(sdk.checkpoint))
  expected(8)
  for(let t=9;t<=16;t++){actor.advance(1);expected(t)}
  check(equal(JSON.parse(actor.save()),sdk.recovered),"clean replay after SDK faults")
  const final=JSON.parse(actor.ledger()).play
  const probe=final.sdk.members.probe.bindings.guard.state
  check(final.state.alarm===9&&probe.alarms===1&&probe.inbox===15,"resumed once-only deliveries")
  check(final.state.roll===sdk.draws.after&&probe.draw===sdk.draws.probeAfter,"resumed draws")
  const finalStreams=streams()
  check(!equal(prefixStreams,finalStreams)&&JSON.parse(actor.events(0)).length===sdk.events.after,"post-recovery events")
  const resume=committed(actor)
  actor.reset(sdk.checkpoint.seed,sdk.checkpoint.seat)
  for(const action of sdk.checkpoint.inputs)actor.command(JSON.stringify(action))
  actor.advance(16)
  check(equal(resume,committed(actor)),"fresh SDK control")
  const gameplay={build:sdk.build,digest:actor.digest(),states:sdk.digests.length,draws:sdk.draws,
    faults,prefixStreams,finalStreams,events:sdk.events,delivered:probe.inbox,alarms:probe.alarms}
  actor.free()
  const samples=[...elapsed].sort((a,b)=>a-b)
  return {...reference.summary,wasmTickSamples:elapsed,wasmP95:samples[9499],withChecksMs:durationMs,
    checkpoints:checks,workerRestoreTick:worker.lastValid,worker,stop:failures[0].error,failures,gameplay,
    suffixesWasm:suffixes,compared:digests.length,memory:memory.buffer.byteLength,crossOriginIsolated}
}

// Evaluate only with a verification build. Check the observed call counts,
// including warm-up, to guard against a stale or uncalibrated module.
export async function measureBoundary({verification,folder}){
  const {Game,default:initialize}=await import("./"+verification+"/player.js")
  const module=await WebAssembly.compileStreaming(fetch("./"+verification+"/player_bg.wasm"))
  await initialize({module_or_path:module})
  const world=await (await fetch("./"+folder+"/fixture.json")).text()
  const code=new Uint8Array(await (await fetch("./"+folder+"/orders.psbc")).arrayBuffer())
  const game=new Game(world,code)
  const rows=[]
  const initial=game.digest()
  for(const actors of [1,100,200,1000]){
    const repetitions=Math.ceil(1000/actors)
    for(const batched of [false,true]){
      const before=JSON.parse(game.status()).script
      const firstMs=game.rule_time(actors,batched)
      const samplesMs=Array.from({length:21},()=>game.rule_time(actors,batched))
      const after=JSON.parse(game.status()).script
      const callsPerSample=repetitions*(batched?1:actors)
      const decisionsPerSample=actors*repetitions
      if(after.calls-before.calls!==22*callsPerSample||after.requests-before.requests!==22*decisionsPerSample){
        throw Error("Wrong invocation count at "+actors+" actors, verification module may be stale")
      }
      const sorted=[...samplesMs].sort((a,b)=>a-b)
      rows.push({runner:"psychoscript-wasm",actors,batched,repetitions,callsPerSample,decisionsPerSample,
        samplesMs,firstMs,p50:sorted[10],p95:sorted[19]})
    }
  }
  if(game.digest()!==initial)throw Error("Timing workload changed the scene")
  game.free()
  return rows
}
