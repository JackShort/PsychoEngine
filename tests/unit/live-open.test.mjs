// A development host says that a game is open once it takes keys, not when it first draws.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {runInNewContext} from 'node:vm'
import {instrument} from '../../tools/live/page.mjs'

function page(phase){
  const callbacks=[]
  const context={
    performance:{timeOrigin:0,now:()=>1},setTimeout,
    document:{body:{dataset:{phase}},addEventListener(){}},
    addEventListener(){},
    requestAnimationFrame:run=>{callbacks.push(run)},
    Worker:class{
      constructor(){context.worker=this}
      addEventListener(_,listen){this.listen=listen}
      postMessage(){}
    },
  }
  context.globalThis=context
  runInNewContext(`(${instrument})()`,context)
  new context.Worker('/runtime.mjs')
  let frame=0
  return {
    body:context.document.body,
    draw(){
      const observed={frame:++frame,tick:0,events:[]}
      context.worker.listen({data:{type:'frame',frame,tick:0,observed,breakdown:[]}})
      while(callbacks.length)callbacks.shift()()
    },
    opened:()=>context.__surfaceSession.opened(),
  }
}

test('a game that draws behind its loading screen is not open yet',()=>{
  const game=page('loading')
  for(let i=0;i<30;i++)game.draw()
  assert.ok(!game.opened())
  game.body.dataset.phase='menu'
  assert.equal(game.opened(),'open')
})

test('a game without a loading screen is open once it has drawn',()=>{
  const game=page(undefined)
  game.draw()
  assert.ok(!game.opened())
  game.draw()
  assert.equal(game.opened(),'open')
})

test('a game that cannot start says so before it has drawn',()=>{
  const game=page('loading')
  game.body.dataset.phase='failure'
  assert.equal(game.opened(),'failed')
})
