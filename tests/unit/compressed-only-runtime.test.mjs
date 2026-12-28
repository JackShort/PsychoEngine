// Verify compressed-only (.br only) assets load through runtime.mjs even when
// a CDN like Cloudflare Workers responds with Content-Encoding: br on world.json.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import {brotliCompressSync, constants} from 'node:zlib'
import {unpack} from '../../web/transfer.mjs'

const sha = bytes => createHash('sha256').update(bytes).digest('hex')

function encodeStandalone(plain) {
  return brotliCompressSync(plain, {
    params: {
      [constants.BROTLI_PARAM_QUALITY]: 8,
      [constants.BROTLI_PARAM_LGWIN]: 22,
    },
  })
}

function loadRuntimeHelpers(baseUrl, manifest, fetchImpl) {
  const runtimeSource = fs.readFileSync(path.resolve('web/runtime.mjs'), 'utf8')
  const startIdx = runtimeSource.indexOf('let explicitTransfer')
  const endIdx = runtimeSource.indexOf('function nextGeneration()')
  assert.ok(startIdx > 0 && endIdx > startIdx, 'expected transfer/asset block in web/runtime.mjs')
  const snippet = runtimeSource
    .slice(startIdx, endIdx)
    .replaceAll('import.meta.url', JSON.stringify(baseUrl + 'runtime.mjs'))
    .replaceAll('self.location.origin', JSON.stringify(new URL(baseUrl).origin))
    .replaceAll(
      "import('./transfer.mjs')",
      `import(${JSON.stringify(new URL('../../target/client/transfer.mjs', import.meta.url).href)})`
    )
  const factory = new Function(
    'manifest',
    'performance',
    'fetch',
    `${snippet}\nreturn { transferFor, asset, setExplicit(v){ explicitTransfer = v } }`
  )
  return factory(manifest, {getEntriesByName: () => []}, fetchImpl)
}

test('runtime loads compressed-only .br asset even when world.json uses Content-Encoding: br', async () => {
  const plain = Buffer.alloc(96 * 1024)
  for (let i = 0; i < plain.length; ++i) plain[i] = ((i * 7) + (i >> 5)) % 47
  const packed = encodeStandalone(plain)
  assert.ok(packed.length < plain.length)
  assert.ok(plain.equals(unpack(new Uint8Array(packed), plain.length)))

  const worldJson = Buffer.from(JSON.stringify({game: {}, scene: {entities: []}}))
  const worldBr = encodeStandalone(worldJson)
  const transferJs = fs.readFileSync(path.resolve('target/client/transfer.mjs'))

  const manifest = {
    files: {
      'transfer.mjs': {path: 'transfer.mjs', bytes: transferJs.length, sha256: sha(transferJs), startup: true},
      'world.json': {
        path: 'world.json', bytes: worldJson.length, sha256: sha(worldJson), startup: true,
        brotli: {bytes: worldBr.length, sha256: sha(worldBr)},
      },
      'scenery/bunker.mesh': {
        path: 'scenery/bunker.mesh',
        bytes: plain.length,
        transfer: packed.length,
        sha256: sha(plain),
        startup: false,
        brotli: {bytes: packed.length, sha256: sha(packed), direct: 1, only: 1},
      },
    },
  }

  const baseUrl = 'https://psychoengine.ai/app-0123456789abcdef0123/'
  const seen = []
  let tamper = false
  const fakeFetch = async (input) => {
    const url = typeof input === 'string' ? input : input.href
    const pathname = new URL(url).pathname
    seen.push(pathname)
    if (pathname.endsWith('/world.json')) {
      return new Response(worldJson, {
        status: 200,
        headers: {'Content-Type': 'application/json', 'Content-Encoding': 'br'},
      })
    }
    if (pathname.endsWith('/scenery/bunker.mesh.br')) {
      const body = tamper ? Buffer.concat([Buffer.of(packed[0] ^ 1), packed.subarray(1)]) : packed
      return new Response(body, {
        status: 200,
        headers: {'Content-Type': 'application/octet-stream'},
      })
    }
    return new Response('Not found', {status: 404})
  }

  const rt = loadRuntimeHelpers(baseUrl, manifest, fakeFetch)
  const worldRes = await fakeFetch(baseUrl + 'world.json')
  assert.equal(worldRes.headers.get('Content-Encoding'), 'br')
  // On Cloudflare, transferFor returns undefined because world.json arrived with Content-Encoding: br.
  const detected = rt.transferFor(worldRes)
  assert.equal(detected, undefined)
  rt.setExplicit(detected)

  // Compressed-only deferred mesh still loads via .br and decodes byte-for-byte.
  const decoded = await rt.asset('scenery/bunker.mesh')
  assert.equal(decoded.byteLength, plain.length)
  assert.ok(Buffer.from(decoded).equals(plain))
  assert.ok(seen.some(p => p.endsWith('/scenery/bunker.mesh.br')))
  assert.ok(!seen.some(p => p.endsWith('/scenery/bunker.mesh')), 'must not request absent uncompressed file')

  // Tampered .br bytes must fail digest verification without falling back to the absent raw URL.
  tamper = true
  seen.length = 0
  await assert.rejects(() => rt.asset('scenery/bunker.mesh'), /Content has changed/)
  assert.ok(seen.every(p => p.endsWith('/scenery/bunker.mesh.br')))
})

// A model's file goes straight to its place among the others. Not every browser has streams that
// fill the room they are given, so the ordinary ones have to do the same.
test('a file is read into the room that it is given', async () => {
  const plain = new Uint8Array(700_000).map((_, i) => (i * 31 + (i >> 9)) & 255)
  const file = {path: 'scenery/part.mesh', bytes: plain.length, transfer: plain.length, sha256: sha(plain), startup: true}
  const manifest = {files: {'scenery/part.mesh': file}}
  const steps = bytes => new ReadableStream({start(c) {
    for (let at = 0; at < bytes.length; at += 90_001) c.enqueue(bytes.slice(at, at + 90_001))
    c.close()
  }})
  for (const body of [bytes => bytes, steps]) {
    let sent = plain
    const rt = loadRuntimeHelpers('https://psychoengine.ai/app-0123456789abcdef0123/', manifest, async () => new Response(body(sent)))
    const read = into => rt.asset('scenery/part.mesh', false, undefined, null, undefined, into)
    const whole = new Uint8Array(plain.length + 20).fill(7), place = whole.subarray(10, 10 + plain.length)
    assert.equal(await read(place), place)
    assert.ok(Buffer.from(place).equals(plain))
    assert.ok([...whole.subarray(0, 10), ...whole.subarray(-10)].every(v => v === 7), 'nothing beside it is touched')
    for (const [wrong, message] of [[plain.slice(0, -1), /Incomplete/], [new Uint8Array([...plain, 1]), /Oversized/], [plain.slice().fill(3, 9, 12), /Content has changed/]]) {
      sent = wrong
      await assert.rejects(() => read(new Uint8Array(plain.length)), message)
    }
  }
})

test('a dictionary-encoded interface loads once and verifies both identities', async () => {
  const root = 'https://psychoengine.ai/app-0123456789abcdef0123/'
  const plain = Buffer.from('compression algorithm transformation structured dictionary')
  const encoded = Buffer.from('GzkA4KVAyPoQYISBRqpML78UaSyDcpEB', 'base64')
  const wire = {bytes: encoded.length, sha256: sha(encoded), direct: 1}
  const ui = {bytes: plain.length, sha256: sha(plain), startup: true, brotli: wire}
  const manifest = {files: {
    'transfer.mjs': {}, 'world.json': {brotli: {}}, 'interface.pui': ui
  }}
  const seen = []
  const rt = loadRuntimeHelpers(root, manifest, async url => {
    const name = new URL(url).pathname.split('/').at(-1)
    seen.push(name)
    assert.equal(name, 'interface.pui.br')
    return new Response(encoded)
  })
  rt.setExplicit(rt.transferFor(new Response('world')))
  for (const only of [0, 1]) {
    wire.only = only
    seen.length = 0
    assert.ok(plain.equals(await rt.asset('interface.pui')))
    assert.deepEqual(seen, ['interface.pui.br'])
  }
  wire.sha256 = sha(plain)
  await assert.rejects(rt.asset('interface.pui'), /Content has changed • interface\.pui\.br$/)
  wire.sha256 = sha(encoded)
  ui.sha256 = sha(encoded)
  await assert.rejects(rt.asset('interface.pui'), /Content has changed • interface\.pui$/)
})
