import assert from 'node:assert/strict'
import test from 'node:test'
import {once} from 'node:events'
import {spawn} from 'node:child_process'

const harness=new URL('../runtime/harness.mjs',import.meta.url).href
const start=(code,stdio=['ignore','pipe','inherit'])=>
  spawn(process.execPath,['--input-type=module','--eval',`import {heartbeat} from '${harness}';const moved=heartbeat('load',50);${code}`],{stdio})

test('a harness tells how far it has got, and its reports keep nothing alive',async()=>{
  const child=start(`moved('route');moved();setTimeout(()=>console.log('done'),130)`)
  let text=''
  child.stdout.setEncoding('utf8').on('data',part=>text+=part)
  const [code]=await once(child,'close')
  assert.equal(code,0)
  const lines=text.trim().split('\n')
  assert.deepEqual(JSON.parse(lines[0]),{steps:2,progress:{phase:'route'}})
  assert.equal(lines.at(-1),'done')
})

test('a harness ends when nobody listens any more',async()=>{
  const child=start('setInterval(()=>{},1000)')
  child.stdout.destroy()
  const [code]=await once(child,'exit')
  assert.equal(code,1)
})
