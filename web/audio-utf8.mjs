// AudioWorkletGlobalScope can lack the UTF-8 codecs expected by generated
// wasm-bindgen glue. Supply only missing constructors in this isolated realm.
if(typeof globalThis.TextEncoder==='undefined'){
  globalThis.TextEncoder=class{
    encode(text=''){
      const bytes=[]
      for(const char of text){
        let n=char.codePointAt(0)
        if(n>=0xd800&&n<=0xdfff)n=0xfffd
        if(n<128)bytes.push(n)
        else if(n<2048)bytes.push(192|(n>>6),128|(n&63))
        else if(n<65536)bytes.push(224|(n>>12),128|((n>>6)&63),128|(n&63))
        else bytes.push(240|(n>>18),128|((n>>12)&63),128|((n>>6)&63),128|(n&63))
      }
      return Uint8Array.from(bytes)
    }
  }
}
if(typeof globalThis.TextDecoder==='undefined'){
  globalThis.TextDecoder=class{
    decode(view=new Uint8Array()){
      const bytes=view instanceof Uint8Array?view:new Uint8Array(view.buffer??view,view.byteOffset,view.byteLength)
      let s=''
      for(let i=0;i<bytes.length;){
        const b=bytes[i++]
        if(b<128){s+=String.fromCharCode(b);continue}
        const k=b<194||b>=245?0:b<224?1:b<240?2:3
        let value=b&[0,31,15,7][k]
        if(!k||i+k>bytes.length)throw Error('invalid UTF-8 from player')
        for(let j=0;j<k;j++){
          const c=bytes[i++]
          if((c&192)!==128)throw Error('invalid UTF-8 continuation')
          value=(value<<6)|(c&63)
        }
        s+=String.fromCodePoint(value)
      }
      return s
    }
  }
}
