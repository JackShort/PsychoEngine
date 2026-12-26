import assert from 'node:assert/strict'
import test from 'node:test'
import {createHash} from 'node:crypto'
import {mkdtemp,rm,truncate,writeFile} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {installModelHooks,swapInterface} from '../../tools/live/swap.mjs'

const sha=text=>createHash('sha256').update(text).digest('hex')
const describe=files=>Object.fromEntries(Object.entries(files).map(([name,text])=>[name,{bytes:Buffer.byteLength(text),sha256:sha(text)}]))
const origin='https://game.test/'

/** The worker of a game as far as a swap touches it, and a host that serves the files of builds. */
function page(first){
  const log=[],served=new Map(),fetched=[],gates=new Map()
  const scope={
    self:{location:{origin:origin.slice(0,-1)}},log,
    fetch:async url=>{
      const {href}=new URL(url)
      await gates.get(href)
      fetched.push(href.slice(origin.length))
      const text=served.get(href)
      if(text===undefined)throw TypeError('Failed to fetch')
      return {ok:true,arrayBuffer:async()=>new TextEncoder().encode(text).buffer}
    },
    manifest:{build:'first',files:describe(first)},first,
    answers:{rearranged:true,done:true},
  }
  const game=Function(...Object.keys(scope),`
    let asset=async name=>'first '+name
    let suspended=false,loadGeneration=1,levelPrefix='',mustRefresh=false,skyMap=null
    let source={world:0},scenery=JSON.parse(first['scenery.json']),base='foundation of first',coarseMaterials=null
    let work=Promise.resolve()
    const held=new Set([0,3]),failed=new Set(),complete=[]
    const text=bytes=>new TextDecoder().decode(bytes)
    const g={tick:()=>7,swapScene:(world,from,to)=>{log.push('game '+from+'>'+to);return JSON.stringify({rearranged:answers.rearranged,epoch:1})}}
    const renderer={
      rearrangeScene:()=>{log.push('rearranged');return answers.done?JSON.stringify({modelGeneration:2,rearranged:1}):undefined},
      replaceScene:async(g,tick,meta,foundation)=>{log.push('replaced with '+(typeof foundation==='string'?foundation:text(foundation)));return JSON.stringify({modelGeneration:3})},
    }
    const globalThis={};(${installModelHooks})()
    return {swap:globalThis.__replaceScene,asset:name=>asset(name),at:()=>({source,held:[...held],loadGeneration,mustRefresh}),enter:prefix=>levelPrefix=prefix}
  `)(...Object.values(scope))
  const build=(name,files,changed={})=>{
    const prefix=origin+name+'/'
    for(const [file,text] of Object.entries(files))served.set(prefix+file,changed[file]??text)
    return {sceneBuild:name,fromRevision:'a',sceneRevision:'b',expectedTick:7,prefix,files:describe(files)}
  }
  const close=name=>{for(const url of served.keys())if(url.startsWith(origin+name+'/'))served.delete(url)}
  return {...game,build,close,gates,log,fetched,answers:scope.answers}
}
const files=world=>({'world.json':JSON.stringify({world}),'scenery.json':'{"pages":[]}','scenery/foundation.mesh':'mesh 1','scenery/3.mesh':'page 3'})

test('objects that only moved keep all that the game has loaded',async()=>{
  const p=page(files(0))
  const answer=await p.swap(p.build('second',files(1)))
  assert.equal(answer.sceneBuild,'second')
  assert.deepEqual(p.fetched,['second/world.json'])
  assert.deepEqual(p.log,['game a>b','rearranged'])
  assert.deepEqual(p.at(),{source:{world:1},held:[0,3],loadGeneration:1,mustRefresh:false})
})

test('a renderer that needs a new scene takes one, from what is loaded',async()=>{
  const p=page(files(0))
  p.answers.done=false
  await p.swap(p.build('second',files(1)))
  assert.deepEqual(p.fetched,['second/world.json'])
  assert.deepEqual(p.log,['game a>b','rearranged','replaced with foundation of first'])
  assert.deepEqual(p.at(),{source:{world:1},held:[0],loadGeneration:2,mustRefresh:true})
})

test('a file that differs is loaded, and a damaged one changes nothing',async()=>{
  const p=page(files(0)),other={...files(1),'scenery/foundation.mesh':'mesh 2'}
  await assert.rejects(p.swap(p.build('second',other,{'scenery/foundation.mesh':'mesh 3'})),/checksum mismatch scenery\/foundation\.mesh/)
  await assert.rejects(p.swap(p.build('second',files(1),{'world.json':'{"world":2}'})),/checksum mismatch world\.json/)
  assert.deepEqual([p.log,p.at().source],[[],{world:0}])
  await p.swap(p.build('second',other))
  assert.deepEqual(p.log,['game a>b','replaced with mesh 2'])
  // The same file under the name of another build is known by its digest.
  await p.swap(p.build('third',{...other,'world.json':'{"world":3}'}))
  assert.deepEqual(p.log.slice(2),['game a>b','rearranged'])
})

test('in another level a change loads its scene',async()=>{
  const p=page(files(0))
  p.enter('levels/east/')
  await p.swap(p.build('second',files(1)))
  assert.deepEqual(p.log,['game a>b','replaced with mesh 1'])
})

test('a page that is on its way arrives from the next place',async()=>{
  const p=page(files(0))
  await p.swap(p.build('second',files(1)))
  let open
  p.gates.set(origin+'second/scenery/3.mesh',new Promise(r=>open=r))
  const mesh=p.asset('scenery/3.mesh')
  await p.swap(p.build('third',files(2)))
  p.close('second');open()
  assert.equal(new TextDecoder().decode(await mesh),'page 3')
  // One that is gone from the place it has to come from is an error.
  p.close('third')
  await assert.rejects(p.asset('scenery/3.mesh'),/Failed to fetch/)
})

test('a large sealed HUD reaches the worker intact, and only once complete',async t=>{
  const dir=await mkdtemp(join(tmpdir(),'pe-ui-'))
  t.after(()=>rm(dir,{recursive:true,force:true}))
  const path=join(dir,'interface.pui')
  const data=Buffer.alloc(33*1024*1024+5,0xAB)
  for(let i=0;i<data.length;i+=65537)data[i]=i%256
  const digest=sha(data)
  await writeFile(path,data)
  let allocations=0,disposals=0,writes=0,fail=false
  const worker={
    async evaluateHandle(create,size){
      allocations++
      const buf=create(size)
      buf.dispose=async()=>{disposals++}
      return buf
    },
    async evaluate(step,arg){
      if(arg instanceof Uint8Array)return sha(arg)
      if(fail)throw Error('interrupted')
      writes++
      return step(arg)
    }
  }
  assert.equal(await swapInterface(worker,{path,digest}),digest)
  assert.ok(writes>1)
  assert.equal(disposals,1)
  fail=true
  await assert.rejects(swapInterface(worker,{path,digest}),/interrupted/)
  assert.equal(disposals,2)
  await assert.rejects(swapInterface(worker,{path,digest:'changed'}),/Unsealed UI/)
  await truncate(path,128*1024*1024+1)
  await assert.rejects(swapInterface(worker,{path,digest}),/exceeds 128 MiB/)
  assert.equal(allocations,2)
})
