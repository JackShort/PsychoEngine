// Exercise the exact packet and pure Wasm interface outside a project.
// Trusted local test inputs only. Host fuel, file grants and revision checks
// remain the responsibility of plugin.cook in the pinned SDK.
import {readFileSync} from "node:fs"
import {createHash} from "node:crypto"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
const sha=b=>createHash("sha256").update(b).digest("hex")
const json=b=>JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(b))
const encoded=x=>Buffer.from(JSON.stringify(x))
const MiB=1048576

export function buildHarness(folder){
  const data=readFileSync(join(folder,"bin/cook.wasm"))
  const module=new WebAssembly.Module(data)
  assert.equal(WebAssembly.Module.imports(module).length,0)
  const tools=json(readFileSync(join(folder,"cook/tools.json")))
  return (method,args={},documents={},rawOutput=null)=>{
    assert.ok(Object.hasOwn(tools,method),"Unregistered method "+method)
    const tool=tools[method], inputs=tool.inputs||["application/json"]
    const blobs=[],meta={version:1,method,args,files:[]}
    assert.ok(Object.keys(documents).length<=8)
    for(const [id,value] of Object.entries(documents)){
      const raw=value?.mime&&Buffer.isBuffer(value.data)
      const mime=raw?value.mime:"application/json"
      const body=raw?value.data:encoded(value)
      assert.ok(inputs.includes(mime),mime+" denied")
      meta.files.push({id,mime,bytes:body.length,sha256:sha(body)})
      blobs.push(body)
    }
    const header=encoded(meta),prefix=Buffer.alloc(4)
    prefix.writeUInt32LE(header.length)
    const packet=Buffer.concat([prefix,header,...blobs])
    assert.ok(packet.length<=32*MiB && header.length<=MiB)
    const {memory,alloc,cook}=new WebAssembly.Instance(module,{}).exports
    const t=performance.now(), ptr=alloc(packet.length)>>>0
    new Uint8Array(memory.buffer,ptr,packet.length).set(packet)
    const out=BigInt.asUintN(64,cook(ptr,packet.length))
    const pos=Number(out&0xffffffffn), size=Number(out>>32n)
    assert.ok(size>=4&&size<=32*MiB&&pos+size<=memory.buffer.byteLength)
    const bytes=Buffer.from(memory.buffer,pos,size)
    const n=bytes.readUInt32LE()
    assert.ok(n<=MiB&&n+4<=size)
    const h=json(bytes.subarray(4,n+4))
    assert.equal(h.version,1)
    if(h.error)throw Error(h.error)
    assert.ok(h.report&&typeof h.report==="object"&&!Array.isArray(h.report))
    let offset=4+n
    const files=Object.create(null),hashes=Object.create(null)
    assert.ok(Array.isArray(h.files)&&h.files.length<=8)
    for(const item of h.files){
      assert.ok((tool.outputs||["application/json"]).includes(item.mime))
      assert.ok(!Object.hasOwn(files,item.id))
      assert.ok(Number.isSafeInteger(item.bytes)&&item.bytes>0&&offset+item.bytes<=size)
      const b=bytes.subarray(offset,offset+item.bytes)
      hashes[item.id]=sha(b)
      if(rawOutput)rawOutput.set(item.id,{mime:item.mime,data:Buffer.from(b)})
      files[item.id]=item.mime==="application/json"?json(b):{mime:item.mime,data:Buffer.from(b)}
      offset+=item.bytes
    }
    assert.equal(offset,size)
    const pages=memory.buffer.byteLength/65536
    assert.ok(pages<=(tool.limits?.memoryPages||1024))
    return {report:h.report,files,hashes,bytes:size,pages,ms:performance.now()-t}
  }
}

if(process.argv[1]&&pathToFileURL(resolve(process.argv[1])).href===import.meta.url){
  const [folder,method="describe",params="{}",...files]=process.argv.slice(2)
  const args=params.startsWith("@")?json(readFileSync(params.slice(1))):JSON.parse(params)
  const run=buildHarness(folder)
  const docs=Object.create(null)
  for(const item of files){
    const index=item.indexOf("="),id=item.slice(0,index),path=item.slice(index+1)
    assert.ok(index>0&&!Object.hasOwn(docs,id),"Supply distinct id=file pairs")
    // Use the exact bytes emitted by the published create example. Going
    // through JS Number would change some decimal spellings and file hashes.
    if(path===":create"){
      const product=new Map()
      const catalog=json(readFileSync(join(folder,"cook/tools.json")))
      run("create",catalog.create.example||{},{},product)
      assert.ok(product.has(id),"create did not emit "+id)
      docs[id]=product.get(id)
      continue
    }
    const mime=path.endsWith(".wav")?"audio/wav":path.endsWith(".png")?"image/png":path.endsWith(".bin")?"application/octet-stream":null
    const data=readFileSync(path)
    docs[id]=mime?{mime,data}:json(data)
  }
  const result=run(method,args,docs)
  process.stdout.write(JSON.stringify(result)+"\n")
}
