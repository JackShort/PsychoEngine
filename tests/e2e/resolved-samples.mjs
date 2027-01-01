// Compare sparse reads to independently mapped RGBA16F history, including
// off-axis ray length, ordering and the bytes actually requested from WebGPU.
import assert from 'node:assert/strict'
import {authored,fixture} from '../runtime/harness.mjs'

const opts = Object.fromEntries(process.argv.slice(2).map(arg => arg.replace(/^--/, '').split('=')))
if ('compact' in opts) opts.compact = opts.compact === 'true'
if ('scale' in opts) opts.scale = Number(opts.scale)
const width = 320, height = 192
await fixture(async (page, errors) => {
  const result = await page.evaluate(async ({width, height}) => {
    const check = (ok, message) => { if (!ok) throw new Error(message) }
    const sample = points => r.resolvedSamples(JSON.stringify(points))
    const invalid = async points => {
      try { await sample(points) } catch { return }
      throw Error('unexpected sample success for '+JSON.stringify(points).slice(0,120))
    }
    await invalid([[0.5,0.5]])
    for (const p of meta.pages.slice(1)) await load(p.id)
    const camera = {eye:[0,2.4,5.5], target:[0,.5,-.5], fov:50, alpha:1,
      seconds:g.tick()/60, cut:true, clearGi:true, jitter:false}
    const paint = overrides => check(r.draw(g, JSON.stringify({...camera, ...overrides})), 'missing frame')
    paint({debug:4})
    await invalid([[0.5,0.5]])
    paint({debug:0})
    const digest = g.digest()
    for (const bad of [[], [[0,1.001]], [[-.0001,0]], [0,1], [[1]], [[1,0,1]],
      [[null,0]], [[false,1]], [['0',1]], Array.from({length:129},()=>[1,1])]) await invalid(bad)

    const points = [[1,1],[0,0],[.5,.5],[.25,.75],[.25,.75],[1,0],[0,1],[.499999999,.5]]
    for (let i = points.length; i < 128; i++) points.push([(37*i%131)/131,(17*i%127)/127])
    const rgb = await r.resolvedPixels(0,0,width,height)
    const copies = [], mapped = []
    const devices = new WeakMap()
    const encode = GPUDevice.prototype.createCommandEncoder
    const copy = GPUCommandEncoder.prototype.copyTextureToBuffer
    const map = GPUBuffer.prototype.mapAsync
    GPUDevice.prototype.createCommandEncoder = function(...args) {
      const encoder = encode.apply(this,args)
      devices.set(encoder,this)
      return encoder
    }
    GPUCommandEncoder.prototype.copyTextureToBuffer = function(src,dst,size) {
      copies.push({src,dst,size,device:devices.get(this)})
      return copy.call(this,src,dst,size)
    }
    GPUBuffer.prototype.mapAsync = function(mode,offset=0,size=this.size-offset) {
      if (mode === GPUMapMode.READ) mapped.push(size)
      return map.call(this,mode,offset,size)
    }
    let report
    try {
      report = JSON.parse(await sample(points))
    } finally {
      GPUDevice.prototype.createCommandEncoder = encode
      GPUCommandEncoder.prototype.copyTextureToBuffer = copy
      GPUBuffer.prototype.mapAsync = map
    }
    check(copies.length === points.length, 'unexpected texture copy count '+copies.length)
    check(mapped.length === 1 && mapped[0] === 8*points.length && report.readBytes === mapped[0],
      'wrong transfer size '+JSON.stringify({mapped,read:report.readBytes}))
    const {src:{texture},device} = copies[0]
    check(texture.format === 'rgba16float' && texture.width === width && texture.height === height, 'wrong history image')
    check(report.samples.length === points.length && report.width === width && report.height === height, 'sample dimensions')
    check(Math.abs(report.fov-camera.fov) < .0001 && report.exposure > 0 && report.grade && 'optics' in report, 'lost camera metadata')
    // This full transfer is the independent reference only. It is outside
    // the instrumented production call and is never used to supply its input.
    const pitch = Math.ceil(width*8/256)*256
    const read = device.createBuffer({size:pitch*height, usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ})
    const e = device.createCommandEncoder()
    e.copyTextureToBuffer({texture},{buffer:read,bytesPerRow:pitch},{width,height})
    device.queue.submit([e.finish()])
    await read.mapAsync(GPUMapMode.READ)
    const pixels = new DataView(read.getMappedRange())
    const tangent = Math.tan(camera.fov*Math.PI/360)
    let surfaces = 0, largestError = 0
    for (let i = 0; i < points.length; i++) {
      const {src,dst,size} = copies[i], row = report.samples[i]
      const x = Math.min(width-1,Math.floor(points[i][0]*width))
      const y = Math.min(height-1,Math.floor(points[i][1]*height))
      const u = (x+.5)/width, v = (y+.5)/height
      check(src.texture === texture && (src.origin?.x??src.origin?.[0]??0) === x &&
        (src.origin?.y??src.origin?.[1]??0) === y && (size.width??size[0]) === 1 && (size.height??size[1]) === 1 &&
        (dst.offset??0) === i*8 && dst.buffer === copies[0].dst.buffer, 'not a packed one-texel copy at '+i)
      check(Math.abs(row.uv[0]-u) < 1e-6 && Math.abs(row.uv[1]-v) < 1e-6, 'wrong UV at '+i)
      const rgba = [0,2,4,6].map(offset=>pixels.getFloat16(y*pitch+x*8+offset,true))
      for (let j=0; j<3; j++) {
        check(Math.fround(row.rgb[j]) === rgba[j] && rgba[j] === rgb[(y*width+x)*3+j], 'RGB mismatch at '+i)
      }
      const expected = rgba[3]/Math.hypot(1,(2*u-1)*tangent*width/height,(2*v-1)*tangent)
      const error = Math.abs(expected-row.depthMeters)/Math.max(1,Math.abs(expected))
      largestError = Math.max(error,largestError)
      check(error < 1e-6, 'off-axis depth mismatch '+JSON.stringify({i,expected,row}))
      if (expected > 0 && expected < 100) surfaces++
    }
    read.unmap()
    read.destroy()
    check(surfaces > 0, 'no visible surface depth')
    const a = sample(points.slice(0,1)), b = sample(points.slice(1,4))
    paint({fov:60})
    const c = JSON.parse(await sample([[.5,.5]]))
    const two = JSON.parse(await b), one = JSON.parse(await a)
    check(one.gpuFrame === report.gpuFrame && two.gpuFrame === report.gpuFrame && c.gpuFrame === report.gpuFrame+1,
      'sample request observed another frame')
    check(one.readBytes === 8 && two.readBytes === 24 && one.fov === report.fov && Math.abs(c.fov-60)<.0001,
      'sample request observed another lens')
    check(JSON.stringify([...one.samples,...two.samples]) === JSON.stringify(report.samples.slice(0,4)), 'overlapping samples changed')
    check(g.digest() === digest, 'sample request advanced the game')
    return {surfaces,largestError,copies:copies.length,readBytes:mapped[0],frame:report.gpuFrame}
  }, {width,height})
  assert.deepEqual(errors, [])
  console.log('Resolved scene samples passed', result)
}, {...authored('bench-courtyard'), ...opts, width, height})
