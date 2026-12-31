// A program that stopped on an error of its own refuses every further call. The player must
// still tell the page why, and must not start the graphics again.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'

function player(program, policy) {
  const source = fs.readFileSync(path.resolve('web/runtime.mjs'), 'utf8')
  const body = source.slice(source.indexOf('async function recover('), source.indexOf('let work=Promise.resolve()'))
  assert.ok(body.includes('function fatal('), 'expected recover and fatal in web/runtime.mjs')
  const sent = []
  const recover = new Function('g', 'GpuPolicy', 'send', 'sent', `
    let suspended=false,recoveryCount=0,lastLoss=-Infinity,adapterSeen=false
    const renderer=null,graphics=null,opened=true,quality='medium'
    const message=e=>String(e?.message||e),secondFailure=message
    const saveOpening={leave(){}}
    const pause=async()=>{},progress=()=>{}
    const connect=async()=>{sent.push(['connect'])}
    const checkpoint=id=>{send('snapshot',{id,tick:g.tick()})}
    ${body}
    return recover`)(program, policy, (kind, data) => sent.push([kind, data]), sent)
  return {sent, recover}
}

test('the page hears why a program stopped, though it answers nothing more', async () => {
  const stopped = () => { throw new WebAssembly.RuntimeError('unreachable') }
  const {sent, recover} = player({tick: stopped}, {recover: stopped})
  await recover(new Error('Venom Wasm trap: index 7 is out of bounds'), {op: 'frame'})
  assert.deepEqual(sent, [['error', {reason: 'Venom Wasm trap: index 7 is out of bounds', tick: 0}]])
})

test('a living program is still saved and starts its graphics again', async () => {
  const living = {tick: () => 42}
  const lost = player(living, {recover: () => 2})
  await lost.recover(new Error('device_lost'), {op: 'frame'})
  assert.deepEqual(lost.sent.map(([kind]) => kind), ['snapshot', 'recovering', 'connect', 'recovered'])
  const other = player(living, {recover: () => 0})
  await other.recover(new Error('bad scene'), {op: 'frame'})
  assert.deepEqual(other.sent, [['snapshot', {id: 'recovery', tick: 42}], ['error', {reason: 'bad scene', tick: 42}]])
})
