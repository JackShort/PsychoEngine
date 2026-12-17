// Verify a near-only foliage suffix from the shipped geometry alone.
// Usage: node tests/foliage-source.mjs old/app-ID new/app-ID prototypeName
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'

const [before,after,name]=process.argv.slice(2)
assert(before&&after&&name,'Expected old app directory, new app directory and prototype name')
const hash=b=>createHash('sha256').update(b).digest('hex')

function page(dir,row,id){
  assert(/^[a-z0-9_-]+$/i.test(row.name))
  const data=fs.readFileSync(path.join(dir,'scenery',row.name+'.mesh'))
  const word=i=>data.readUInt32LE(4*i)
  const [magic,tag,vertices,indices,count]=[0,1,2,3,4].map(word)
  assert.equal(magic,0x41525431)
  assert.deepEqual([tag,vertices,indices,count,data.length],[row.id,row.vertexCount,row.indexCount,row.clusterCount,row.bytes])
  const index=5+vertices*8
  const groups=index+indices
  const sections=[]
  for(let i=0;i<count;i++){
    const start=groups+i*12
    if(word(start+6)===id)sections.push(Array.from({length:12},(_,j)=>word(start+j)))
  }
  assert.equal(sections.length,1,'Expected a single masked prototype range')
  const section=sections[0]
  const first=section[4], ordinary=section[5], extra=section[10]>>>8
  assert(first+ordinary+extra<=indices&&ordinary%3===0&&extra%3===0)
  function vertex(k){
    const i=word(index+k)
    assert(i<vertices)
    return data.subarray(20+32*i,20+32*(i+1))
  }
  function faces(start,length){
    return Array.from({length:length/3},(_,i)=>[0,1,2].map(j=>vertex(start+3*i+j)))
  }
  return {hash:hash(data),section,normal:faces(first,ordinary),extra:faces(first+ordinary,extra)}
}

function inspect(root){
  const scene=JSON.parse(fs.readFileSync(path.join(root,'scenery.json')))
  const item=scene.prototypes.find(x=>x.name===name)
  assert(item,'Unknown prototype '+name)
  const low=page(root,scene.pages.find(p=>p.id===0),item.id)
  const high=page(root,scene.pages.find(p=>p.id===low.section[7]),item.id)
  return {item,low,high}
}

// Exact oriented triangle signatures include the full 32-byte vertex.
// Group triangles using UV edges, respecting material and UV scale.
const face=f=>Buffer.concat(f).toString('hex')
function corner(vertex){
  const p=[0,4,8].map(i=>vertex.readFloatLE(i)||0)
  return p.join(',')+':'+vertex.subarray(22,28).toString('hex')
}
function multiset(rows){
  const counts=new Map()
  for(const row of rows){
    const key=face(row)
    counts.set(key,(counts.get(key)??0)+1)
  }
  return counts
}
function subtract(counts,key){
  const n=counts.get(key)
  if(!n)return false
  if(n===1)counts.delete(key)
  else counts.set(key,n-1)
  return true
}
function islands(all,selected){
  const left=multiset(selected)
  const edges=new Map(), parent=all.map((_,i)=>i), active=[]
  function find(i){
    while(i!==parent[i]){
      parent[i]=parent[parent[i]]
      i=parent[i]
    }
    return i
  }
  for(const [i,row] of all.entries()){
    active.push(subtract(left,face(row)))
    const pts=row.map(corner)
    for(let k=0;k<3;k++){
      const edge=[pts[k],pts[(k+1)%3]].sort().join('/')
      if(edges.has(edge))parent[find(i)]=find(edges.get(edge))
      else edges.set(edge,i)
    }
  }
  assert.equal(left.size,0,'Near-only geometry contains a triangle absent from the resident source')
  const roots=new Set()
  for(const [i,on] of active.entries()){
    const root=find(i)
    assert.equal(on,active[root],'A UV island was only partly copied')
    if(on)roots.add(root)
  }
  return roots.size
}
const a=inspect(before),b=inspect(after)
assert.deepEqual(a.item,b.item,'Instance data changed')
assert.equal(a.high.hash,b.high.hash,'Resident geometry changed')
const strip=section=>section.map((v,k)=>k===4?0:k===10?v&255:v)
assert.deepEqual(strip(a.low.section),strip(b.low.section),'Coarse cluster data changed')
assert.deepEqual(a.low.normal.map(face),b.low.normal.map(face),'Distant/shadow geometry changed')
const difference=multiset(b.low.extra)
for(const tri of a.low.extra)assert(subtract(difference,face(tri)),'An original support face was lost')
assert(b.low.extra.length>a.low.extra.length,'No new support triangles')
assert(b.low.normal.length+b.low.extra.length<=b.high.normal.length,'Near wait exceeds detail')
const data={
  prototype:name,sourceTriangles:b.high.normal.length,
  ordinaryTriangles:b.low.normal.length,
  supportTriangles:[a.low.extra.length,b.low.extra.length],
  completeIslands:[islands(a.high.normal,a.low.extra),islands(b.high.normal,b.low.extra)],
  residentPageSha256:b.high.hash,
  foundationSha256:[a.low.hash,b.low.hash]
}
console.log(JSON.stringify(data,null,2))
