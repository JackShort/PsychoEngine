// One bounded request per line from the film worker. Only a verified build
// and the fixed engine runtime are visible to the private browser origin.
import {openGPU,installTiles,installInterface} from './harness.mjs'
import http from 'node:http'
import fs from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {randomBytes,createHash} from 'node:crypto'
import {createInterface} from 'node:readline'

const home=path.dirname(fileURLToPath(import.meta.url))
const [build,client,work]=process.argv.slice(2).map(x=>path.resolve(x))
const key=randomBytes(24).toString('hex')
const manifest=JSON.parse(fs.readFileSync(path.join(build,'manifest.json')))
const entry=path.join(build,'app-'+manifest.build)
const output=path.join(work,'readback.bin')
// These host limits apply to every session. No scene, script or job can
// reduce the operator's reserve or influence the simulation clock.
function integer(name,fallback,max){
  const n=Number(process.env[name]??fallback)
  if(!Number.isSafeInteger(n)||n<0||n>max)throw Error('invalid '+name)
  return n
}
const reserveGiB=integer('ENGINE_CINEMA_RESERVE_GIB',1,1048576)
const delayMs=integer('ENGINE_CINEMA_DELAY_MS',0,250)
function requireSpace(bytes){
  const {bsize,bavail}=fs.statfsSync(work,{bigint:true})
  const free=bsize*bavail
  const reserve=BigInt(reserveGiB)*1073741824n
  if(free<reserve+BigInt(bytes))throw Error(
    'film worker has '+free+' bytes free, needs '+bytes+' bytes above '+reserveGiB+
    ' GiB reserve. Keep the committed frames and use film.resume once space is available')
}
const files=new Map()
for(const [name,item] of Object.entries(manifest.files)){
  if(/^stream\/(cells\/c|(pages|manifests|bundles)\/p)-?\d+_-?\d+_-?\d+\.json$/.test(name)||
    /^(navigation\.tiles|orders\.venom|orders\.psbc|scripts\/game\.wasm|interface\.pui|levels\.json|world\.json|(actors|audio)\/[A-Za-z0-9_.-]+\.(act|wav))$/.test(name)||
    /^(levels\/[0-9a-f]{20}\/)?(scenery\.json|world\.sky|background\.sky|scenery\/[A-Za-z0-9_.-]+\.mesh|materials\/[A-Za-z0-9_.-]+\.mat)$/.test(name)){
    files.set(name,[path.join(entry,name),item.sha256])
  }
}
files.set('manifest.json',[path.join(build,'manifest.json')])
for(const file of ['player.js','player_bg.wasm'])files.set(file,[path.join(client,file)])
for(const file of ['audio.mjs','audio-graphs.mjs','levels.mjs','materials.mjs','pipelines.mjs'])files.set(file,[path.join(home,'../../web/'+file)])
files.set('runtime.mjs',[path.join(home,'cinema-runtime.mjs')])
files.set('mix.mjs',[path.join(home,'cinema-mix.mjs')])
// Include the exact runtime files served to the film page in its receipt.
const loadedRuntime=new Map()
let sink=null
// Finished steps of the operation at hand, told at most once a second. A stuck
// page finishes none, so the caller's deadline runs out.
let steps=0,told=0
function step(){
  if(!sink)return
  steps++
  if(Date.now()-told<1000)return
  told=Date.now()
  emit({step:steps})
}
const server=http.createServer(async(req,res)=>{
  // The browser's proxy for every other address. It passes nothing on.
  if(!req.url.startsWith('/'))return req.socket.destroy()
  try{
    const fail=()=>{res.writeHead(404);res.end()}
    if(!req.url.startsWith('/'+key+'/'))return fail()
    const [name,query]=req.url.slice(key.length+2).split('?')
    res.setHeader('Cache-Control','no-store')
    res.setHeader('Cross-Origin-Resource-Policy','same-origin')
    if(req.method==='POST'&&name==='readback'&&sink&&req.headers.origin===origin){
      const total=Number(req.headers['content-length'])
      // Stripes that name their place can arrive together, the others follow each other.
      const into=sink
      const from=query===undefined?into.offset:Number(/^at=(\d+)$/.exec(query)?.[1])
      const end=from+total
      if(!Number.isSafeInteger(total)||total<=0||total>16777216||!(end<=into.limit)||
        into.stripes.some(([a,b])=>from<b&&a<end))throw Error('invalid capture stripe')
      into.stripes.push([from,end])
      let at=from
      for await(const data of req){
        // The file is closed as soon as another stripe failed.
        if(sink!==into)throw Error('late capture stripe')
        if(at+data.length>end)throw Error('oversized capture stripe')
        let n=0
        while(n<data.length)n+=fs.writeSync(into.fd,data,n,data.length-n,at+n)
        at+=data.length
        into.offset+=data.length
      }
      if(at!==end)throw Error('partial GPU capture')
      step()
      res.writeHead(204);res.end();return
    }
    if(req.method!=='GET')return fail()
    if(!name){
      res.setHeader('Content-Type','text/html')
      res.setHeader('Content-Security-Policy',"default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; img-src data:")
      res.end('<!doctype html><meta charset="UTF-8"><link rel="icon" href="data:,">')
      return
    }
    // The caller writes the states of the take here before it asks for a start.
    const state=/^states\/[1-9]\d{0,6}$/.test(name)
    const file=state?[path.join(work,name)]:files.get(name)
    if(!file)return fail()
    const raw=await fs.promises.readFile(file[0])
    if(!file[1]&&!state)loadedRuntime.set(name,createHash('sha256').update(raw).digest('hex'))
    if(file[1]&&createHash('sha256').update(raw).digest('hex')!==file[1])throw Error('build hash mismatch: '+name)
    res.setHeader('Content-Type',/\.m?js$/.test(name)?'text/javascript':name.endsWith('.wasm')?'application/wasm':'application/octet-stream')
    // They are stored as zlib, which HTTP calls deflate.
    if(state)res.setHeader('Content-Encoding','deflate')
    res.setHeader('Content-Length',raw.length);res.end(raw)
  }catch(e){res.writeHead(500);res.end(String(e.message))}
})
const messages=createInterface({input:process.stdin,crlfDelay:Infinity})
let launch,browser,origin,page,setup,opening,errors=[]
let closing, listening
const emit=data=>{if(!closing)process.stdout.write(JSON.stringify(data)+'\n')}
// EOF can arrive while a spare page is still launching. Wait for that
// exact launch and shut down once, including the server behind the proxy.
function close(){
  if(closing)return closing
  // Chromium may remain in a driver call for longer than the host's
  // shutdown deadline. Allow the Playwright process-exit handler to
  // reap its private browser tree even when the host itself has died.
  setTimeout(()=>process.exit(1),2000).unref()
  return closing=(async()=>{
    await listening?.catch(()=>{})
    if(server.listening){server.close();server.closeAllConnections()}
    const instance=await launch?.catch(()=>null)
    if(instance)await instance.close().catch(()=>{})
  })()
}
process.stdin.once('end',()=>void close())
process.stdout.on('error',error=>{
  if(error.code!=='EPIPE')throw error
  void close()
})
process.once('SIGTERM',()=>close().finally(()=>process.exit(1)))
async function open(opts){
  if(setup||manifest.build!==opts.build)throw Error('wrong or repeated film setup')
  opts.delayMs=delayMs
  setup=opts
  listening=new Promise((resolve,reject)=>{server.on('error',reject);server.listen(0,'127.0.0.1',resolve)})
  await listening
  if(closing)return
  origin='http://127.0.0.1:'+server.address().port
  // Keep the page off the network. A request to any address but this server's,
  // by the page, a worker or a popup, goes to the proxy. That is this server,
  // which hangs up. A request filter of the browser automation would copy
  // every stripe, and does not see popups, worker sockets or WebRTC.
  const own=new URL(origin).host
  launch=openGPU({args:['--proxy-server='+own,'--proxy-bypass-list=<-loopback>;'+own,
    '--webrtc-ip-handling-policy=disable_non_proxied_udp']})
  browser=await launch
  if(closing)return
  page=await browser.newPage({viewport:{width:64,height:64},serviceWorkers:'block'})
  page.on('console',msg=>{if(msg.type()==='error'&&errors.length<4)errors.push(msg.text().slice(0,3000))})
  page.on('pageerror',e=>errors.push(e.message.slice(0,3000)))
  await page.exposeFunction('filmVerified',(tick,digest)=>{emit({verifiedTick:tick,digest})})
  await page.exposeFunction('filmStep',step)
  await page.goto(origin+'/'+key+'/')
  await page.evaluate(installTiles)
  await page.evaluate(installInterface)
  await page.evaluate(async opts=>{
    window.film=await import(new URL('runtime.mjs',document.baseURI).href)
    window.film.open(opts)
  },opts)
}
async function start(opts){
  if(!opening)throw Error('the film page is not open')
  await opening
  if(closing)return
  const report=await page.evaluate(opts=>window.film.start(opts,window.filmVerified),opts)
  const runtime=Object.fromEntries([...loadedRuntime].sort(([a],[b])=>a<b?-1:a>b?1:0))
  return {...report,runtime,browser:browser.version(),reserveGiB,sampleDelayMs:delayMs}
}
try{
  for await(const line of messages){
    const msg=JSON.parse(line)
    if(closing||msg.op==='close')break
    if(msg.op==='open'){
      // No reply. The caller goes on with the take, and `start` tells of a failure.
      opening=open(msg)
      opening.catch(()=>{})
      continue
    }
    let report
    if(msg.op==='start')report=await start(msg)
    else{
      if(!setup||!['plane','mix','masks','interface'].includes(msg.op))throw Error('unknown film operation')
      const pixels=setup.width*setup.height
      const limit=msg.op==='masks'?pixels*4*msg.tags.length:msg.op==='interface'?pixels*4:msg.op==='plane'?pixels*16:msg.samples*8
      requireSpace(Math.max(limit*2,setup.width*setup.height*64))
      sink={fd:fs.openSync(output,'w',0o600),limit,offset:0,stripes:[]}
      steps=0;told=Date.now()
      try{
        report=await page.evaluate(async msg=>window.film[msg.op](msg),msg)
        if(!report.lead&&sink.offset!==limit)throw Error('truncated film data: '+sink.offset+' / '+limit)
      }finally{fs.closeSync(sink.fd);sink=null}
    }
    if(errors.length)throw Error(errors.join('\n'))
    emit({ok:true,report})
  }
}catch(e){
  emit({ok:false,error:[...errors,e?.stack||String(e)].join('\n').slice(0,9000)})
  process.exitCode=1
}finally{await close()}
