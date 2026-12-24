import {strict as check} from 'node:assert'
import {Saves} from '../../web/storage.mjs'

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
// Lifted 128 MiB recording import limit accepts recordings larger than the old 16 MiB cap.
{
  const pad='a'.repeat(17*1024*1024)
  const big=JSON.stringify({simulation:'binaryA',inputs:[{pad}],ticks:42,integrity:'big'})
  check(big.length>16*1024*1024)
  check.equal(client.importRecording(big).tick,42)
}
console.log('Verified 2 generations, interrupted and damaged writes, mismatched simulations, denied storage and local file boundaries.')
