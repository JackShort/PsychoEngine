// Takes the graphics away from an exported game while it runs, and expects it
// back without help: one recovery, the same game, and a picture that is
// really on the screen. The page of the export and an embedded player both go
// through it. Then the graphics worker fails and hangs. The limit for a hang is
// a minute.
// Usage: node tests/e2e/graphics-loss.mjs EXPORT
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {join} from 'node:path'
import {serve, openGPU} from '../runtime/harness.mjs'

const root = process.argv[2]
const app = JSON.parse(await readFile(join(root, 'manifest.json'), 'utf8')).files['runtime.mjs'].path.replace('runtime.mjs', '')
const server = await serve(root)
const browser = await openGPU()
const control = await browser.newBrowserCDPSession()

// What the game's worker says is counted and kept. `old` is a host that has
// no other canvas to give.
const listen = old => {
  if (location.protocol === 'about:') return
  window.heard = []
  window.pictures = 0
  const Own = Worker
  window.Worker = class extends Own {
    constructor(url, options) {
      super(url, options)
      if (!String(url).endsWith('/runtime.mjs')) return
      this.addEventListener('message', ({data}) => {
        if (data.type === 'frame') pictures++
        if (['recovering', 'canvas', 'recovered', 'error'].includes(data.type)) heard.push([data.type, data.reason ?? data.message ?? ''])
      })
      const post = this.postMessage
      this.postMessage = (data, ...rest) => {
        if (old) delete data.renews
        return post.call(this, data, ...rest)
      }
    }
  }
}
const embedded = `<!doctype html><link rel="icon" href="data:,"><style>body{margin:0}#game{width:640px;height:360px}</style>
<div id="game"></div><script type="module">
import {mount} from './${app}embed.mjs'
window.player = mount(document.getElementById('game'), {url: './'})
player.ready.catch(() => {})
</script>`

async function open(host, old = false) {
  const page = await browser.newPage({viewport: {width: 640, height: 360}, serviceWorkers: 'block'})
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  await page.addInitScript(listen, old)
  await page.route('**/embedded.html', route => route.fulfill({contentType: 'text/html', body: embedded, headers: {
    'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp'}}))
  await page.goto(server.url + (host === 'embedded' ? 'embedded.html' : ''))
  const heard = () => page.evaluate(() => window.heard)
  const until = (what, limit = 60000) => page.waitForFunction(what, null, {timeout: limit, polling: 100})
  // The shades that the canvases show. One that is dead shows a single one.
  const shades = async () => {
    const png = await page.screenshot({timeout: 20000, style: 'body *{visibility:hidden!important}canvas{visibility:visible!important}'})
    return page.evaluate(async png => {
      const picture = await createImageBitmap(await (await fetch('data:image/png;base64,' + png)).blob())
      const context = new OffscreenCanvas(picture.width, picture.height).getContext('2d')
      context.drawImage(picture, 0, 0)
      return new Set(new Uint32Array(context.getImageData(0, 0, picture.width, picture.height).data.buffer)).size
    }, png.toString('base64'))
  }
  const playing = async () => {
    await page.evaluate(() => { window.pictures = 0 })
    await until(() => pictures > 5)
    assert.ok(await shades() > 100, 'the picture is on the screen')
    assert.deepEqual(errors, [])
  }
  await until(() => window.pictures > 5, 240000)
  await playing()
  const device = page.workers().find(worker => worker.url().endsWith('?gpu'))
  const leave = async () => {
    await page.goto('about:blank')
    for (let i = 0; page.workers().length && i < 50; i++) await new Promise(resolve => setTimeout(resolve, 100))
    assert.equal(page.workers().length, 0, 'every worker ends with the page')
    await page.close()
  }
  return {page, device, heard, until, playing, leave}
}

const faults = {
  crash: () => control.send('Browser.crashGpuProcess').catch(() => {}),
  error: device => device.evaluate(() => { setTimeout(() => { throw Error('planned') }) }),
  hang: device => { device.evaluate(() => { for (;;); }).catch(() => {}) },
}
const reasons = {
  crash: /^device_lost: /,
  error: /^device_lost: The graphics worker failed\. .*planned/,
  hang: /^device_lost: The graphics worker stopped responding\./,
}

async function recovers(host, fault) {
  const game = await open(host)
  await faults[fault](game.device)
  await game.until(() => heard.some(([type]) => type === 'recovered' || type === 'error'), 180000)
  await game.playing()
  // A second recovery for the same loss would follow at once.
  await game.page.waitForTimeout(3000)
  const heard = await game.heard()
  assert.deepEqual(heard.map(([type]) => type), ['recovering', 'canvas', 'recovered'])
  assert.match(heard[0][1], reasons[fault])
  if (host === 'embedded') {
    // This gives the device up on purpose.
    const quality = await game.page.evaluate(() => player.setQuality(player.quality === 'compact' ? 'standard' : 'compact'))
    await game.playing()
    assert.deepEqual((await game.heard()).slice(3).map(([type]) => type), ['recovered'], `the change to ${quality}`)
  }
  await game.leave()
  console.log(host, fault, 'recovered:', heard[0][1])
}

const watch = setTimeout(() => browser.close(), 15 * 60000)
try {
  for (const host of ['page', 'embedded']) await recovers(host, 'crash')
  const game = await open('embedded', true)
  if (game.device) {
    // A host that has no other canvas to give is told why the game ended.
    await faults.hang(game.device)
    await game.until(() => heard.some(([type]) => type === 'error'), 180000)
    const heard = await game.heard()
    assert.deepEqual(heard.map(([type]) => type), ['recovering', 'error'])
    assert.match(heard[1][1], /graphics worker had to be stopped/)
    console.log('embedded hang without another canvas:', heard[1][1])
  }
  await game.leave()
  if (game.device) {
    await recovers('embedded', 'error')
    await recovers('page', 'hang')
  }
} finally {
  clearTimeout(watch)
  await browser.close()
  await server.close()
}
