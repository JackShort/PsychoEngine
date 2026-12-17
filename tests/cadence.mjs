import {test} from 'node:test'
import {strict as check} from 'node:assert'
import {Cadence} from '../web/resolution.mjs'

function stream(c,first,cost,hz=120){
  const gpu=[]
  for(let n=0;n<32;n++){
    c.callback(n===2?2*1000/hz:1000/hz)
    gpu.push(first+n,cost,...Array(10).fill(0))
  }
  return c.feedback({frame:first+31,gpu})
}

test('headroom raises cadence, pressure backs off and duplicate stamps do nothing',()=>{
  const c=new Cadence()
  check.equal(c.selected,60)
  check.equal(stream(c,1,8),undefined)
  check.equal(stream(c,1,8),undefined)
  check.equal(stream(c,33,8).to,120)
  check.equal(stream(c,65,15),undefined)
  check.equal(stream(c,97,15).to,60)
  check.equal(c.report().history.length,2)
  c.reset(224)
  stream(c,129,3)
  stream(c,161,3)
  check.equal(c.selected,60)
  check.equal(c.p80,null)
})
test('slower panels and missing samples keep the default, fixed caps survive resets',()=>{
  const c=new Cadence()
  for(let n=0;n<128;n++)c.callback(1000/120)
  c.feedback({frame:100,gpu:[]})
  check.equal(c.selected,60)
  stream(c,101,3,60)
  stream(c,133,3,60)
  check.equal(c.selected,60)
  check(!c.configure(66))
  check(c.configure(40))
  c.reset()
  for(let j=0;j<5;j++)stream(c,1+j*32,2)
  check.equal(c.selected,40)
  const d=new Cadence('compact')
  stream(d,1,15)
  stream(d,33,15)
  check.equal(d.selected,40)
  stream(d,65,15,60)
  check.equal(d.selected,30)
})
test('whole refreshes, no accumulated pause debt and menu wake on input',()=>{
  for(const hz of [30,40,60,90,120]){
    const c=new Cadence('standard',hz)
    const calls=[]
    for(let i=0;i<1200;i++){
      const t=i*1000/120
      c.callback(1000/120)
      if(c.due(t,true))calls.push(t)
    }
    check.equal(calls.length,hz*10)
    check(c.due(20000,true))
    check.equal(c.due(20000.1,true),false)
    c.reset()
    check(c.due(21000,false))
    check(!c.due(21001,false))
    check(c.due(21002,false,true))
    check(!c.due(21020,false))
  }
})
