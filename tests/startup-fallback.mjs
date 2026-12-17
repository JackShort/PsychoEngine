// Recompute expected delivery independently of the profile report.
// The mode fixes which representations the server can serve.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {brotliDecompressSync} from 'node:zlib'
import {unpack} from '../web/transfer.mjs'
import {serve,openGPU} from './harness.mjs'
import {profileRelease} from './profile.mjs'

const [root,out,mode='direct',profile='compact'] = process.argv.slice(2)
if(!out) throw Error('node tests/startup-fallback.mjs EXPORT OUTPUT.json [direct|preferred|legacy|identity] [compact|standard]')
assert.ok(['direct','preferred','legacy','identity'].includes(mode))
assert.ok(['compact','standard'].includes(profile))
const manifest = JSON.parse(fs.readFileSync(path.join(root,'manifest.json')))
const rows = Object.values(manifest.files).filter(f=>f.startup)
const packedFiles=[]
const sha=b=>createHash('sha256').update(b).digest('hex')
for (const row of rows.filter(f=>f.brotli?.direct===1)) {
  const location=path.resolve(root,row.path)
  assert.ok(location.startsWith(path.resolve(root)+path.sep))
  const bytes=fs.readFileSync(location+'.br')
  const raw=fs.readFileSync(location)
  assert.equal(bytes.length,row.brotli.bytes)
  assert.equal(sha(bytes),row.brotli.sha256)
  assert.equal(raw.length,row.bytes)
  assert.equal(sha(raw),row.sha256)
  assert.ok(raw.equals(brotliDecompressSync(bytes)))
  assert.ok(raw.equals(unpack(bytes,raw.length)))
  packedFiles.push({path:row.path,sha256:row.sha256,encoded:row.brotli.sha256,bytes:raw.length,packed:bytes.length})
}
if(mode==='legacy') assert.equal(packedFiles.length,0,'legacy mode takes an old release without the direct path')
const compact = profile==='compact'
const direct = mode==='direct'||mode==='identity'
const viewport = compact?{width:1280,height:720}:{width:1920,height:1080}
const link = compact?{mbps:10,rtt:80}:{mbps:20,rtt:50}
const server = await serve(root,{cache:true,link,gzip:mode!=='identity',brotli:mode==='preferred'})
let browser
const report = {build:manifest.build,wire:manifest.wire,mode,profile,packedFiles,errors:[],external:[],requests:[]}
try {
  browser=await openGPU()
  report.browser=browser.version()
  const page=await browser.newPage({viewport,deviceScaleFactor:1,serviceWorkers:'block'})
  page.on('request',r=>{
    if(r.url().startsWith(server.url)) report.requests.push(new URL(r.url()).pathname)
    else if(/^https?:/i.test(r.url())) report.external.push(new URL(r.url()).origin)
  })
  page.on('pageerror',e=>report.errors.push(e.message))
  await profileRelease({page,report,url:server.url,manifest,args:{profile,seconds:3,warm:false},transfer:server.transfer})
  const notices=manifest.files['THIRD-PARTY-NOTICES.txt']
  if(notices){
    assert.equal(notices.startup,false)
    assert(!report.requests.includes('/'+notices.path),'notice file was fetched during startup')
  }
  const detail = new Set(Object.values(manifest.files).filter(f=>!f.startup).map(f=>'/'+f.path))
  const entries = [manifest.entry,...rows]
  const discovery = '/app-'+manifest.build+'/manifest.json'
  const discoveryBytes=fs.statSync(path.join(root,'manifest.json'+(mode==='identity'?'':'.gz'))).size
  const bodies = new Map([[discovery,discoveryBytes]])
  for (const row of entries) {
    const sidecar=direct && row.brotli?.direct===1
    const bytes=sidecar||mode==='preferred'&&row.brotli?row.brotli.bytes:mode==='identity'?row.bytes:row.transfer
    bodies.set(row===manifest.entry?'/index.html':'/'+row.path+(sidecar?'.br':''),bytes)
  }
  const declared = [...bodies.values()].reduce((n,b)=>n+b,0)
  const transfers = report.transfers.filter(f=>!detail.has(f.name))
  const observed = transfers.reduce((n,f)=>n+f.size,0)
  const copies=transfers.filter(f=>f.name.endsWith('.br')).map(f=>f.name)
  report.delivery={declared,observed,firstInteractive:report.metrics.observedBytes,copies}
  console.log(JSON.stringify({mode,profile,browser:report.browser,metrics:report.metrics,delivery:report.delivery,roster:report.startup.roster}))
  assert.deepEqual(report.external,[])
  assert.deepEqual(report.errors,[])
  for (const {name,size} of transfers) {
    assert.equal(bodies.get(name),size,'unexpected, repeated or differently encoded body '+name)
    bodies.delete(name)
  }
  report.delivery.countedButUnused=[...bodies.keys()]
  for (const name of bodies.keys()) assert.ok(/\/(transfer\.mjs|camera\.mjs|materials\.mjs|audio-.*\.mjs|credits\.txt|[^/]*-font-license\.txt)$/.test(name),name)
  if (direct) assert.ok(copies.some(n=>n.endsWith('/player_bg.wasm.br')))
  if (!direct) assert.deepEqual(copies,[])
  assert.ok(observed<=declared)
  assert.equal(report.coldTransfer.repeats,0)
  assert.equal(report.metrics.wire,Math.max(declared,report.coldTransfer.firstBytes))
  for (const v of report.checks.filter(c=>c.assert.startsWith('counts.')||['player.errors','simulation.progress','profile'].includes(c.assert))) assert.equal(v.pass,true,v.assert)
  if (['direct','preferred','identity'].includes(mode)) {
    const budget=compact?6_000_000:8_000_000
    assert.ok(declared<=budget)
    assert.ok(report.metrics.observedBytes<=budget)
  }
  report.delivery.verified=true
  if (process.env.CHECK_STARTUP==='1') assert.ok(report.metrics.firstMs<=(compact?7000:5000))
} catch(e) {
  report.failure=e.message
  throw e
} finally {
  fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n')
  await browser?.close()
  await server.close()
}
