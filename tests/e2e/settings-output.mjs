// The battle page's settings offer the display range: the panel shows the
// stored choice and hands a new one to the page's setOutput.
//   node tests/e2e/settings-output.mjs
import assert from 'node:assert/strict'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {serve,openGPU} from '../runtime/harness.mjs'

const web=path.join(path.dirname(fileURLToPath(import.meta.url)),'../../web')
const server=await serve(web)
const browser=await openGPU()
try{
  const page=await browser.newPage()
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.goto(new URL('index.html',server.url).href)
  const result=await page.evaluate(async()=>{
    document.body.innerHTML='<dialog id="modal"><button id="close-modal"></button><p id="panel-overline"></p><h2 id="modal-title"></h2><div id="modal-body"></div></dialog><canvas id="valley"></canvas>'
    const {Panels}=await import('./panels.mjs')
    const chosen=[]
    const settings={sound:false,volume:.76,music:.47,fx:.8,captions:true,motion:false,scale:'auto',profile:'auto',frameLimit:'auto',
      output:'auto',fov:49,sensitivity:1,marks:true,keys:{},deadzone:.2}
    const world={settings,game:{name:'Test'},sound:{rebase(){},unlock(){},ui(){}},playing:false}
    const panels=new Panels({$:id=>document.getElementById(id),modal:document.getElementById('modal'),world,
      prefs(){},setQuality(){},setOutput:mode=>chosen.push(mode)})
    panels.settings()
    const label=[...document.querySelectorAll('label.setting')].find(l=>l.querySelector('span').textContent==='Display range')
    const field=label.querySelector('select')
    const options=[...field.options].map(o=>[o.value,o.textContent])
    const shown=field.value
    field.value='hdr'
    field.dispatchEvent(new Event('change'))
    return {options,shown,chosen,stored:settings.output}
  })
  assert.deepEqual(result.options,[['auto','Automatic'],['sdr','Standard (SDR)'],['hdr','High (HDR)']])
  assert.equal(result.shown,'auto')
  assert.deepEqual(result.chosen,['hdr'])
  assert.equal(result.stored,'hdr')
  assert.deepEqual(errors,[])
  console.log('settings output',JSON.stringify(result))
}finally{
  await browser.close()
  await server.close()
}
