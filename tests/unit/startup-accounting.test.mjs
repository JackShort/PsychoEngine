import test from 'node:test'
import assert from 'node:assert/strict'
import {startupTransfer} from '../runtime/profile.mjs'

const entry={path:'index.html',bytes:60,transfer:30}
const data={path:'app-xyz/data',bytes:1024,transfer:500,brotli:{bytes:300,direct:1},startup:true}
const camera={path:'app-xyz/camera',bytes:80,transfer:35,brotli:{bytes:18},startup:true}
const music={path:'app-xyz/music',bytes:999,transfer:960,startup:false}
const m={build:'xyz',entry,files:{data,camera,music}}
const file=(path,size,encoding='identity')=>({name:'/'+path,size,encoding})
const start=[file(entry.path,30,'gzip'),file('app-xyz/manifest.json',56,'gzip')]

test('sidecars count only on the routes where the server sent them',()=>{
  const inputs=[...start,file(data.path+'.br',300)]
  const q=startupTransfer(m,inputs,386)
  assert.equal(q.encoding,'gzip+sidecars')
  assert.equal(q.received,386)
  assert.equal(q.estimated,35)
  assert.equal(q.wire,421)
  assert.deepEqual(q.direct,['/app-xyz/data.br'])
  assert.deepEqual(q.estimates,[{name:'/app-xyz/camera',bytes:35,encoding:'gzip'}])
  assert.equal(startupTransfer(m,[...inputs,file(camera.path,18,'br')],404).wire,404)
})
test('mixed host and canonical fallbacks pay the cost of each file',()=>{
  const rows=[...start,file(data.path,500,'gzip'),file(camera.path,18,'br'),file(music.path,960,'gzip')]
  const q=startupTransfer(m,rows,604)
  assert.equal(q.encoding,'br+gzip')
  assert.equal(q.wire,604)
  assert.equal(q.estimates.length,0)
  assert.equal(startupTransfer(m,rows,614).wire,614)
})
test('identity hosts pay for uncompressed assets and retries',()=>{
  const a=[file(entry.path,60),file('app-xyz/manifest.json',119),file(data.path+'.br',300)]
  const q=startupTransfer(m,a,479)
  assert.equal(q.wire,559)
  assert.equal(q.encoding,'identity+sidecars')
  const retry=startupTransfer(m,[...a,file(data.path,1024)],1503)
  assert.equal(retry.wire,1583)
  assert.equal(retry.repeats,1024)
})
test('missing cold observation is unavailable',()=>{
  for(const records of [[],[start[0]],[start[1]]]){
    assert.equal(startupTransfer(m,records,0).wire,null)
  }
  assert.equal(startupTransfer(m,start,null).wire,null)
  assert.throws(()=>startupTransfer(m,[...start,file(camera.path,-1)],86))
})
