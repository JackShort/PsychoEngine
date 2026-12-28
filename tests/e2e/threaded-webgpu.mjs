// Run against the production PE_WEB_THREADS=1 player using the browser test harness.
import {serve,openGPU} from '../runtime/harness.mjs'
import assert from 'node:assert/strict'
import {copyFile,mkdtemp,rm,writeFile} from 'node:fs/promises'
import {join,resolve} from 'node:path'
import {tmpdir} from 'node:os'

const client = resolve(process.argv[2] || 'target/client-threaded')
const dir = await mkdtemp(join(tmpdir(), 'pe-threaded-webgpu-'))
let host, browser
try {
  for (const file of ['player.js', 'player_bg.wasm']) await copyFile(join(client,file), join(dir,file))
  await copyFile(new URL('./threaded-worker.mjs', import.meta.url), join(dir, 'worker.mjs'))
  await writeFile(join(dir,'index.html'), '<!doctype html><link rel="icon" href="data:,">')
  host = await serve(dir)
  browser = await openGPU()
  const page = await browser.newPage()
  const errors = []
  page.on('console', event => { if (event.type()==='error') errors.push(event.text().slice(0,320)) })
  page.on('pageerror', error => errors.push(error.message))
  await page.goto(host.url)
  const result = await page.evaluate(() => new Promise((accept,refuse) => {
    if (!window.crossOriginIsolated) return refuse(Error('no worker isolation'))
    const worker = new Worker('./worker.mjs',{type:'module'})
    worker.onmessage = ({data}) => accept(data)
    worker.onerror = e => refuse(Error(e.message))
    worker.postMessage({})
    setTimeout(() => refuse(Error('worker timeout')),65000)
  }))
  console.log(result, errors.slice(0,4))
  assert.ifError(result.error)
  assert.ok(result.tick>0 && result.draw>0 && result.steps>=12)
  assert.ok(result.pages >= 25 && result.discard > 0)
  assert.equal(errors.length,0)
} finally {
  await browser?.close()
  await host?.close()
  await rm(dir,{recursive:true,force:true})
}
