// The files that a browser keeps from one build to the next, and the loader that asks for them.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import test from 'node:test'
import {openKept, sizes} from '../../web/keep.mjs'

const sha=text=>createHash('sha256').update(text).digest('hex')
// As much of a browser's store as the page uses.
function browser(quota=1e9){
  const stores=new Map()
  const key=k=>new URL(k,'https://game.test').href
  const cache=map=>({
    match:async k=>map.get(key(k))?.clone(),
    put:async(k,answer)=>{map.set(key(k),answer)},
    delete:async k=>map.delete(key(k)),
    keys:async()=>[...map.keys()].map(url=>({url})),
  })
  return {stores,storage:{estimate:async()=>({usage:0,quota})},caches:{
    has:async name=>stores.has(name),keys:async()=>[...stores.keys()],delete:async name=>stores.delete(name),
    open:async name=>{if(!stores.has(name))stores.set(name,new Map());return cache(stores.get(name))},
  }}
}
const files=all=>Object.fromEntries(Object.entries(all).map(([name,text])=>[name,{bytes:text.length,sha256:sha(text)}]))
// One visit: the loader of runtime.mjs with a host that answers from `all`.
async function visit(site,build,all,{wanted,room=false,url=`https://game.test/city/app-${build}/runtime.mjs`,cached=true}={}){
  const source=fs.readFileSync('web/runtime.mjs','utf8')
  const part=source.slice(source.indexOf('let explicitTransfer'),source.indexOf('function nextGeneration()'))
    .replaceAll('import.meta.url',JSON.stringify(url)).replaceAll('self.location.origin',JSON.stringify(new URL(url).origin))
  const sent=[],manifest={build,files:files(all)}
  const get=async(address,options={})=>{
    const name=new URL(address).pathname.split('/').pop()
    if(options.cache==='only-if-cached'){if(!cached)throw TypeError('not cached')}
    else sent.push(name)
    const answer=new Response(all[name]);Object.defineProperty(answer,'url',{value:String(address)})
    return answer
  }
  const kept=await openKept(wanted,url,site.caches,site.storage)
  const asset=new Function('manifest','fetch','store',`${part}\nkept=store\nreturn asset`)(manifest,get,kept)
  const texts={}
  for(const name of Object.keys(all))texts[name]=new TextDecoder().decode(await asset(name,false,undefined,null,undefined,room?new Uint8Array(all[name].length):undefined))
  const before=globalThis.fetch;globalThis.fetch=get
  try{
    for(let i=0;kept&&i<5;i++){kept.write(manifest);await kept.writing}
  }finally{globalThis.fetch=before}
  assert.deepEqual(texts,all)
  return sent
}
const first={'a.mesh':'office','b.mesh':'street','c.mat':'glass'},second={...first,'a.mesh':'another office'}

test('a new build loads only what changed, and what no build needs goes', async()=>{
  const site=browser()
  assert.deepEqual(await visit(site,'1',first),Object.keys(first))
  assert.deepEqual(await visit(site,'2',second),['a.mesh'])
  assert.deepEqual(await visit(site,'2',second),[])
  const [store]=site.stores.values()
  assert.equal(store.size,4)
  assert.ok(!store.has('https://game.test/'+sha('office')))
  // A tab that still runs the old build loads what is gone.
  assert.deepEqual(await visit(site,'1',first),['a.mesh'])
})
test('a damaged file is loaded again and replaced', async()=>{
  const site=browser(),place='https://game.test/'+sha('street')
  await visit(site,'1',first)
  site.stores.values().next().value.set(place,new Response('str'))
  assert.deepEqual(await visit(site,'1',first),['b.mesh'])
  assert.equal(await site.stores.values().next().value.get(place).clone().text(),'street')
})
test('two games on one site keep their own files', async()=>{
  const site=browser(),url='https://game.test/other/app-9/runtime.mjs'
  await visit(site,'1',first)
  await visit(site,'9',{'z.mesh':'forest'},{url})
  assert.equal(site.stores.size,2)
  assert.deepEqual(await visit(site,'1',first),[])
  // The store of a game that nobody opened for a month goes.
  const other=site.stores.get('game files /other/')
  other.set('https://game.test/last',new Response(JSON.stringify({build:'9',at:Date.now()-40*24*3600*1000})))
  await visit(site,'2',second)
  assert.deepEqual([...site.stores.keys()],['game files /city/'])
})
test('a game runs without a store, without room and without the cache of the browser', async()=>{
  const all=Object.keys(first)
  for(const [site,options] of [[browser(20),{}],[browser(),{cached:false}],[browser(),{wanted:false}],
    [{caches:undefined,storage:undefined},{}],[browser(),{url:'http://127.0.0.1:8000/app-1/runtime.mjs'}],
    [{storage:browser().storage,caches:{has:async()=>{throw Error('private')}}},{}],
    [{storage:browser().storage,caches:{has:()=>new Promise(()=>{})}},{}]]){
    assert.deepEqual(await visit(site,'1',first,options),all)
    for(const [name,store] of site.stores??[]){
      assert.equal(name,'game files /city/')
      assert.deepEqual([...store.keys()],['https://game.test/last'])
    }
  }
  assert.deepEqual(await visit(browser(),'1',first,{wanted:true,url:'http://localhost:1/app-1/runtime.mjs'}),all)
})
test('what is in the store is taken in one go', async()=>{
  // Chrome can give all bytes of such an answer in steps and then never its end.
  const site=browser()
  await visit(site,'1',first,{room:true})
  for(const store of site.stores.values())for(const answer of store.values()){
    const copy=answer.clone.bind(answer)
    answer.clone=()=>Object.defineProperty(copy(),'body',{get(){return {getReader:()=>({read:()=>new Promise(()=>{}),releaseLock(){}})}}})
  }
  const waits=new Promise(resolve=>setTimeout(resolve,2000,'waits forever').unref())
  assert.deepEqual(await Promise.race([visit(site,'1',first,{room:true}),waits]),[])
})
test('files that the host sends packed are kept as they came', async()=>{
  const all=sizes({a:{bytes:9,sha256:'x',brotli:{bytes:4,sha256:'y'}}})
  assert.deepEqual([...all],[['x',9],['y',4]])
})
test('a file in pieces is read as one, kept in its pieces and loaded again when one is damaged', async()=>{
  const site=browser(),url='https://game.test/city/app-1/runtime.mjs'
  const plain='0123456789abcdefghijklmn',manifest={build:'1',files:{'a.mesh':{bytes:plain.length,sha256:sha(plain),piece:10}}}
  const host={'a.mesh.0':'0123456789','a.mesh.1':'abcdefghij','a.mesh.2':'klmn'}
  const visit=async(into,all=host)=>{
    const source=fs.readFileSync('web/runtime.mjs','utf8'),sent=[]
    const part=source.slice(source.indexOf('let explicitTransfer'),source.indexOf('function nextGeneration()'))
      .replaceAll('import.meta.url',JSON.stringify(url)).replaceAll('self.location.origin','"https://game.test"')
    const get=async(address,options={})=>{
      const name=new URL(address).pathname.split('/').pop()
      if(options.cache!=='only-if-cached')sent.push(name)
      const answer=new Response(all[name]??null,{status:all[name]===undefined?404:200});Object.defineProperty(answer,'url',{value:String(address)})
      return answer
    }
    const kept=await openKept(undefined,url,site.caches,site.storage)
    const asset=new Function('manifest','fetch','store',`${part}\nkept=store\nreturn asset`)(manifest,get,kept)
    const room=into?new Uint8Array(plain.length):undefined
    const bytes=await asset('a.mesh',false,undefined,null,undefined,room)
    if(into)assert.equal(bytes,room)
    assert.equal(new TextDecoder().decode(bytes),plain)
    const before=globalThis.fetch;globalThis.fetch=get
    try{for(let i=0;i<5;i++){kept.write(manifest);await kept.writing}}finally{globalThis.fetch=before}
    return sent
  }
  assert.deepEqual(await visit(false),Object.keys(host))
  assert.deepEqual([...sizes(manifest.files)],[['.0',10],['.1',10],['.2',4]].map(([end,n])=>[sha(plain)+end,n]))
  assert.deepEqual(await visit(true),[])
  assert.deepEqual(await visit(false),[])
  const store=[...site.stores.values()][0],place='https://game.test/'+sha(plain)+'.1'
  for(const put of [()=>store.set(place,new Response('abcdefghix')),()=>store.delete(place)]){
    put()
    assert.deepEqual(await visit(true),Object.keys(host))
    assert.equal(await store.get(place).clone().text(),'abcdefghij')
  }
  // A piece that is missing, too short or too long is no file.
  for(const bad of [{...host,'a.mesh.2':undefined},{...host,'a.mesh.1':'abc'},{...host,'a.mesh.2':'klmnopq'}]){
    site.stores.clear()
    await assert.rejects(visit(true,bad))
    await assert.rejects(visit(false,bad))
  }
})
