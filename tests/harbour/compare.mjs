// Compare public ledgers from two independent web exports. Each checkpoint
// must match that export's own native digest, even across schema revisions.
import assert from "node:assert/strict"
import {readFile,writeFile} from "node:fs/promises"
import {pathToFileURL} from "node:url"
import {resolve} from "node:path"
import {createHash} from "node:crypto"
import {isDeepStrictEqual as same} from "node:util"

const hash=v=>createHash("sha256").update(v).digest("hex")
const json=async f=>JSON.parse(await readFile(f,"utf8"))
const ordered=row=>Array.isArray(row)?row.map(ordered):
 row&&typeof row==="object"?Object.fromEntries(Object.keys(row).sort().map(k=>[k,ordered(row[k])])):row
const label=obj=>hash(JSON.stringify(ordered(obj)))
async function open(folder){
  const web=resolve(folder,"web")
  const route=await json(resolve(folder,"route.json"))
  const manifest=await json(resolve(web,"manifest.json"))
  assert.equal(route.build,manifest.build)
  const root=resolve(web,"app-"+route.build)
  const checked=async n=>{
    const bytes=await readFile(resolve(root,n))
    assert.equal(hash(bytes),manifest.files[n].sha256)
    return bytes
  }
  await checked("player.js")
  const {Game,initSync}=await import(pathToFileURL(resolve(root,"player.js")))
  const module=await checked("player_bg.wasm")
  initSync({module})
  const text=(await checked("world.json")).toString()
  const game=new Game(text,await checked("orders.psbc"))
  game.reset(JSON.parse(text).game.seed,0)
  for(const c of route.commands)game.command(JSON.stringify(c))
  return {game,route,release:{build:manifest.build,player:hash(module),
    lock:Object.fromEntries(Object.entries(route.lock).map(([id,v])=>[id,v.sha256]))}}
}
function sample(side,i){
  const {game,route}=side,target=route.checkpoints[i]
  assert.ok(game.tick()<target.tick)
  game.advance(target.tick-game.tick())
  assert.equal(game.tick(),target.tick)
  const digest=game.digest()
  assert.equal(digest,target.digest,"Mismatch within "+route.build+" tick "+target.tick)
  return {digest,ledger:JSON.parse(game.ledger())}
}
function differences(lhs,rhs,output=[],keys=[]){
  if(same(lhs,rhs))return output
  if(lhs&&rhs&&typeof lhs==="object"&&typeof rhs==="object"&&keys.length<8&&
     !Array.isArray(lhs)&&!Array.isArray(rhs)){
    for(const k of [...new Set(Object.keys(lhs).concat(Object.keys(rhs)))].sort()){
      differences(lhs[k],rhs[k],output,[...keys,k])
    }
  }else{
    const describe=x=>x===undefined?null:{sha256:label(x),type:Array.isArray(x)?"array":typeof x,
                                            length:Array.isArray(x)||typeof x==="string"?x.length:null}
    const row={keys,earlier:describe(lhs),later:describe(rhs)}
    if(keys.includes("channels")&&keys.at(-1)==="data"&&typeof lhs==="string"&&typeof rhs==="string"){
      const a=Buffer.from(lhs,"base64"),b=Buffer.from(rhs,"base64")
      const differences=[]
      for(let i=0;i<Math.max(a.length,b.length);i++){
        if(a[i]!==b[i])differences.push(i)
      }
      row.bytes={earlier:a.length,later:b.length,count:differences.length,offsets:differences.slice(0,48)}
    }
    output.push(row)
  }
  return output
}

const [base,next,path]=process.argv.slice(2)
if(!path)throw Error("Supply two exported Harbour route folders and a fresh output filename")
const left=await open(base),right=await open(next)
const report={earlier:left.release,later:right.release,records:[]}
try{
  const ticks=book=>book.checkpoints.map(r=>r.tick)
  assert.deepEqual(ticks(left.route),ticks(right.route))
  for(const [i,tick]of ticks(left.route).entries()){
    const a=sample(left,i),b=sample(right,i)
    const delta=differences(a.ledger,b.ledger)
    report.records.push({tick,earlier:a.digest,later:b.digest,
      sameDigest:a.digest===b.digest,sameScript:same(a.ledger.play?.state,b.ledger.play?.state),
      samePhysics:same(a.ledger.play?.physics,b.ledger.play?.physics),delta})
  }
}finally{left.game.free();right.game.free()}
const fields=[...new Set(report.records.flatMap(x=>x.delta.map(d=>d.keys.join("."))))]
const count=field=>report.records.filter(row=>row[field]).length
report.summary={samples:report.records.length,sameDigest:count("sameDigest"),sameScript:count("sameScript"),
                samePhysics:count("samePhysics"),fields}
await writeFile(path,JSON.stringify(report,null,2)+"\n",{flag:"wx"})
console.log(report.summary)
