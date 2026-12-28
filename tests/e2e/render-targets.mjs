// Browser half of render_targets.py. The sealed build supplies both content and player.
import assert from 'node:assert/strict'
import fs from 'node:fs/promises'
import path from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [app, out] = process.argv.slice(2).map(value => path.resolve(value))
const root = path.dirname(app), content = path.basename(app)
for (const compact of [false, true]) {
  await fixture(async page => {
    const {frames, invalid} = await page.evaluate(async () => {
      for (const p of meta.pages.slice(1)) await load(p.id)
      const frames = {}
      const camera = {eye:[0,2,6], target:[0,2,0], fov:45, jitter:false, seconds:1, alpha:1, effects:false}
      const frame = async (name, more={}) => {
        await draw({...camera,...more})
        const report = JSON.parse(r.report())
        const [w,h] = report.internal
        const linear = await r.linearPixels(w/2-5,h/2-5,10,10)
        const rgb = [0,0,0]
        for (let i=0; i<linear.length; i++) rgb[i%3] += linear[i]/100
        frames[name] = {rgb, targets:report.renderTargets}
      }
      const blue = {eye:[24,2,6], target:[24,2,0], fov:35, every:0}
      const scope = {eye:[12,2,6], target:[12,2,0], fov:35, every:1}
      await frame('initial', {cut:true,clearGi:true})
      await frame('hold', {renderTargets:{feed:blue}})
      await frame('refresh', {renderTargets:{feed:{...blue,refreshSerial:1}}})
      await frame('scope', {renderTargets:{feed:{...blue,active:false},scope}})
      await frame('taa', {renderTargets:{feed:{...blue,active:false},scope}})
      await frame('reset', {cut:true,renderTargets:{scope:{...scope,every:0}}})
      await frame('beforeCadence', {renderTargets:{feed:{...blue,every:2}}})
      await frame('due', {renderTargets:{feed:{...blue,every:2}}})
      let invalid = ''
      try { await frame('invalid', {renderTargets:{feed:{...blue,every:61}}}) }
      catch (e) { invalid = String(e) }
      return {frames, invalid}
    })
    const profile = compact ? 'compact' : 'standard'
    await fs.writeFile(path.join(out, profile+'.json'), JSON.stringify({frames,invalid},null,2))
    assert.match(invalid, /renderTargets\.feed.*every 0-60/)
    for (const [name, {rgb,targets}] of Object.entries(frames)) {
      const red = ['initial','hold','reset','beforeCadence'].includes(name)
      const [r,g,b] = rgb
      assert.ok((red ? r : b) > .7 && (red ? b : r) < .3 && g < .3, profile+' '+name+' '+rgb)
      assert.equal(targets.enabled, true)
      assert.equal(targets.atlasEdge, 256)
      assert.equal(targets.mipLevels, 5)
      assert.equal(targets.atlasBytes, 1396736)
      const active = !['initial','hold','refresh'].includes(name)
      assert.equal(targets.populatedMask, active ? 3 : 1)
      const [feed,scope] = targets.slots
      assert.equal(feed.id,'feed')
      assert.equal(feed.mode,'monitor')
      assert.deepEqual(feed.size,[256,144])
      assert.ok(feed.allocated && feed.populated && !feed.taa && !feed.loading && feed.bytes > 0)
      assert.equal(scope.id,'scope')
      assert.equal(scope.mode,'optical')
      assert.deepEqual(scope.size,[160,144])
      assert.equal(scope.allocated,active)
      assert.equal(scope.populated,active)
      assert.equal(scope.bytes > 0,active)
      assert.ok(scope.taa && !scope.loading)
      if (['scope','taa','reset'].includes(name)) assert.equal(scope.generation,name==='taa'?2:1)
      assert.equal(targets.slotBytes,feed.bytes+scope.bytes)
    }
    console.log(profile,'monitor',frames.initial.rgb,'refreshed',frames.refresh.rgb,'optical history, cut and cadence OK')
  }, {root,content,client:content,width:768,height:432,compact})
}
