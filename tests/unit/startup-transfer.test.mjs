// Reference encoder checks. Real game entries are checked by startup-fallback.
import assert from 'node:assert/strict'
import test from 'node:test'
import {brotliCompressSync,brotliDecompressSync,constants} from 'node:zlib'
import {unpack} from '../runtime/transfer-player.mjs'

function encode(plain,q,postfix=0) {
  return brotliCompressSync(plain,{params:{
    [constants.BROTLI_PARAM_QUALITY]:q,
    [constants.BROTLI_PARAM_LGWIN]:22,
    [constants.BROTLI_PARAM_NPOSTFIX]:postfix,
    [constants.BROTLI_PARAM_NDIRECT]:3<<postfix
  }})
}
test('literal, copy and raw paths reproduce binary buffers',()=>{
  for(const n of [1,31,127,310,5000,40000,200001]) {
    const plain=Buffer.alloc(n)
    for(let i=0;i<n;++i) plain[i]=((i%7)+((i>>8)&3))*19
    for(const q of [2,8,10,11]){
      const bytes=encode(plain,q,n%4)
      assert.ok(plain.equals(unpack(bytes,n)))
    }
  }
})
test('uncompressed blocks and long distance history',()=>{
  let state=0x32bafa77
  const raw=Buffer.alloc(30000)
  for(let i=0;i<raw.length;i++) {
    state^=state<<13
    state^=state>>>17
    state^=state<<5
    raw[i]=state>>>24
  }
  assert.ok(raw.equals(unpack(encode(raw,8),raw.length)))
  const run=Buffer.alloc(41000)
  for(let i=0;i<run.length;i++) run[i]=240+(raw[i%raw.length]&15)
  const repeated=Buffer.concat([run,run,run])
  for(let p=0;p<4;p++)assert.ok(repeated.equals(unpack(encode(repeated,8,p),repeated.length)))
})
test('size, truncation and trailing bytes are guarded across dictionary and ordinary streams',()=>{
  const src=Buffer.alloc(50000,77)
  const encoded=encode(src,8)
  assert.ok(src.equals(unpack(encoded,src.length)))
  for(const bad of [0,-1,NaN,32.75,src.length+1,src.length-1,512*1024*1024+1])
    assert.throws(()=>unpack(encoded,bad))
  for(let i=0;i<encoded.length;i++) assert.throws(()=>unpack(encoded.subarray(0,i),src.length))
  const altered=Buffer.from(encoded)
  altered[0]^=1
  assert.throws(()=>unpack(altered,src.length))
  assert.throws(()=>unpack(Buffer.concat([encoded,Buffer.of(0)]),src.length))
  // The RFC static dictionary is part of an independent Brotli stream.
  const text=Buffer.from('compression algorithm transformation structured dictionary')
  const dictionary=Buffer.from('GzkA4KVAyPoQYISBRqpML78UaSyDcpEB','base64')
  assert.ok(text.equals(brotliDecompressSync(dictionary)))
  assert.ok(text.equals(unpack(dictionary,text.length)))
  assert.throws(()=>unpack(dictionary,text.length-1))
  assert.throws(()=>unpack(dictionary.subarray(0,-1),text.length))
  assert.throws(()=>unpack(Buffer.concat([dictionary,Buffer.of(0)]),text.length))
  // A refused stream must not poison the next successful request.
  assert.ok(text.equals(unpack(dictionary,text.length)))
})
