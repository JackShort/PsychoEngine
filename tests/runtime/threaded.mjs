// The threaded browser player (PE_WEB_THREADS=1 scripts/wasm.sh web) in Node, with its real workers.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
import {Worker, isMainThread, workerData} from 'node:worker_threads'
import {setTimeout as delay} from 'node:timers/promises'

// Words of the shared control block
export const WORDS = {helpers:1, closing:2, drawn:4, lent:5, read:8, write:9, ticks:10, crewed:37, retiring:71, retired:74, crew:193}
const PULSES = [0, 6, 70, 192]
const RUN = {1:'pe_cpu_run', 2:'pe_prepare_run', 3:'pe_page_run', 4:'pe_discard_run', 5:'pe_crew_run'}

async function open(root, module, memory, thread) {
  const player = await import(pathToFileURL(resolve(root, 'player.js')))
  module ??= new WebAssembly.Module(readFileSync(resolve(root, 'player_bg.wasm')))
  const instance = player.initSync({module, memory, thread})
  return {player, module, memory:instance.memory, e:instance.exports,
    cpu:new Int32Array(instance.memory.buffer, instance.exports.pe_thread_control(), 224)}
}

/** Starts the player in `root` with the simulation, two helpers for draws, one that retires snapshots
 * and a crew of `crew` for the simulation. Call `close` at the end. */
export async function startThreaded(root, {crew = 0} = {}) {
  const {player, module, memory, e, cpu} = await open(root)
  assert.deepEqual(WebAssembly.Module.imports(module), [{module:'env', name:'memory', kind:'memory'}])
  const workers = [1, 2, 2, 4, ...Array(crew).fill(5)].map(role => new Worker(new URL(import.meta.url), {
    workerData:{threaded:{root, module, memory, thread:player.pe_thread_stack(role)}},
  }))
  const exited = workers.map(worker => new Promise((accept, reject) => {
    worker.on('error', reject)
    worker.on('exit', code => code ? reject(new Error('worker exited ' + code)) : accept())
  }))
  // A worker that fails is told by whoever waits for it
  for (const end of exited) end.catch(() => {})
  const word = name => Atomics.load(cpu, WORDS[name])
  async function until(done, label) {
    const end = performance.now() + 30000
    while (!done()) {
      if (performance.now() > end) throw new Error('timed out waiting for ' + label + ' ' + [...cpu])
      await delay(2)
    }
  }
  async function close() {
    Atomics.store(cpu, WORDS.closing, 1)
    for (const at of PULSES) { Atomics.add(cpu, at, 1); Atomics.notify(cpu, at) }
    await Promise.all(exited)
    assert.deepEqual([word('helpers'), word('crew'), player.pe_cpu_async()], [0, 0, false])
  }
  await until(() => player.pe_cpu_async() && word('helpers') === 2 && word('retiring') && word('crew') === crew, 'worker registration')
  return {player, e, cpu, word, until, close}
}

if (!isMainThread && workerData?.threaded) {
  const {root, module, memory, thread} = workerData.threaded
  const {player} = await open(root, module, memory, thread)
  player[RUN[thread.role]]()
}
