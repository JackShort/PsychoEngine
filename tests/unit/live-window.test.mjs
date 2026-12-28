import assert from 'node:assert/strict'
import test from 'node:test'
import {gunzipSync} from 'node:zlib'
import {profileWindow} from '../../tools/live/window.mjs'

test('profileWindow retains step units, nested work, gauges and counters through a trace',()=>{
  const history={gpu:[],layout:[],tickTimes:[],allocations:[],inputs:[],marks:[],frames:[]}
  for(const frame of [1,2]){
    const at=100+frame
    history.frames.push({frame,tick:frame,prior:frame-1,run:1,frameStart:at,arrival:at+1})
    const tag={frame,tick:frame,at,call:frame,owner:'crate',module:'game.logic'}
    history.marks.push(
      {...tag,id:0,kind:'module',name:'game.logic',unit:'ms',value:0.75,selfMs:0.75},
      {...tag,id:2,parent:1,kind:'counter',name:'touches',unit:'contacts',value:frame},
      {...tag,id:3,parent:1,kind:'track',name:'ammo',unit:'rounds',value:6-frame},
      {...tag,id:4,parent:1,kind:'gauge',name:'bytes',unit:'bytes',value:11+frame},
      {...tag,id:1,parent:0,kind:'span',name:'reduce',unit:'steps',value:80+frame,selfSteps:50+frame,timeBasis:'invocation start'})
  }
  const report=profileWindow(history,{})
  assert.equal(report.metrics['self.game%2Elogic.reduce'].unit,'steps')
  assert.equal(report.metrics['self.game%2Elogic.reduce'].mean,51.5)
  assert.equal(report.metrics['counter.game%2Elogic.touches'].delta,3)
  assert.equal(report.metrics['gauge.game%2Elogic.bytes'].delta,undefined)
  assert.deepEqual(report.tracked['track.game%2Elogic.ammo'],{frame:2,tick:2,unit:'rounds',value:4})
  assert.equal(profileWindow(history,{spike:'self.game%2Elogic.reduce',radius:0}).window.first,2)
  const trace=profileWindow(history,{},true,{build:'test'})
  const {traceEvents}=JSON.parse(gunzipSync(Buffer.from(trace.gzip,'base64')))
  const spans=traceEvents.filter(x=>x.name==='game%2Elogic.reduce')
  assert.equal(spans.length,2)
  assert.ok(spans.every(x=>x.ph==='i'&&x.args.unit==='steps'&&x.dur==null))
  assert.equal(spans[0].args.selfSteps,51)
  assert.equal(spans[0].args.timeBasis,'invocation start')
  assert.deepEqual(traceEvents.filter(x=>x.name==='game%2Elogic.touches [crate] (contacts)').map(x=>x.args.value),[1,3])
  assert.deepEqual(traceEvents.filter(x=>x.name==='game%2Elogic.bytes [crate] (bytes)').map(x=>x.args.value),[12,13])
})
