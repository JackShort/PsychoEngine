import * as p from './player.js'
self.onmessage = async ({data}) => {
  try {
    if (data.thread) {
      p.initSync(data)
      if (data.thread.role === 1) p.pe_cpu_run()
      else if (data.thread.role === 3) p.pe_page_run()
      else if (data.thread.role === 4) p.pe_discard_run()
      else p.pe_prepare_run()
      return
    }
    const module = await WebAssembly.compileStreaming(fetch('player_bg.wasm'))
    const {memory,exports:e} = p.initSync({module})
    const cpu = new Int32Array(memory.buffer,e.pe_thread_control(),192)
    const workers = [1,2,2,3,4].map(role => {
      const w = new Worker('./worker.mjs',{type:'module'})
      w.onmessage = message => { if(message.data.error) self.postMessage(message.data) }
      w.postMessage({module,memory,thread:p.pe_thread_stack(role)})
      return w
    })
    const pause = async () => new Promise(ok=>setTimeout(ok,2))
    const deadline = performance.now()+15000
    while ((!p.pe_cpu_async() || Atomics.load(cpu,1)!==2 || !Atomics.load(cpu,65) || !Atomics.load(cpu,71)) && performance.now()<deadline) await pause()
    if (!p.pe_cpu_async() || Atomics.load(cpu,1)!==2 || !Atomics.load(cpu,65) || !Atomics.load(cpu,71)) throw Error('worker startup failed')
    const entities = [{id:'eye',name:'Eye',components:{Transform:{translation:[0,4,8]}, Camera:{target:[0,0,0],fov:50}}}]
    for (let i=0;i<1024;i++) {
      const id='lamp_'+String(i).padStart(5,'0')
      const components={Transform:{translation:[i%32,1,Math.floor(i/32)]}, Driver:{},
        Light:{color:'#ffaa55',lumens:10,radius:1}}
      if(i<768)components.Emitter={kind:'smoke',color:'#80ac33',rate:60,simulation:{space:'world',capacity:4,lifetime:.2}}
      entities.push({id,name:id,components})
    }
    const world = {game:{schema:1,id:'parallel',name:'Parallel',scene:'main',seed:3,rules:'game',
        terrain:{form:'flat',water:'dry'},environment:{},play:{state:{},controls:{move:false,actions:[]}}},
        scene:{schema:1,scene:'main',entities},assets:{},scripts:{game:''}}
    const game = new p.Game(JSON.stringify(world),new Uint8Array())
    const serial = new p.Game(JSON.stringify(world),new Uint8Array())
    const base = new Uint8Array(20)
    new DataView(base.buffer).setUint32(0,0x41525431,true)
    const m = {version:1, pages:[{id:0,name:'foundation',digest:p.blake3Hex(base),
      vertexCount:0,indexCount:0,visualVertices:0,visualIndices:0,visualBlocks:0,
      clusterCount:0,bytes:base.length,sphere:[0,0,0,1],priority:0,parts:[]}],
      materials:[],proxies:[],lights:[],labels:{}}
    const renderer = await p.Renderer.connect(new OffscreenCanvas(320,180),game,JSON.stringify(m),base,true,320,180,1,false)
    // Saturating the bounded page queue cannot drop a resident result.
    // Invalid bytes must propagate a digest error when they reach the owner.
    if (renderer.preparePage(100,base)) throw Error('unknown page was accepted')
    const bad = base.slice()
    bad[bad.length-1] = 1
    const pages = Array.from({length:24},(_,i)=>renderer.preparePage(0,i ? base : bad))
    if (pages.some(job=>!job) || renderer.preparePage(0,base)) throw Error('unbounded page queue')
    for (const item of pages.slice(1)) item.free()
    while (Atomics.load(cpu,66)!==Atomics.load(cpu,67) && performance.now()<deadline) await pause()
    let corrupt = false
    try { renderer.uploadPage(pages[0]) } catch (e) { corrupt = /digest mismatch/.test(e.message) }
    pages[0].free()
    if (!corrupt) throw Error('corrupt page was not rejected')
    const valid = renderer.preparePage(0,base)
    while (!renderer.uploadPage(valid)) {
      if (performance.now() >= deadline) throw Error('geometry decode timed out')
      await pause()
    }
    valid.free()
    const pending=new p.PendingTick()
    for (let i=0;i<12;i++) {
      pending.start(game,4)
      renderer.draw(game,{eye:[0,4,8],target:[0,0,0],fov:50,seconds:i/60,alpha:1,live:true})
      const end=performance.now()+3000
      while (Atomics.load(cpu,8)!==Atomics.load(cpu,9) && performance.now()<end) await pause()
      pending.advance_live(game,1)
      serial.advance(1)
      if(serial.digest()!==game.digest()) throw Error('simulation state changed while rendering at tick '+i)
    }
    const result={draw:cpu[4],tick:cpu[5],steps:cpu[10],pages:cpu[68],discard:cpu[74],digest:game.digest(),report:JSON.parse(renderer.report()).frame}
    pending.stop()
    Atomics.store(cpu,2,1)
    for(const word of [0,6,64,70]) { Atomics.add(cpu,word,1);Atomics.notify(cpu,word) }
    self.postMessage(result)
  } catch(e) {
    self.postMessage({error:e.message,stack:e.stack})
  }
}
