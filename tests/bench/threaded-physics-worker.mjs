// The browser's side of threaded-physics.mjs: this worker is the player's own thread, which draws.
import * as p from './player.js'
import {jointedCrowd} from './jointed-crowd.mjs'

const RUN = {1:'pe_cpu_run', 2:'pe_prepare_run', 4:'pe_discard_run', 5:'pe_crew_run'}
const CREWED = 37, HELPERS = 1, READ = 8, WRITE = 9, RETIRING = 71, CREW = 193

self.onmessage = async ({data}) => {
  try {
    if (data.busy) for (;;) Math.sqrt(performance.now())
    if (data.thread) {
      p.initSync(data)
      p[RUN[data.thread.role]]()
    } else self.postMessage(await measure(data.plan))
  } catch (e) {
    self.postMessage({error:e.message + '\n' + e.stack})
  }
}

async function measure({people, route, turns, ticks, threads, draw, busy}) {
  for (let i = 0; i < busy; i++) new Worker('./worker.mjs', {type:'module'}).postMessage({busy:true})
  const module = await WebAssembly.compileStreaming(fetch('player_bg.wasm'))
  const {memory, exports:e} = p.initSync({module})
  const cpu = new Int32Array(memory.buffer, e.pe_thread_control(), 224)
  const most = Math.max(...threads)
  const roles = [1, 2, 2, 2, 2, 4, ...Array(most - 1).fill(5)]
  for (const role of roles) {
    const worker = new Worker('./worker.mjs', {type:'module'})
    worker.onmessage = message => self.postMessage(message.data)
    worker.postMessage({module, memory, thread:p.pe_thread_stack(role)})
  }
  const until = async done => {
    const end = performance.now() + 20000
    while (!done()) {
      if (performance.now() > end) throw Error('timed out ' + [...cpu])
      await new Promise(ok => setTimeout(ok, 2))
    }
  }
  await until(() => p.pe_cpu_async() && Atomics.load(cpu, HELPERS) === 4 && Atomics.load(cpu, RETIRING) && (most === 1 || Atomics.load(cpu, CREW) === most - 1))
  const text = route ? await (await fetch('world.json')).text() : JSON.stringify(jointedCrowd(people))
  const code = new Uint8Array(route ? await (await fetch('orders.venom')).arrayBuffer() : 0)
  const world = JSON.parse(text)
  const rows = threads.map(n => ({threads:n, tick:[], physics:[], rest:[], draw:[], crewed:0, game:new p.Game(text, code), pending:new p.PendingTick()}))
  if (route) for (const {game} of rows) {
    game.reset(route.seed, route.seat)
    for (const command of route.commands) game.command(JSON.stringify(command))
  }
  const renderer = draw ? await connect(rows[0].game) : null
  for (let turn = 0; turn < turns; turn++) {
    // Each turn begins with another thread count, so that none always follows the same one
    for (let k = 0; k < rows.length; k++) {
      const row = rows[(turn + k) % rows.length]
      // A player from before the crew has no such limit, and one thread
      p.pe_crew_limit?.(row.threads)
      const before = Atomics.load(cpu, CREWED)
      let spent = 0
      for (let at = 0; at < ticks; at += 4) {
        const began = performance.now()
        if (!row.pending.start(row.game, 4)) throw Error('the simulation did not take the ticks')
        while (Atomics.load(cpu, READ) !== Atomics.load(cpu, WRITE)) {
          if (!renderer) continue
          const first = performance.now()
          renderer.draw(row.game, {eye:[0, 9, 24], target:[0, 0, 0], fov:50, seconds:row.game.tick() / 60, alpha:1, live:true})
          row.draw.push(performance.now() - first)
          // Let the device of this thread breathe
          await new Promise(ok => setTimeout(ok))
        }
        spent += performance.now() - began
        row.pending.advance_live(row.game, 4)
      }
      // The first turn is for the compiler of the browser and for the figures to fall
      const spans = row.game.timings()
      if (turn) {
        row.tick.push(spent / ticks)
        for (let i = 0; i < spans.length; i += 7) {
          row.physics.push(spans[i + 4])
          row.rest.push(spans[i + 1] - spans[i + 4])
        }
      }
      row.crewed += Atomics.load(cpu, CREWED) - before
    }
    const digests = rows.map(row => row.game.digest())
    if (new Set(digests).size !== 1) throw Error('digests differ at tick ' + rows[0].game.tick() + ': ' + digests)
  }
  return {bodies:world.scene.entities.length - 1, digest:rows[0].game.digest(),
    rows:rows.map(({game, pending, ...row}) => row)}
}

async function connect(game) {
  const base = new Uint8Array(20)
  new DataView(base.buffer).setUint32(0, 0x41525431, true)
  const manifest = {version:1, pages:[{id:0, name:'foundation', digest:p.blake3Hex(base), vertexCount:0, indexCount:0,
    visualVertices:0, visualIndices:0, visualBlocks:0, clusterCount:0, bytes:base.length, sphere:[0, 0, 0, 1],
    priority:0, parts:[]}], materials:[], proxies:[], lights:[], labels:{}}
  return p.Renderer.connect(new OffscreenCanvas(1280, 720), game, JSON.stringify(manifest), base, true, 1280, 720, 1, false)
}
