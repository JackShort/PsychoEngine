import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import {once} from 'node:events'
import fs from 'node:fs'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {fileURLToPath} from 'node:url'

const worker=fileURLToPath(new URL('../../tools/preview.mjs',import.meta.url))
const windows=process.platform==='win32'
const until=async(done,what)=>{
  for(const start=Date.now();!done();){
    assert(Date.now()-start<20000,what)
    await new Promise(r=>setTimeout(r,20))
  }
}

// The engine and the worker both clear the folder of a cancelled capture, and
// Windows refuses one that is open or already on its way out.
test('a cancelled capture whose folder cannot be removed leaves the worker running',async t=>{
  const root=fs.mkdtempSync(path.join(os.tmpdir(),'pe-cancel-'))
  const dir=path.join(root,'channel'),work=path.join(root,'work','capture')
  const opening=path.join(root,'opening'),go=path.join(root,'go')
  fs.mkdirSync(dir)
  fs.mkdirSync(work,{recursive:true})
  // A browser that says when it is asked to open, and fails when told to.
  const browser=path.join(root,'browser.mjs')
  fs.writeFileSync(browser,`import fs from 'node:fs'
export const chromium={async launch(){
  fs.writeFileSync(${JSON.stringify(opening)},'')
  while(!fs.existsSync(${JSON.stringify(go)}))await new Promise(r=>setTimeout(r,10))
  throw Error('no browser here')
}}`)
  const children=[]
  t.after(async()=>{
    for(const child of children)if(child.exitCode===null&&child.signalCode===null){
      const gone=once(child,'exit')
      child.kill()
      await gone
    }
    if(!windows)fs.chmodSync(path.dirname(work),0o700)
    fs.rmSync(root,{recursive:true,force:true,maxRetries:10,retryDelay:50})
  })
  // Hold the folder: as a running program's directory, or in a locked parent.
  if(windows){
    const holder=spawn(process.execPath,['-e','console.log(1);setInterval(()=>{},1000)'],{cwd:work,stdio:['ignore','pipe','ignore']})
    children.push(holder)
    await once(holder.stdout,'data')
  }else fs.chmodSync(path.dirname(work),0o500)

  const child=spawn(process.execPath,[worker,dir],{stdio:['ignore','ignore','pipe'],
    env:{...process.env,PSYCHOENGINE_PLAYWRIGHT:browser}})
  children.push(child)
  let errors=''
  child.stderr.on('data',data=>errors+=data)
  const address=path.join(dir,'gpu')
  await until(()=>fs.existsSync(address)&&(!windows||fs.statSync(address).size===48),'the worker did not start')
  const connect=async(extra={})=>{
    // The address is there a moment before the worker listens on it.
    let socket
    for(const start=Date.now();!socket;){
      const attempt=net.connect(windows?'\\\\.\\pipe\\psychoengine-'+fs.readFileSync(address,'utf8'):address)
      try{await once(attempt,'connect');socket=attempt}
      catch(error){
        if(Date.now()-start>20000)throw error
        await new Promise(r=>setTimeout(r,20))
      }
    }
    socket.write(JSON.stringify({channel:path.basename(dir),work,width:16,height:16,...extra})+'\n')
    return socket
  }
  const cancelled=await connect()
  await until(()=>fs.existsSync(opening),'the capture did not start')
  cancelled.destroy()
  await new Promise(r=>setTimeout(r,200))
  fs.writeFileSync(go,'')

  // The next request reaches the same worker and gets an answer.
  const next=await connect()
  let reply=''
  next.on('data',data=>reply+=data)
  await Promise.race([once(next,'close'),once(child,'exit')])
  assert.match(reply,/"error":"no browser here"/,errors.slice(0,600))
  assert.equal(child.exitCode,null,errors.slice(0,600))

  // An orderly shutdown releases the endpoint and its diagnostic file.
  fs.writeFileSync(path.join(dir,'stderr'),'worker warning')
  const gone=once(child,'exit')
  const close=await connect({close:true})
  close.resume()
  assert.deepEqual(await gone,[0,null])
  assert.equal(fs.existsSync(path.join(dir,'stderr')),false)
  assert.equal(fs.existsSync(dir),false)
})
