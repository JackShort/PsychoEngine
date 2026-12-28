import '../runtime/display-player.mjs'
import {strict as check} from 'node:assert'
import {Saves,States,told} from '../../web/storage.mjs'

class Disk {
  entries=new Map()
  get length(){return this.entries.size}
  key(i){return [...this.entries.keys()][i]??null}
  getItem(k){return this.entries.get(k)??null}
  setItem(k,v){
    if(this.interrupt&&k.includes('.head.'))throw Error('interrupted')
    this.entries.set(k,this.damage&&k.endsWith('.local')&&!k.includes('.head.')?v.slice(0,-2):v)
  }
}
const store=new Disk(), reload=(sim='binaryA')=>new Saves('climb','build3',sim,()=>store)
const sample=tick=>({tick,camera:{fov:48},nextId:6,interface:'private state',
  record:JSON.stringify({simulation:'binaryA',inputs:[],ticks:tick,integrity:'sample'})})
const slot='local'
const client=reload()
check.equal(client.open(slot),null)
check.equal(client.commit(slot,sample(7)).generation,1)
check.equal(client.commit(slot,sample(8)).generation,2)
check.equal(reload().open(slot).tick,8)
check.equal(reload('binaryB').open(slot),null)
store.interrupt=true
check.equal(client.commit(slot,sample(9)).mode,'memory')
check.equal(client.open(slot).tick,9)
check.equal(reload().open(slot).tick,8)
store.interrupt=false
store.damage=true
check.equal(client.commit(slot,sample(10)).mode,'memory')
check.equal(reload().open(slot).tick,8)
store.damage=false
check.equal(client.commit(slot,sample(11)).mode,'persistent')
check.equal(reload().open(slot).tick,11)
const exported=client.recording(slot)
check(!exported.includes('private')&&!exported.includes('camera'))
check.equal(client.importRecording(exported).tick,11)
check.throws(()=>reload('binaryB').importRecording(exported),/compatible/)
check.throws(()=>client.importRecording('no'),/compatible/)
const saved=reload().open(slot)
const file=client.prefix+saved.index+'.local'
store.setItem(file,store.getItem(file).replace('private','modified'))
const fallback=reload().open(slot)
check.equal(fallback.recovered,true)
check.equal(fallback.tick,8)
client.commit(slot,sample(12))
check.equal(reload().open(slot).tick,12)
const denied=new Saves('climb','build4','binaryA',()=>{throw Error('quota')})
check.equal(denied.commit(slot,sample(13)).mode,'memory')
check.equal(denied.open(slot).tick,13)
check.equal(reload().open(slot).tick,12)
check.throws(()=>reload().commit('invalid/slot',sample(27)))
// Saves of another version stay, are named, and still open in the version that wrote them.
{
  const disk=new Disk(),open=(sim,build='first',game='a/game')=>new Saves(game,build,sim,()=>disk)
  const old=open('binaryA')
  old.commit('local',sample(9));old.commit('camp.2',sample(30))
  open('binaryA','x','a').commit('local',sample(1))
  check.deepEqual(old.others(),[])
  const next=open('binaryB','second')
  check.equal(next.open('local'),null)
  check.deepEqual(next.others(),[{slot:'camp.2',reason:'version',tick:30,build:'first',refused:false},{slot:'local',reason:'version',tick:9,build:'first',refused:false}])
  // It is worth a try until it turns out not to fit. A later build tries again.
  const item=next.openable('local')
  check.deepEqual([item.tick,item.from],[9,'binaryA'])
  next.refuse('local',item)
  check.equal(next.openable('local'),null)
  check.equal(next.openable('camp.2').tick,30)
  check.equal(open('binaryB','second').others()[1].refused,true)
  check.equal(open('binaryB','third').openable('local').tick,9)
  // Under the same identity too, if the engine moves bodies in another way.
  old.refuse('camp.2',old.openable('camp.2'))
  check.equal(old.openable('camp.2'),null)
  check.equal(old.open('camp.2').tick,30)
  check.deepEqual(old.others(),[{slot:'camp.2',reason:'version',tick:30,build:'first',refused:true}])
  check.equal(denied.openable(slot).tick,13)
  check.equal(open('binaryA').open('local').tick,9)
  disk.setItem(old.prefix+'0.local','{')
  check.equal(old.open('local'),null)
  check.deepEqual(old.others().at(-1),{slot:'local',reason:'damaged'})
  check.deepEqual(next.others()[1],{slot:'local',reason:'damaged'})
  check.deepEqual(denied.others(),[])
}
// A save that only this tab holds says so, whatever its slot.
{
  const disk=new Disk(),saves=new Saves('g','b','binaryA',()=>disk)
  const save=(before,slot,tick)=>told(before,slot,saves.commit(slot,sample(tick)))
  const first=save({mode:'none'},'local',4)
  check.deepEqual(first,{mode:'persistent',slot:'local',tick:4,generation:1,index:0})
  check.deepEqual(save(first,'camp.2',5),first)
  disk.setItem=()=>{throw Error('quota')}
  const reason='Save available in this tab only'
  const failed=save(first,'camp.2',6)
  check.deepEqual(failed,{...first,error:reason})
  check.equal(saves.open('camp.2').tick,6)
  check.deepEqual(save(first,'local',7),{mode:'memory',slot:'local',tick:7,reason,error:reason})
  // The next one that is written takes the error away.
  delete disk.setItem
  check.deepEqual(save(failed,'camp.2',8),first)
}
// The state of a save lies beside its own generation, and its loss costs only the replay.
{
  const kept=new Map(),later=f=>setTimeout(f,0)
  let full=false
  const factory=()=>({open(){
    const open={result:{createObjectStore(){},transaction(){
      const change={},request={}
      const run=work=>()=>{if(full&&work.write)return change.onabort();request.result=work.call();change.oncomplete()}
      const queue=(call,write)=>{later(run({call,write}));return request}
      change.objectStore=()=>({put:(v,k)=>queue(()=>{kept.set(k,v);return k},true),get:k=>queue(()=>kept.get(k)),delete:k=>queue(()=>{kept.delete(k)})})
      return change
    }}}
    later(()=>{open.onupgradeneeded();open.onsuccess()})
    return open
  }})
  const disk=new Disk(),saves=new Saves('g','b','binaryA',()=>disk),states=new States(saves,factory)
  const save=async(tick,name='local')=>{
    const status=saves.commit(name,sample(tick)),item=saves.open(name)
    check.equal(status.index,item.index)
    return [item,await states.keep(name,status,new Uint8Array([tick]))]
  }
  const [first,one]=await save(4),[second,two]=await save(9)
  check(one&&two)
  check.deepEqual([...await states.read('local',first)],[4])
  check.deepEqual([...await states.read('local',second)],[9])
  full=true
  const [third,three]=await save(12)
  check.equal(three,false)
  check.equal(await states.read('local',third),null)
  check.equal(new Saves('g','b','binaryA',()=>disk).open('local').tick,12)
  // A save that only this tab holds, and a browser without a database.
  check.equal(await states.keep('local',{tick:3},new Uint8Array(1)),false)
  const none=new States(saves,()=>{throw Error('denied')})
  check.equal(await none.keep('local',second,new Uint8Array(1)),false)
  check.equal(await none.read('local',second),null)
  const silent=new States(saves,()=>({open:()=>({})}))
  check.equal(await silent.read('local',second),null)
  // Nor is the state of another version ever read.
  const next=new Saves('g','c','binaryB',()=>disk)
  check.equal(await new States(next,factory).read('local',next.openable('local')),null)
}
// Lifted 128 MiB recording import limit accepts recordings larger than the old 16 MiB cap.
{
  const pad='a'.repeat(17*1024*1024)
  const big=JSON.stringify({simulation:'binaryA',inputs:[{pad}],ticks:42,integrity:'big'})
  check(big.length>16*1024*1024)
  check.equal(client.importRecording(big).tick,42)
}
// Older browser builds sealed the exact JSON using UTF-16 code units. These
// bytes include a surrogate pair and an omitted camera.
{
  const disk=new Disk(),saves=new Saves('climb','after','binaryA',()=>disk)
  const row={schema:1,game:'climb',build:'before',tick:47,
    record:JSON.stringify({simulation:'binaryA',ticks:47,inputs:[{pad:'🎮'}],integrity:'sample'}),
    nextId:4,interface:'café',index:0,generation:1,hash:'92df9f48'}
  disk.setItem(saves.prefix+'0.cafe',JSON.stringify(row))
  disk.setItem(saves.prefix+'head.cafe',JSON.stringify({index:0,generation:1,hash:'92df9f48'}))
  check.deepEqual(saves.open('cafe'),row)
  check.equal(saves.commit('cafe',sample(49)).index,1)
  disk.setItem(saves.prefix+'1.cafe','{"tick":49')
  check.equal(saves.open('cafe').recovered,true)
  check.equal(saves.commit('cafe',sample(50)).index,1,'preserve the only readable copy')
  check.equal(disk.getItem(saves.prefix+'0.cafe'),JSON.stringify(row))
  // A pre-journal document can still be imported in place by its original simulation.
  disk.setItem('game.climb.legacy',JSON.stringify({record:row.record,nextId:4,interface:'café'}))
  const older=saves.open('legacy')
  check.deepEqual([older.legacy,older.tick,older.record,older.nextId,older.interface],[true,47,row.record,4,'café'])
  check.equal(new Saves('climb','after','binaryB',()=>disk).open('legacy'),null)
  check.throws(()=>saves.commit('cafe',{...sample(99),tick:98}),/does not match/)
  check.equal(saves.open('cafe').tick,50)
}
console.log('Verified 2 generations, interrupted and damaged writes, mismatched simulations, denied storage and local file boundaries.')
