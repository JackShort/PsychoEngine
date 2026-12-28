// Instantiate the real export. No replacement decoder, scheduler or DSP.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve, join } from 'node:path'
import { pathToFileURL, fileURLToPath } from 'node:url'

export async function openPlayer(dir = process.env.PE_AUDIO_PLAYER || fileURLToPath(new URL('../../target/client', import.meta.url))) {
  const path = resolve(dir)
  const player = await import(pathToFileURL(join(path, 'player.js')))
  const module = new WebAssembly.Module(readFileSync(join(path, 'player_bg.wasm')))
  player.initSync({ module })
  assert.equal(typeof player.SoundPlayer, 'function', 'The compiled export must include the sound player')
  return player
}

export function send(device, message) {
  const reply = device.control(JSON.stringify(message))
  return reply ? JSON.parse(reply) : {}
}
export function play(device, tick=0) {
  const opened = JSON.parse(device.begin())
  send(device, {op:'scene', phase:'playing', tick})
  return opened
}
export function capture(device, frames, packet=512) {
  const result = new Float32Array(frames * 2)
  for (let i=0; i<frames; i+=packet) {
    const count = Math.min(frames-i, packet)
    const pcm = device.render(count)
    assert.equal(pcm.length, count*2)
    result.set(pcm, i*2)
  }
  assert.ok(result.every(Number.isFinite))
  return result
}

export function power(pcm, channel, first=0) {
  let energy = 0
  for(let i=2*first+channel; i<pcm.length; i+=2) energy += pcm[i]*pcm[i]
  return energy
}
