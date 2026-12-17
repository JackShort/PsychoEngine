// Archive a completed local pair, or audit the compact record in the repository.
// Never retain session, project, attachment or artifact access information.
import assert from 'node:assert/strict'
import path from 'node:path'
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {fileURLToPath} from 'node:url'
const root=fileURLToPath(new URL('../docs/evidence/portable-ui/',import.meta.url))
const read=(dir,file)=>JSON.parse(fs.readFileSync(path.join(dir,file),'utf8'))
const sha=file=>createHash('sha256').update(fs.readFileSync(file)).digest('hex')
const row=(t,id)=>t.rows.find(n=>n.id===id)
const driftPixels=(a,b)=>Math.max(...a.flat().map((v,i)=>Math.abs(v-b.flat()[i])))
const [option,dir,space,baseline]=process.argv.slice(2)
if(option==='--archive'){
  const test=read(dir,'ui-proof.json')
  const author=read(dir,'author.json')
  const panel=path.join(dir,'panel-'+space)
  const surface=read(panel,'surface.json')
  const take=(key,r)=>[key,r[key]]
  const pick=(r,keys)=>Object.fromEntries(keys.map(k=>take(k,r)))
  const folio=pick(test,['build','revision','reload','invalid','rejectedHandler','rejection','mcp','ui','unchanged','actions','controller','reveal','deviceTrace'])
  folio.routes=author.routes.map(r=>pick(r,['name','runner','verdict']))
  const frames={}
  const copy=[]
  for(const name of ['opening','inventory','updated','reveal','dialogue','interactive','localized','rtl']){
    const report=read(dir,name+'.json'),t=report.ui
    assert.equal(t.stamp.frame,report.stamp.frame)
    assert.equal(t.stamp.tick,report.stamp.tick)
    const nodes={}
    for(const id of ['begin','talk','book-2','book-93','book-94','slot','close','east','west','stamp','label']){
      const n=row(t,id)
      if(!n)continue
      nodes[id]=pick(n,['role','bounds','clip','readingIndex','hitPoint','accessibleName','clipped','overflow','contrast'])
    }
    const title=t.rows.find(n=>n.stringKey==='bag')
    if(title)nodes.title=pick(title,['text','bounds','physical','contrast','clipped','overflow'])
    frames[name]={frame:t.stamp.frame,tick:t.stamp.tick,stack:t.stack,focus:t.focus,viewport:t.viewport,
          state:t.state,observed:report.gameplay.state,draw:report.renderer.interface.draw,nodes}
    if(name==='interactive'){
      frames[name].actions=t.trace.filter(r=>r.kind==='press').slice(-3)
    }
    const png=name+'.png'
    if(['opening','reveal','interactive','localized','rtl'].includes(name)){
      frames[name].sha256=sha(path.join(dir,png))
      copy.push([dir,png])
    }
  }
  folio.frames=frames
  const prior=baseline?JSON.parse(fs.readFileSync(baseline,'utf8')):undefined
  const data=JSON.stringify({folio,surface,prior},null,2)+'\n'
  assert.ok(!data.includes('/Users/')&&!data.includes('attachment')&&!data.includes('"session"'))
  fs.mkdirSync(root,{recursive:true})
  for(const name of Object.keys(surface.images))copy.push([panel,name+'.png'])
  for(const [src,file] of copy)fs.copyFileSync(path.join(src,file),path.join(root,file))
  fs.writeFileSync(path.join(root,'report.json'),data)
}
const {folio:f,surface:s,prior}=read(root,'report.json')
if(prior){
  assert.notEqual(prior.module,s.assets['player_bg.wasm'])
  for(const {pair:[a,b],maxAxisPixels} of prior.drift){
    const drift=Math.max(...prior.samples[a].corners.flat().map((v,i)=>Math.abs(v-prior.samples[b].corners.flat()[i])))
    assert.ok(drift>0&&drift===maxAxisPixels)
    assert.ok(driftPixels(s.images[a].projected.corners,s.images[b].projected.corners)<.001)
  }
}
assert.deepEqual(f.unchanged,[s.engineSha256,s.assets['player_bg.wasm']])
assert.notEqual(f.build,s.build)
assert.ok(s.delivery.raw>=3&&s.delivery.gzip>=3)
assert.ok(f.routes.some(r=>r.runner==='browser'&&r.verdict==='pass'))
assert.ok(f.routes.some(r=>r.runner==='native'&&r.verdict==='pass'))
assert.ok(f.mcp.tools.includes('ui_transform'))
assert.equal(f.mcp.checks.geometry.hit,'mask')
assert.equal(f.mcp.checks.geometry.physical.width,324)
assert.equal(f.mcp.checks.overflow,true)
assert.ok(f.mcp.checks.missing.length>0)
assert.equal(f.rejection.trigger.action,'talk')
assert.match(f.rejection.trigger.source,/^ui\/game\.jsx:\d+:\d+$/)
assert.equal(f.controller,'direct experiment')
assert.ok(f.deviceTrace.some(r=>r.focus==='west'&&r.key==='Enter'&&r.nextFocus==='stamp'))
assert.equal(f.reveal.device,'wheel')
assert.equal(f.reveal.before.mounted,false)
assert.equal(f.reveal.after.visible,true)
assert.equal(f.reveal.after.key,'93')
const {opening,updated,reveal,interactive,localized,rtl}=f.frames
assert.equal(opening.focus,'begin')
assert.equal(updated.focus,'book-2')
assert.equal(updated.state.placed,2)
assert.equal(reveal.focus,'book-94')
assert.equal(reveal.state.chosen,93)
assert.equal(interactive.observed.stamps,1)
assert.equal(interactive.observed.volume,2)
assert.equal(interactive.observed.answer,'west')
assert.ok(interactive.actions.some(e=>e.handlers.some(h=>h.action==='stamp')))
assert.equal(localized.nodes.title.text,'Sammlungsverzeichnis')
assert.ok(!localized.nodes.title.clipped&&!localized.nodes.title.overflow)
assert.equal(localized.viewport.reducedMotion,true)
assert.ok(localized.nodes.close.bounds.x>rtl.nodes.close.bounds.x)
assert.deepEqual(rtl.viewport.safeArea,[14,12,18,12])
assert.equal(s.images.ticket.stamps,0)
assert.equal(s.images.stamped.stamps,1)
assert.ok(s.depth.occludedPixels>700&&s.depth.fillPixels>s.depth.occludedPixels+700)
assert.ok(driftPixels(s.images.overlay.projected.corners,s.images.occluded.projected.corners)<.001)
assert.ok(new Set(s.stationary.map(v=>JSON.stringify(v.jitter))).size>=2)
for(const v of s.stationary){
  assert.equal(driftPixels(v.corners,s.images.ticket.projected.corners),v.maxAxisPixels)
  assert.ok(v.maxAxisPixels<.001)
  assert.ok(v.jitter[0]===v.offset[0]*2&&v.jitter[1]===v.offset[1]*-2)
}
assert.ok(s.images.stamped.swatches.every(v=>v.rgb[1]>v.rgb[0]))
assert.equal(s.interaction.event.handled,true)
assert.equal(s.interaction.pick.id,'ticket')
assert.equal(s.browser.composed,'Voyager é你')
assert.match(s.browser.tree,/button "Ticket stamped" \[pressed\]/)
assert.deepEqual(s.browser.adapter.tabStops,['world'])
assert.deepEqual(s.browser.errors,[])
assert.equal(s.browser.controller.checked,'true')
assert.equal(s.browser.controller.level,'6')
assert.equal(s.browser.controller.reconnectedHeld,'begin')
assert.equal(s.browser.controller.rearmed,'claim')
let images=0
for(const [key,frame] of Object.entries({...f.frames,...s.images})){
  assert.equal(frame.draw.dropCount,0)
  if(frame.sha256){
    const file=path.join(root,key+'.png')
    assert.equal(sha(file),frame.sha256)
    const png=fs.readFileSync(file)
    const [width,height]=frame.viewport?.size||[960,600]
    assert.equal(png.readUInt32BE(16),width)
    assert.equal(png.readUInt32BE(20),height)
    images++
  }
}
assert.equal(images,9)
console.log('Verified',images,'captures across Folio',f.build,'and physical surfaces',s.build)
