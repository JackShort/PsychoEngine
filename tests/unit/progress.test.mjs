import '../runtime/display-player.mjs'
import {strict as check} from 'node:assert'
import {readFileSync} from 'node:fs'
import {Progress,Keeper} from '../../web/progress.mjs'

class Disk {
  entries=new Map()
  getItem(k){return this.entries.get(k)??null}
  setItem(k,v){if(this.full)throw Error('quota');this.entries.set(k,String(v))}
}
// `crates/desktop/src/progress.rs` runs the same list.
const cases=JSON.parse(readFileSync(new URL('../fixtures/progress.json',import.meta.url)))
for(const {name,steps} of cases){
  const disk=new Disk(),players=new Map(),key=k=>'game.a/game.progress-v1.'+k
  for(const [i,step] of steps.entries()){
    const at=name+', step '+i
    if(step.cut){disk.setItem(key(step.cut),disk.getItem(key(step.cut)).slice(0,-2));continue}
    if(step.put){disk.setItem(key(step.put),JSON.stringify(step.text));continue}
    if(step.has){
      const raw=disk.getItem(key(step.has))
      check.equal(raw!==null,step.found!==false,at)
      if(step.sections)check.deepEqual(JSON.parse(raw).sections,step.sections,at)
      continue
    }
    if(!players.has(step.who))players.set(step.who,new Progress('a/game',step.who.split('.')[0],()=>disk))
    const player=players.get(step.who)
    const gives={offer:()=>player.offer(),resume:()=>player.offer(true),begin:()=>player.begin(),store:()=>player.store(step.write)}[step.do]()
    check.deepEqual(gives,step.gives,at)
    if(step.status)check.deepEqual(player.status,step.status,at)
  }
}
const write=n=>({read:0,sections:{a:{version:1,data:{n}}}})
// Without room it lasts as long as the tab, and another tab's write still counts.
{
  const disk=new Disk(),a=new Progress('g','b',()=>disk),b=new Progress('g','b',()=>disk)
  a.store(write(1));disk.full=true;a.store(write(2))
  check.deepEqual(a.status,{mode:'memory',serial:2})
  check.equal(a.offer().sections.a.data.n,2)
  disk.full=false
  check.equal(b.offer().serial,1);b.store({...write(7),read:1})
  const newer=a.store(write(3))
  check.deepEqual([newer?.serial??a.offered,a.offer().sections.a.data.n],[2,7])
  const denied=new Progress('g','b',()=>{throw Error('denied')})
  check.equal(denied.offer(),null);denied.store(write(4))
  check.equal(denied.offer(true).resumed,true)
  a.store({read:2,sections:{a:{version:1,data:{n:'é'.repeat(600000)}}}})
  check.equal(a.status.reason,'size')
  check.equal(a.offer().sections.a.data.n,7)
}
// The page's part: writes wait for each other, and somebody else's recording has none.
{
  const disk=new Disk(),sent=[],store=new Progress('g','b',()=>disk),keeper=new Keeper(store,d=>sent.push(d),1000)
  keeper.start();keeper.begun()
  check.deepEqual(sent,[])
  keeper.take(write(1),5000);keeper.take(write(2),5100);keeper.take(write(3),5200)
  check.equal(store.status.serial,1)
  // Leaving the run stores the rest first, and what the old run still sends counts too.
  keeper.start(true)
  check.deepEqual(sent.pop(),{format:1,serial:2,sections:write(3).sections,resumed:true})
  keeper.take(write(4),9000);keeper.begun()
  check.equal(sent.pop().sections.a.data.n,4)
  check.deepEqual(keeper.model().sections,write(4).sections)
  check.equal(keeper.model(true).sections,undefined)
  keeper.start(true,true);keeper.take({...write(5),read:3},20000);keeper.begun();keeper.take(write(6),30000);keeper.flush()
  check.deepEqual([sent.length,store.offer().sections.a.data.n],[0,5])
  check.equal(keeper.model().sections,undefined)
  // A recording that does not open leaves the run as it was.
  keeper.start();keeper.begun();sent.length=0
  keeper.start(true,true);keeper.failed();keeper.take({...write(8),read:4},60000);keeper.flush()
  check.equal(store.offer().sections.a.data.n,8)
  check.deepEqual(keeper.model().sections,write(8).sections)
}
// An existing browser document has a hash over UTF-16 code units in authored
// key order. Preserve it before changing builds and leave newer sections alone.
{
  const disk=new Disk(),p=new Progress('climb','after',()=>disk),key='game.climb.progress-v1.'
  const sections={a:{version:3,data:{w:'café ☀ 💿',v:2}}}
  const row={format:1,game:'climb',build:'before',serial:1,index:0,sections,hash:'9c035070'}
  disk.setItem(key+'0',JSON.stringify(row))
  disk.setItem(key+'head',JSON.stringify({format:1,serial:1,index:0,hash:'9c035070'}))
  check.deepEqual(p.offer(),{format:1,serial:1,sections})
  p.store({read:1,sections:{a:{version:1,data:{}},b:{version:1,data:{n:42}}}})
  check.deepEqual(p.status,{mode:'persistent',serial:2,newer:['a']})
  check.deepEqual(JSON.parse(disk.getItem(key+'before')),row)
  check.deepEqual(p.offer().sections,{...sections,b:{version:1,data:{n:42}}})
}
console.log('progress ok')
