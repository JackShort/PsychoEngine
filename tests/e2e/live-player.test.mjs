// `player-desktop --live` as a service starts it, with this test as the service. Nothing is shown and
// no graphics card is used. PSYCHOENGINE_PLAYER_BIN names another player than the one just built.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import fs from 'node:fs/promises'
import net from 'node:net'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {setTimeout as delay} from 'node:timers/promises'
import {fileURLToPath} from 'node:url'

const ROOT=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
const player=process.env.PSYCHOENGINE_PLAYER_BIN||path.join(ROOT,'target/native',process.platform==='win32'?'psychoengine-player.exe':'psychoengine-player')
const GAME=path.join(ROOT,'tests/fixtures/first-game')
// The state at tick 0 as the Rust version hashes it, also in packages/engine/src/first_game_tests.blood
const FIRST_DIGEST='c5e8b5ca97feb4d10b3848f776385ac229f7cb700c0549b51f96d4a77c97291b'

async function within(promise,ms,what){
  const over=new AbortController()
  try{return await Promise.race([promise,delay(ms,null,{signal:over.signal}).then(()=>{throw Error(`${what} took longer than ${ms} ms`)})])}
  finally{over.abort()}
}
function run(line){
  const child=spawn(player,['--live'],{cwd:ROOT,windowsHide:true,stdio:['pipe','ignore','pipe']})
  let err=''
  child.stderr.setEncoding('utf8').on('data',v=>{err+=v})
  child.stdin.on('error',()=>{})
  child.stdin.write(line+'\n')
  return {child,ended:once(child,'close').then(([code])=>({code,err}))}
}
/** A player with its connection. `ask` sends a message and gives the answer to it. */
async function start(t){
  const token='a token of this test',server=net.createServer()
  await once(server.listen(0,'127.0.0.1'),'listening')
  t.after(()=>server.close())
  const called=once(server,'connection')
  const {child,ended}=run(JSON.stringify({port:server.address().port,token}))
  t.after(()=>{if(child.exitCode===null)child.kill()})
  const [socket]=await within(Promise.race([called,ended.then(v=>{throw Error(`ended with ${v.code}: ${v.err}`)})]),20_000,'the connection')
  socket.on('error',()=>{})
  const lines=createInterface({input:socket})[Symbol.asyncIterator]()
  const next=async()=>JSON.parse((await within(lines.next(),20_000,'an answer')).value)
  // The service takes no player that was built from other sources than its engine
  const call=await next()
  assert.equal(call.token,token)
  assert.match(call.sources,/^[0-9a-f]{64}$/)
  let count=0
  const ask=async(op,more={})=>{
    const id=String(++count)
    socket.write(JSON.stringify({id,op,...more})+'\n')
    const answer=await next()
    assert.equal(answer.id,id)
    return answer
  }
  return {socket,ended,ask}
}
async function firstGame(){
  const files={}
  for(const name of ['game.json','scenes/main.scene.json','scripts/game.venom'])files[name]=await fs.readFile(path.join(GAME,name),'utf8')
  return files
}

test('a game runs until its service hangs up',{timeout:120_000},async t=>{
  const {socket,ended,ask}=await start(t)
  const ready=await ask('start',{files:await firstGame()})
  assert.deepEqual(ready,{id:'1',ok:true,result:{state:'running',tick:0,limit:600,seed:1,digest:FIRST_DIGEST}})
  const from=performance.now(),first=(await ask('look')).result
  await delay(1000)
  const later=(await ask('look')).result,passed=(performance.now()-from)/1000
  assert.equal(later.state,'running')
  assert.notEqual(later.digest,first.digest)
  // It may miss time on a busy computer, but it never runs ahead of the clock
  const ticks=later.tick-first.tick
  assert.ok(ticks>=15&&ticks<=passed*60+2,`${ticks} ticks in ${passed} s`)
  socket.end()
  assert.equal((await within(ended,5000,'the end')).code,0)
})

test('a service that ends without a word leaves no player behind',{timeout:120_000},async t=>{
  const {socket,ended,ask}=await start(t)
  assert.equal((await ask('start',{files:await firstGame()})).ok,true)
  socket.resetAndDestroy()
  assert.equal((await within(ended,5000,'the end')).code,0)
})

test('a project that cannot be played is refused with its reasons',{timeout:120_000},async t=>{
  const {ask}=await start(t)
  const files=await firstGame()
  files['scripts/game.venom']=files['scripts/game.venom'].replace('.Ok(','.Err(')
  const {ok,error}=await ask('start',{files})
  assert.equal(ok,false)
  assert.equal(error.code,'project_not_playable')
  assert.deepEqual(error.issues.map(v=>v.path),['scripts/game'])
})

test('without a service a player says why it ends',{timeout:60_000},async()=>{
  const words=await within(run('hello').ended,20_000,'the end')
  assert.equal(words.code,1);assert.match(words.err,/--live needs a line on its input/)
  const server=net.createServer()
  await once(server.listen(0,'127.0.0.1'),'listening')
  const {port}=server.address()
  await new Promise(resolve=>server.close(resolve))
  const alone=await within(run(JSON.stringify({port,token:'x'})).ended,20_000,'the end')
  assert.equal(alone.code,1);assert.match(alone.err,new RegExp(`no service answers at port ${port}`))
})
