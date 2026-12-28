// A move within a streamed world retains the loaded atlas. A newly loaded
// game with the same level name must still reject the old prepared move.
// Use the app directory exported by levels_stream.py as --content.
import {fixture} from '../runtime/harness.mjs'
import assert from 'node:assert/strict'

const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const {root='target', client='client', content='streamed'}=opts
await fixture(async page => {
  const result = await page.evaluate(async client => {
    const url = new URL('./'+client+'/player.js',location.href).href
    const p = await import(url)
    const state = JSON.parse(g.levelStatus())
    if (!state?.id || !world.game.play?.levels?.cells?.stream) throw Error('expected a streamed world')
    const page = meta.pages.find(item=>item.id>0)
    if (!page) throw Error('expected at least one authored model page')
    const raw = await fetchItem('scenery/'+page.name+'.mesh')
    const wait = async callback => {
      const end = performance.now()+15000
      while (!callback()) {
        if (performance.now()>=end) throw Error('timed out waiting for page worker')
        await new Promise(resolve=>setTimeout(resolve,2))
      }
    }
    let decoded = 0
    if (p.pe_page_run) {
      const code = 'import {initSync,pe_page_run} from '+JSON.stringify(url)+';self.onmessage=({data})=>{initSync(data);pe_page_run()}'
      const src = URL.createObjectURL(new Blob([code],{type:'text/javascript'}))
      const worker = new Worker(src,{type:'module'})
      const {memory,exports:e,module} = wasm
      const cpu = new Int32Array(memory.buffer,e.pe_thread_control(),192)
      worker.postMessage({memory,module,thread:p.pe_thread_stack(3)})
      try {
        await wait(()=>Atomics.load(cpu,65)===1)
        const job = r.preparePage(page.id,raw)
        if (!job) throw Error('page request was not accepted')
        try { await wait(()=>r.uploadPage(job)) }
        finally { job.free() }
        await wait(()=>Atomics.load(cpu,68)===1)
        decoded = Atomics.load(cpu,68)
      } finally {
        Atomics.store(cpu,2,1)
        Atomics.add(cpu,64,1)
        Atomics.notify(cpu,64)
        await wait(()=>Atomics.load(cpu,65)===0)
        worker.terminate()
        URL.revokeObjectURL(src)
      }
    } else r.page(page.id,raw)
    const camera = world.scene.entities.find(e=>e.components.Camera)
    const frame = {eye:camera.components.Transform.translation,target:camera.components.Camera.target,
      fov:camera.components.Camera.fov,cut:true,alpha:1,seconds:0,live:true}
    await draw(frame,2)
    const generation = r.cellGeneration
    const copy = g.navigationCopy()
    const staged = await r.prepareLevel(g,state.id)
    if (!r.commitLevel(copy,staged)) throw Error('same-world move was not committed')
    if (r.cellGeneration!==generation) throw Error('same-world move invalidated the atlas')
    if (!r.draw(copy,JSON.stringify(frame))) throw Error('relocated world did not render')
    const stale = await r.prepareLevel(copy,state.id)
    const other = new p.Game(JSON.stringify(world),await fetchItem('orders.venom'))
    let rejected = false
    try { r.commitLevel(other,stale) }
    catch (e) { rejected = /staged level no longer matches/.test(e.message) }
    if (!r.draw(copy,JSON.stringify(frame))) throw Error('refused move damaged the active world')
    const retained = copy.digest()===g.digest()
    other.free()
    copy.free()
    return {generation,retained,rejected,decoded,threaded:!!p.pe_page_run}
  },client)
  console.log(result)
  assert.equal(result.rejected,true)
  assert.equal(result.retained,true)
  if (result.threaded) assert.equal(result.decoded,1)
},{root,client,content,compact:true,width:512,height:256})
