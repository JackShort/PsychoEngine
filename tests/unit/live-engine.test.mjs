// The live host asks the process that stays, and starts one of its own when that is not there.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {randomBytes} from 'node:crypto'
import {createEngine} from '../../tools/live/engine.mjs'

const place=()=>{
  const name='pe-live-'+randomBytes(8).toString('hex')
  return process.platform==='win32'?'\\\\.\\pipe\\'+name:path.join(os.tmpdir(),name)
}
/** A process that stays and answers with `reply(request)`. Without an answer it hangs up. */
async function resident(address,reply){
  const asked=[],server=net.createServer(socket=>{
    let text=''
    socket.setEncoding('utf8').on('error',()=>{}).on('data',part=>{
      text+=part
      if(!text.endsWith('\n'))return
      const request=JSON.parse(text),answer=reply(request);asked.push(request)
      if(!answer)return socket.destroy()
      // A long answer comes in parts.
      const line=JSON.stringify(answer)+'\n';socket.write(line.slice(0,5));setTimeout(()=>socket.end(line.slice(5)),5)
    })
  })
  await new Promise(ok=>server.listen(address,ok))
  return {asked,close:()=>new Promise(ok=>server.close(ok))}
}
/** Commands that run by themselves. */
function commands(offer){
  const ran=[]
  return {ran,run:async(bin,argv)=>{
    ran.push(argv)
    if(argv[0]==='__stay')return {stdout:JSON.stringify(offer())}
    if(argv[4]==='bad')throw Object.assign(Error('Command failed: engine'),{stdout:'{"code":"invalid_request","message":"no such thing"}'})
    return {stdout:'{"by":"command"}'}
  }}
}

test('calls go to the process that stays with what a command would bring',async()=>{
  const address=place(),stays=await resident(address,q=>q.op==='refuse'?{error:{code:'revision_conflict',message:'Somebody else wrote'}}
    :q.op==='bad'?{error:{code:'invalid_request',message:'general'}}:{result:{by:'resident'}})
  const {ran,run}=commands(()=>({address,request:{api:'1',id:'run',grants:['read'],state:'S'}}))
  const engine=createEngine({bin:'engine',actor:'ada',session:'s1',run})
  await engine.ready()
  assert.deepEqual(await engine.call('scene.query',{id:'desk'}),{by:'resident'})
  assert.deepEqual(stays.asked[0],{api:'1',id:'run',grants:['read'],state:'S',actor:'ada',op:'scene.query',args:{id:'desk',session:'s1'}})
  await assert.rejects(engine.call('refuse',{}),e=>e.message==='Somebody else wrote'&&e.details.code==='revision_conflict')
  assert.equal(ran.length,1,'no command but the first')
  // What the process refuses in general, a command tries by itself, and its words are the answer.
  await assert.rejects(engine.call('bad',{}),{message:'no such thing'})
  assert.deepEqual(ran.at(-1),['--actor','ada','--session','s1','bad','{}'])
  await stays.close()
})

test('a call runs by itself while no process stays, and a new one is found',async()=>{
  let address=place(),answers=true
  const {ran,run}=commands(()=>address&&{address,request:{}})
  let stays=await resident(address,()=>answers&&{result:{by:'resident'}})
  const engine=createEngine({bin:'engine',session:'s1',run})
  // Nobody waits for the search.
  assert.deepEqual(await engine.call('a',{}),{by:'command'})
  await engine.ready()
  assert.deepEqual(await engine.call('a',{}),{by:'resident'})
  // It ends in the middle of a call.
  answers=false
  assert.deepEqual(await engine.call('a',{}),{by:'command'})
  await stays.close();address=place();answers=true
  stays=await resident(address,()=>({result:{by:'resident'}}))
  await engine.ready()
  assert.deepEqual(await engine.call('a',{}),{by:'command'},'the search found the one that hung up')
  await engine.ready()
  assert.deepEqual(await engine.call('a',{}),{by:'resident'})
  await stays.close();address=null
  assert.deepEqual(await engine.call('a',{}),{by:'command'})
  await engine.ready()
  assert.deepEqual(await engine.call('a',{}),{by:'command'})
  assert.equal(ran.filter(argv=>argv[0]==='__stay').length,4)
})

test('Studio returns every named-service edit to its owner and never retries a refusal elsewhere',async()=>{
  const address=place()
  const {ran,run}=commands(()=>null)
  const owner=await resident(address,request=>{
    const reply={api:1,id:request.id,actor:request.actor}
    if(request.op==='scene.patch')return {...reply,error:{code:'invalid_request',message:'revision refused'}}
    if(request.op==='bad.id')return {...reply,id:0,result:{incorrect:true}}
    if(request.op==='bad.actor')return {...reply,actor:'other',result:{incorrect:true}}
    return {...reply,result:{revision:'first'}}
  })
  const engine=createEngine({service:{socket:address},bin:'engine',actor:'author',session:'my-session',run})
  try{
    await engine.ready()
    assert.deepEqual(await engine.call('session.attach',{session:'later'}),{revision:'first'})
    assert.equal(owner.asked[0].args.session,'my-session')
    assert.equal(owner.asked[0].actor,'author')
    await assert.rejects(engine.call('scene.patch',{requestKey:'patch'}),/revision refused/)
    for(const op of ['bad.id','bad.actor'])await assert.rejects(engine.call(op,{}),/unavailable/)
  }finally{await owner.close()}
  await assert.rejects(engine.call('scene.patch',{requestKey:'closed'}),/unavailable/)
  assert.deepEqual(ran,[])
})
