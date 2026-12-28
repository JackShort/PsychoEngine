// An instrumentation shim on the verified entry point. Never emitted in a game.
import fs from 'node:fs/promises'
import path from 'node:path'
import {createHash,randomBytes} from 'node:crypto'
import {registerGameTap} from './audio-worklet.mjs'
import {installGameAudio} from './audio-page.mjs'

export function audioHook(manifest){
  const player=manifest.files['player_bg.wasm']
  const worklet='('+registerGameTap.toString()+')()'
  return '\n;('+installGameAudio.toString()+')(\n'+
    '()=>typeof audio!=="undefined"?audio:null,'+
    'import.meta.url,'+JSON.stringify(worklet)+','+
    JSON.stringify({sha256:player?.sha256,worklet:!!manifest.files['audio-worklet.mjs']})+')\n'
}

export function audioHost(page,config){
  let controls=Promise.resolve()
  const receipts=new Map()
  const folder=path.dirname(config.socket)
  const files=new Set()
  const discard=async file=>{
    if(file&&files.delete(file))await fs.unlink(file).catch(()=>{})
  }
  // Keep a long capture off both JSON channels. Only one chunk at a time is
  // converted for Playwright. The engine checks the sample count and digest.
  const capture=async(op,args,destination)=>{
    const handle=await page.evaluateHandle(packet=>globalThis.__developmentAudio(packet),{op,args})
    try{
      const meta=await handle.evaluate(({pcm,...status})=>status)
      if(!meta.available)return meta
      const length=await handle.evaluate(({pcm})=>pcm?.byteLength)
      if(!Number.isSafeInteger(length)||length<8||length!==meta.frames*8||
         length>Math.max(meta.sampleRate,48000)*600*8)throw Error('Invalid live PCM')
      const name='pcm_'+randomBytes(16).toString('hex')
      const file=destination||path.join(folder,name)
      const output=await fs.open(file,'wx',0o600)
      const hash=createHash('sha256')
      try{
        for(let i=0;i<length;i+=786432){
          const data=await handle.evaluate(({pcm},at)=>{
            const part=pcm.subarray(at,at+786432)
            if(typeof part.toBase64==='function')return part.toBase64()
            let str=''
            for(let j=0;j<part.length;j+=16384)str+=String.fromCharCode(...part.subarray(j,j+16384))
            return btoa(str)
          },i)
          const bytes=Buffer.from(data,'base64')
          if(bytes.length!==Math.min(786432,length-i))throw Error('Incomplete live PCM')
          await output.writeFile(bytes)
          hash.update(bytes)
        }
      }catch(err){
        await fs.unlink(file).catch(()=>{})
        throw err
      }finally{await output.close()}
      if(destination)return meta
      files.add(file)
      return {...meta,pcmFile:name,pcmSha256:hash.digest('hex')}
    }finally{await handle.dispose()}
  }
  const invoke=async(op,args)=>{
    if(op==='audioCapture')return capture(op,args)
    let media
    if(args.candidate){
      const {preview,bytes,sha256}=args.candidate
      if(!/^aud_[a-f0-9]{32}$/.test(preview)||!Number.isSafeInteger(bytes)||bytes<=0||bytes>128*1024*1024)throw Error('Invalid preview')
      const file=path.join(path.dirname(config.socket),preview)
      const raw=await fs.readFile(file)
      if(raw.byteLength!==bytes||createHash('sha256').update(raw).digest('hex')!==sha256)
        throw Error('Preview content changed')
      media=raw.toString('base64')
    }
    return page.evaluate(packet=>globalThis.__developmentAudio(packet),{op,args,media})
  }
  const dispatch=async(op,args,destination)=>{
    if(op==='audioTap')return capture(op,args,destination)
    if(op==='audio'||op==='audioPrepare')return invoke(op,args)
    if(op!=='detach'&&(!config.controls||!args.requestKey))throw Error('Control attachment required')
    const key=JSON.stringify([op,args.attachment,args.requestKey])
    if(receipts.has(key))return receipts.get(key)
    const next=controls.then(()=>invoke(op,args))
    controls=next.catch(()=>{})
    if(op!=='detach'){
      receipts.set(key,next)
      if(receipts.size>8){
        const oldest=receipts.keys().next().value
        receipts.get(oldest).then(r=>r?.pcmFile&&discard(path.join(folder,r.pcmFile))).catch(()=>{})
        receipts.delete(oldest)
      }
      next.catch(()=>receipts.delete(key))
    }
    return next
  }
  dispatch.close=()=>Promise.all([...files].map(discard))
  return dispatch
}
