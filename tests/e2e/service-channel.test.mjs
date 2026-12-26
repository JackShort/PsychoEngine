// The private channel of `pe serve --socket`, as other programs of the same user see it: a named pipe
// on Windows, a socket with a path elsewhere. Nothing is shown and no graphics card is used.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import fs from 'node:fs/promises'
import http from 'node:http'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {engineFile} from '../runtime/harness.mjs'

const ROOT=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
const engine=process.env.PE_ENGINE||engineFile(ROOT)
const windows=process.platform==='win32'

/** Runs the engine until its first line, or until it ends. */
async function start(folder,args){
  const env={...process.env};delete env.ENGINE_SOCKET
  const child=spawn(engine,args,{cwd:folder,env,windowsHide:true,stdio:['ignore','pipe','pipe']})
  let out='',err=''
  child.stderr.setEncoding('utf8').on('data',v=>{err+=v})
  child.stdout.setEncoding('utf8').on('data',v=>{out+=v})
  const ended=new Promise(resolve=>child.once('close',code=>resolve({code,out,err})))
  const first=new Promise((resolve,reject)=>{
    const late=setTimeout(()=>{child.kill();reject(Error('no line after 30 s: '+err))},30_000)
    child.on('error',e=>{clearTimeout(late);reject(e)})
    child.stdout.on('data',()=>{const end=out.indexOf('\n');if(end>=0){clearTimeout(late);resolve(JSON.parse(out.slice(0,end)))}})
    child.once('close',code=>{clearTimeout(late);reject(Error(`ended with ${code}: ${out}${err}`))})
  })
  first.catch(()=>{})
  return {child,first,ended}
}
/** Sends lines over one connection and gives as many answers. */
function ask(address,...requests){
  return new Promise((resolve,reject)=>{
    const answers=[]
    let text=''
    const end=net.connect(address,()=>end.write(requests.map(r=>JSON.stringify(r)+'\n').join('')))
    end.setEncoding('utf8').setTimeout(20_000,()=>{end.destroy();reject(Error('no answer'))})
    end.on('error',reject)
    end.on('close',()=>reject(Error('the service hung up')))
    end.on('data',v=>{
      text+=v
      for(let at=text.indexOf('\n');at>=0;at=text.indexOf('\n')){answers.push(JSON.parse(text.slice(0,at)));text=text.slice(at+1)}
      if(answers.length===requests.length){resolve(answers);end.destroy()}
    })
  })
}
const request=(id,op='daemon.status',args={})=>({api:1,id,op,args})

test('the private channel of the service',{timeout:180_000},async t=>{
  const folder=await fs.mkdtemp(path.join(os.tmpdir(),'pe-channel-'))
  const address=windows?`\\\\.\\pipe\\pe-channel-test-${process.pid}`:path.join(folder,'service.sock')
  const page='x'.repeat(8*1024*1024)
  await fs.writeFile(path.join(folder,'large.txt'),page)
  const service=await start(folder,['serve',folder,'--socket',address,'--http','0'])
  try{
    const line=await service.first
    assert.equal(line.socket,address)

    await t.test('answers come in order over one connection',async()=>{
      const got=await ask(address,...Array.from({length:20},(_,i)=>request('line-'+i)))
      assert.deepEqual(got.map(a=>a.id),Array.from({length:20},(_,i)=>'line-'+i))
    })
    await t.test('many callers at once each get their own',async()=>{
      const all=await Promise.all(Array.from({length:60},(_,i)=>ask(address,request('caller-'+i))))
      all.forEach(([a],i)=>assert.equal(a.id,'caller-'+i))
    })
    await t.test('a request larger than any buffer arrives whole',async()=>{
      const [a]=await ask(address,request('large','daemon.status',{more:'y'.repeat(3*1024*1024)}))
      assert.equal(a.id,'large')
    })
    await t.test('a caller that leaves in the middle of a line disturbs nobody',async()=>{
      await new Promise((resolve,reject)=>{const end=net.connect(address,()=>end.write('{"api":1',()=>{end.destroy();resolve()}));end.on('error',reject)})
      assert.equal((await ask(address,request('after')))[0].id,'after')
    })
    await t.test('the command line talks to it',async()=>{
      const {ended}=await start(folder,['--socket',address,'status'])
      const {code,out,err}=await ended
      assert.equal(code,0,out+err)
      assert.match(out,/"ready":\s*true/)
    })
    await t.test('a second service does not get the address',async()=>{
      const {ended}=await start(folder,['serve',folder,'--socket',address])
      const {code,out}=await ended
      assert.notEqual(code,0)
      assert.match(out,/socket_in_use/)
      assert.equal((await ask(address,request('still')))[0].id,'still')
    })
    if(line.port)await t.test('a large file over HTTP does not wait for the private channel',async()=>{
      const began=performance.now()
      const text=await new Promise((resolve,reject)=>{
        http.get({host:'127.0.0.1',port:line.port,path:'/large.txt'},r=>{let all='';r.setEncoding('utf8').on('data',v=>{all+=v}).on('end',()=>resolve(all))}).on('error',reject)
      })
      const ms=performance.now()-began
      assert.equal(text.length,page.length)
      t.diagnostic(`8 MiB over HTTP in ${ms.toFixed(0)} ms`)
    })
    await t.test('it ends when asked, answers that, and frees the address',async()=>{
      assert.equal((await ask(address,request('end','daemon.shutdown')))[0].id,'end')
      assert.equal((await service.ended).code,0)
      await assert.rejects(ask(address,request('nobody')))
      if(!windows)await assert.rejects(fs.stat(address))
    })
  }finally{
    service.child.kill()
    await service.ended
    await fs.rm(folder,{recursive:true,force:true})
  }
})
