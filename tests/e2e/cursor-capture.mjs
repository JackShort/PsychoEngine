// Exercise a sealed UI, its worker and real pointer lock through Chromium.
import assert from 'node:assert/strict'
import { serve, openGPU, observe } from '../runtime/harness.mjs'

const server = await serve(process.argv[2])
const browser = await openGPU()
const right = { button: 'right' }

async function scenario(mode, operation, shift = 'ShiftLeft') {
  const context = await browser.newContext({ viewport: { width: 720, height: 400 } })
  const page = await context.newPage()
  const errors = observe(page)
  let read
  try {
    await page.goto(server.url, { waitUntil: 'load' })
    await page.waitForFunction(() => ['menu', 'failure'].includes(document.body.dataset.phase), null, { timeout: 120000 })
    read = await page.evaluateHandle(async () => {
      const { inspect } = await import(document.querySelector('script[type=module]').src)
      return () => {
        const { phase, tick, errors, failure, input, ui } = inspect()
        return { phase, tick, errors, failure, cursor: input.cursor, values: input.levels,
                 wheel: ui.semantics.find(n => n.id === "wheel-value")?.name,
                 locked: !!document.pointerLockElement, focused: document.hasFocus(), hidden: document.hidden }
      }
    })
    const snapshot = () => read.evaluate(fn => fn())
    const wait = (test, param = 0) => page.waitForFunction(test, [read, param], { timeout: 14000, polling: 25 }).then(snapshot)
    const start = await snapshot()
    assert.equal(start.phase, 'menu', JSON.stringify(start))
    await page.waitForTimeout(800)
    await page.keyboard.press('Enter')
    const initial = await wait(([fn]) => fn().phase === 'playing' && fn().tick > 5)
    assert.equal(initial.cursor.mode, 'visible')
    assert.equal(initial.locked, false)
    await page.mouse.move({ cancel: 120, normal: 360, always: 600 }[mode], 200)
    if (operation === 'release') {
      // The camera receives down-positive pixel deltas. Dispatch one browser
      // line as well, using the desktop convention of 100 units per line.
      await page.mouse.wheel(0, 62)
      await wait(([fn]) => fn().wheel === 'Wheel 62')
      await page.locator('#world').dispatchEvent('wheel', {
        deltaMode: 1, deltaY: -1, clientX: 120, clientY: 200, bubbles: true,
      })
      await wait(([fn]) => fn().wheel === 'Wheel -100')
    }
    if (operation === 'chord') {
      await page.keyboard.down('ShiftLeft')
      await page.keyboard.down('w')
      const moving = await wait(([fn]) => fn().values.fast === 1 && fn().values.moveY === 1)
      const protocol = await context.newCDPSession(page)
      // CDP can send a real chord without waiting a frame for each button.
      // Blink issues a pointermove instead of pointerup for the right release.
      const mouse = (type, button, buttons) => protocol.send('Input.dispatchMouseEvent', {
        type, x: 120, y: 200, button, buttons, modifiers: 8, clickCount: 1,
      })
      await Promise.all([
        mouse('mousePressed', 'right', 2),
        mouse('mousePressed', 'left', 3),
        mouse('mouseReleased', 'right', 1),
      ])
      const released = await wait(([fn,t]) => fn().tick >= t + 12, moving.tick)
      await mouse('mouseReleased', 'left', 0)
      await protocol.detach()
      const clear = await wait(([fn,t]) => fn().tick >= t + 6, released.tick)
      for (const s of [released, clear]) {
        assert.equal(s.locked, false, JSON.stringify(s))
        assert.equal(s.cursor.pending, false)
        assert.equal(s.cursor.mode, 'visible')
        assert.equal(s.values.fast, 1)
        assert.equal(s.values.moveY, 1)
        assert.equal(s.phase, 'playing')
      }
      await page.keyboard.down('ShiftRight')
      await wait(([fn]) => fn().values.fast === 1 && fn().values.slow === 1)
      await page.keyboard.up('ShiftLeft')
      await wait(([fn]) => !fn().values.fast && fn().values.slow === 1 && fn().values.moveY === 1)
      await page.keyboard.up('ShiftRight')
      await page.keyboard.up('w')
      await wait(([fn]) => !fn().values.slow && !fn().values.moveY)
      assert.deepEqual(errors, [])
      console.log('chord release and both physical Shift keys passed')
      return
    }
    await page.mouse.down(right)
    const grab = await wait(([fn]) => fn().locked && fn().cursor.locked)
    assert.equal(grab.focused, true)
    assert.equal(grab.phase, 'playing')
    await page.keyboard.down(shift)
    await page.keyboard.down('w')
    await page.mouse.move(141, 207)
    const held = await wait(([fn, t]) => fn().tick >= t + 6, grab.tick)
    assert.equal(held.locked, true)
    assert.equal(held.phase, 'playing')
    console.log('grab', mode, operation, JSON.stringify(held))
    const modifier = shift === 'ShiftLeft' ? 'fast' : 'slow'
    assert.equal(held.values[modifier], 1)
    assert.equal(held.values.moveY, 1)

    if (operation === 'release') {
      await page.mouse.wheel(0, 100)
      await wait(([fn]) => fn().wheel === 'Wheel 100' && fn().cursor.locked)
      await page.mouse.up(right)
    }
    if (operation === 'external') await page.evaluate(() => document.exitPointerLock())
    if (operation === 'escape') await page.keyboard.press('Escape')
    if (operation === 'blur') {
      const protocol = await context.newCDPSession(page)
      await protocol.send('Emulation.setFocusEmulationEnabled', { enabled: false })
      await page.evaluate(() => addEventListener('blur', () => {
        document.body.dataset.observedBlur = 'true'
      }, { once: true }))
      const other = await context.newPage()
      await other.bringToFront()
      await page.waitForFunction(() => document.body.dataset.observedBlur, null, { polling: 50, timeout: 4000 })
      await page.bringToFront()
      await other.close()
      await protocol.detach()
    }
    if (operation === 'hide') {
      // Headless Chromium keeps background tabs visible. Inject only the
      // visibility transition, leaving the lock, game and input paths live.
      await page.evaluate(() => {
        Object.defineProperty(document, 'hidden', { configurable: true, value: true })
        document.dispatchEvent(new Event('visibilitychange'))
        delete document.hidden
        document.dispatchEvent(new Event('visibilitychange'))
      })
    }
    const lost = await wait(([fn]) => !fn().locked && !fn().cursor.locked)
    const settled = await wait(([fn, t]) => fn().phase !== 'playing' || fn().tick >= t + 10, lost.tick)
    const continues = operation === 'release' || (['external', 'blur'].includes(operation) && mode === 'cancel')
    console.log('finished', mode, operation, JSON.stringify(settled))
    if (operation === 'external') {
      assert.equal(settled.focused, true)
      assert.equal(settled.hidden, false)
    }
    assert.equal(settled.phase, continues ? 'playing' : 'paused')
    assert.equal(settled.cursor.pending, false)
    assert.equal(settled.cursor.locked, false)
    assert.equal(settled.cursor.attempts, grab.cursor.attempts)
    if (mode !== 'always') assert.equal(settled.cursor.mode, 'visible')
    if (continues) {
      const level = operation === 'release' ? 1 : 0
      assert.equal(settled.values.moveY || 0, level)
      assert.equal(settled.values[modifier] || 0, level)
      await page.keyboard.up('w')
      await page.keyboard.up(shift)
      if (operation !== 'release') await page.mouse.up(right)
      await page.mouse.move(177, 230)
      await page.keyboard.down('w')
      const next = await wait(([fn, t]) => fn().tick >= t + 6 && fn().values.moveY === 1, settled.tick)
      assert.equal(next.phase, 'playing')
      assert.equal(next.cursor.locked, false)
      assert.equal(next.cursor.attempts, grab.cursor.attempts)
      assert.equal(next.values[modifier] || 0, 0)
      await page.keyboard.up('w')
      await wait(([fn, t]) => fn().tick >= t + 4 && !fn().values.moveY, next.tick)
      await page.keyboard.press('Escape')
      await wait(([fn]) => fn().phase === 'paused')
    }
    assert.deepEqual((await snapshot()).errors, [])
    assert.deepEqual(errors, [])
  } catch (e) {
    if (read) console.error('Last observed state', await read.evaluate(fn => fn()).catch(() => null))
    console.error('Player errors', errors)
    throw e
  } finally {
    await read?.dispose()
    await context.close()
  }
}

try {
  await scenario('cancel', 'chord')
  await scenario('normal', 'external')
  await scenario('always', 'external')
  await scenario('cancel', 'release')
  await scenario('cancel', 'escape')
  await scenario('cancel', 'external')
  await scenario('cancel', 'external', 'ShiftRight')
  await scenario('cancel', 'hide')
  await scenario('cancel', 'blur')
} finally {
  await browser.close()
  await server.close()
}
