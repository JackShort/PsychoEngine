// The data of a stream reaches the card in one piece, and every buffer holds the same as after single writes.
import test from 'node:test'
import assert from 'node:assert/strict'
import {createUploads} from '../../web/player.mjs'

// A card whose queue does what WebGPU says: work that names a buffer that is gone or still mapped is refused.
function card({maps=true}={}){
  const log=[],live=new Set()
  class Buffer{
    constructor({size,mappedAtCreation=false,label=''}){this.size=size;this.label=label;this.bytes=new Uint8Array(size);this.state=mappedAtCreation?'mapped':'free';live.add(this);log.push(['create',label,size])}
    destroy(){this.state='gone';live.delete(this)}
    unmap(){assert.equal(this.state,'mapped');this.state='free'}
    async mapAsync(mode){assert.equal(mode,2);assert.equal(this.state,'free');this.state='pending';await null;if(this.state==='gone')throw Error('destroyed');this.state='mapped'}
  }
  if(maps)Buffer.prototype.getMappedRange=function(at,size){assert.equal(this.state,'mapped');assert.ok(at===0&&size<=this.size);return this.bytes.buffer}
  const usable=b=>assert.equal(b.state,'free','a submitted buffer is mapped or gone')
  const device={
    log,live,
    createBuffer:d=>new Buffer(d),
    createCommandEncoder:()=>{const work=[];return {copyBufferToBuffer:(...a)=>{const [,f,,t,n]=a;assert.ok(n>0&&(f|t|n)%4===0);work.push(a)},read:(b,to)=>work.push([b,to]),finish:()=>work}},
    queue:{
      writeBuffer(b,at,data,from,n){log.push(['write',n]);assert.notEqual(b.state,'gone');b.bytes.set(data.subarray(from,from+n),at)},
      submit(list){log.push(['submit',list.length]);for(const work of list)for(const w of work){
        if(w.length===2){usable(w[0]);w[1].push(w[0].bytes.slice());continue}
        const [a,f,b,t,n]=w;usable(a);usable(b);assert.ok(f+n<=a.size&&t+n<=b.size);b.bytes.set(a.bytes.subarray(f,f+n),t)}},
    },
  }
  return device
}
// `deepEqual` would write out how thousands of bytes differ, which takes minutes.
const alike=(got,due)=>{
  assert.equal(got.length,due.length)
  got.forEach((one,i)=>assert.ok(Buffer.compare(one,due[i])===0,`buffer ${i} of ${got.length} differs`))
}
const settle=()=>new Promise(r=>setImmediate(r))
let seed=7
const random=n=>{seed=Math.imul(seed^seed>>>15,2246822519)+0x9e3779b9|0;return (seed>>>0)%n}

// One made-up picture: pieces for a few buffers, submits that read them in between, and buffers that go away
function picture(size){
  const data=new Uint8Array(size).map(()=>random(256)),steps=[]
  let at=0
  while(at<size-4096){
    const n=4*(1+random(900)),buffer=random(5)
    steps.push(['write',buffer,4*random(4000),at,n]);at+=n+15&~15
    if(random(4)===0){const more=4*(1+random(50));if(at+more<size)steps.push(['write',buffer,4*random(4000),at,more])}
    if(random(12)===0)steps.push(['submit',random(5)])
    if(random(20)===0)steps.push(['release',random(5)])
  }
  return {data,steps}
}
function play(device,pictures,direct){
  const uploads=direct?null:createUploads(device),seen=[]
  let buffers=Array.from({length:5},(_,i)=>device.createBuffer({size:32768,label:'b'+i})),ids=[0,1,2,3,4],next=5
  return (async()=>{
    for(const {data,steps} of pictures){
      uploads?.begin(data)
      for(const [what,i,to,from,n] of steps){
        if(what==='write')direct?device.queue.writeBuffer(buffers[i],to,data,from,n):uploads.write(ids[i],buffers[i],to,from,n)
        else if(what==='submit'){const e=device.createCommandEncoder();e.read(buffers[i],seen);direct?device.queue.submit([e.finish()]):uploads.submit(e.finish())}
        else{const old=buffers[i];uploads?.release(ids[i]);seen.push(old.bytes.slice());old.destroy();buffers[i]=device.createBuffer({size:32768});ids[i]=next++}
      }
      uploads?.end()
      for(const b of buffers)seen.push(b.bytes.slice())
      if(random(2))await settle()
    }
    await settle()
    return {seen,uploads}
  })()
}

test('one upload for a stream leaves the same in every buffer as single writes, at every submit',async()=>{
  const pictures=Array.from({length:40},(_,i)=>picture(70000+random(i%5?60000:900000)))
  const a=card(),b=card()
  const one=await play(a,pictures,true),two=await play(b,pictures,false)
  alike(two.seen,one.seen)
  assert.equal(b.log.filter(x=>x[0]==='write').length,0,'no single write is left')
  const stages=b.log.filter(x=>x[0]==='create'&&x[1]==='uploads').length
  assert.ok(stages<=8,`the same few stages are used again, not ${stages}`)
  two.uploads.close()
  assert.equal([...b.live].filter(x=>x.label==='uploads').length,0,'none is left behind')
})

test('a small stream and a card that maps nothing keep single writes',async()=>{
  const small=picture(9000),a=card()
  await play(a,[small],false)
  assert.equal(a.log.filter(x=>x[1]==='uploads').length,0)
  assert.ok(a.log.some(x=>x[0]==='write'))
  const pictures=[picture(200000),picture(200000)],b=card({maps:false}),c=card()
  const plain=await play(c,pictures,true),other=await play(b,pictures,false)
  alike(other.seen,plain.seen)
  assert.equal(b.log.filter(x=>x[1]==='uploads').length,1,'it asks once')
})

test('a stage from loading is given back',async()=>{
  const a=card(),uploads=createUploads(a),to=a.createBuffer({size:64})
  const send=async n=>{uploads.begin(new Uint8Array(n));uploads.write(1,to,0,0,64);uploads.end();await settle()}
  await send(31e6)
  assert.equal([...a.live].filter(x=>x.label==='uploads').length,1)
  for(let i=0;i<200;i++)await send(3e6)
  const left=[...a.live].filter(x=>x.label==='uploads')
  assert.deepEqual(left.map(x=>x.size),[4*1048576])
})
