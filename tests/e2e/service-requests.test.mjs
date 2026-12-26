// The web address of `pe serve --http`, asked from outside as a browser, a foreign page and a
// client of our own would ask. Nothing is shown and no graphics card is used.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {spawn} from 'node:child_process'
import fs from 'node:fs/promises'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {engineFile} from '../runtime/harness.mjs'

const ROOT=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
const engine=process.env.PE_ENGINE||engineFile(ROOT)

/** Starts the service on a free port and gives its start line. */
async function start(folder){
  const child=spawn(engine,['serve',folder,'--http','0'],{cwd:folder,windowsHide:true,stdio:['ignore','pipe','pipe']})
  let out='',err=''
  child.stderr.setEncoding('utf8').on('data',v=>{err+=v})
  child.stdout.setEncoding('utf8')
  const line=await new Promise((resolve,reject)=>{
    const late=setTimeout(()=>{child.kill();reject(Error('no start line after 30 s: '+err))},30_000)
    child.on('error',e=>{clearTimeout(late);reject(e)})
    child.on('exit',code=>{clearTimeout(late);reject(Error(`ended with ${code}: ${out}${err}`))})
    child.stdout.on('data',v=>{out+=v;const end=out.indexOf('\n');if(end>=0){clearTimeout(late);resolve(out.slice(0,end))}})
  })
  return {child,line:JSON.parse(line),ended:new Promise(resolve=>child.once('exit',resolve))}
}
/** One request, written by hand: `fetch` sets Host and Origin itself. */
function ask(port,first,headers={},body=''){
  return new Promise((resolve,reject)=>{
    const lines=Object.entries(headers).filter(([,v])=>v!==null).map(([k,v])=>`${k}: ${v}\r\n`).join('')
    const socket=net.connect(port,'127.0.0.1',()=>socket.write(`${first} HTTP/1.1\r\n${lines}Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`))
    let text=''
    socket.setEncoding('utf8').setTimeout(20_000,()=>{socket.destroy();reject(Error('no answer to '+first))})
    socket.on('data',v=>{text+=v})
    socket.on('error',reject)
    socket.on('close',()=>resolve({status:Number(text.split(' ')[1]),text}))
  })
}

test('only who has the token gives commands to the service',{timeout:120_000},async t=>{
  const folder=await fs.mkdtemp(path.join(os.tmpdir(),'pe-web-'))
  await fs.writeFile(path.join(folder,'hello.txt'),'hello')
  await fs.writeFile(path.join(folder,'index.html'),'<!doctype html>\n<title>A game</title>')
  const {child,line,ended}=await start(folder)
  try{
    const {port,token}=line,host='127.0.0.1:'+port
    assert.match(token,/^[0-9a-f]{64}$/)
    const good={Host:host,Authorization:'Bearer '+token,'Content-Type':'application/json'}
    const state=JSON.stringify({api:1,id:1,op:'daemon.status',args:{}})
    const ending=JSON.stringify({api:1,id:2,op:'daemon.shutdown',args:{}})

    await t.test('a client with the token is answered',async()=>{
      const r=await ask(port,'POST /api/rpc',good,state)
      assert.equal(r.status,200,r.text)
      assert.match(r.text,/"ready":true/)
      assert.ok(!r.text.includes(token))
      const own=await ask(port,'POST /api/rpc',{...good,Origin:'http://'+host},state)
      assert.equal(own.status,200,own.text)
    })
    await t.test('files and the state need no token and do not show it',async()=>{
      const file=await ask(port,'GET /hello.txt',{Host:host})
      assert.equal(file.status,200);assert.ok(file.text.endsWith('hello'))
      const r=await ask(port,'GET /api/status',{Host:host})
      assert.equal(r.status,200);assert.ok(!r.text.includes(token))
    })
    await t.test('the page at the root holds the token, the same file by its name does not',async()=>{
      const r=await ask(port,'GET /',{Host:host})
      assert.equal(r.status,200)
      assert.ok(r.text.endsWith(`<!doctype html><meta name="pe-token" content="${token}">\n<title>A game</title>`),r.text)
      assert.match(r.text,/frame-ancestors 'self'/)
      const file=await ask(port,'GET /index.html',{Host:host})
      assert.equal(file.status,200);assert.ok(!file.text.includes(token))
      const foreign=await ask(port,'GET /',{Host:'evil.example:'+port})
      assert.equal(foreign.status,403);assert.ok(!foreign.text.includes(token))
    })
    await t.test('whoever lacks one thing cannot end the service',async()=>{
      const cases={
        'no token':[{Authorization:null},403],
        'a wrong token':[{Authorization:'Bearer '+'0'.repeat(64)},403],
        'another website':[{Origin:'https://evil.example'},403],
        'a page without a name':[{Origin:'null'},403],
        'a name that points here':[{Host:'evil.example:'+port},403],
        'another port':[{Host:'127.0.0.1:1'},403],
        'no host':[{Host:null},403],
        'plain text':[{'Content-Type':'text/plain'},415],
      }
      for(const [name,[change,status]] of Object.entries(cases))for(const way of ['/api/rpc','/api/mcp','/api/shutdown']){
        const r=await ask(port,'POST '+way,{...good,...change},ending)
        assert.equal(r.status,status,`${name}, ${way}: ${r.text}`)
        assert.ok(!r.text.includes(token),name)
      }
      const files=await ask(port,'GET /hello.txt',{Host:'evil.example:'+port})
      assert.equal(files.status,403)
      const before=await ask(port,'OPTIONS /api/rpc',{Host:host,Origin:'https://evil.example','Access-Control-Request-Method':'POST'})
      assert.equal(before.status,403);assert.doesNotMatch(before.text,/access-control-allow/i)
      assert.equal(child.exitCode,null)
      assert.equal((await ask(port,'GET /api/status',{Host:host})).status,200)
    })
    await t.test('with the token it ends',async()=>{
      assert.equal((await ask(port,'POST /api/shutdown',{Host:host,Authorization:'Bearer '+token})).status,200)
      assert.equal(await ended,0)
    })
  }finally{
    if(child.exitCode===null)child.kill()
    await fs.rm(folder,{recursive:true,force:true})
  }
})
