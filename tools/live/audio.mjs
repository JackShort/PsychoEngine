// An instrumentation shim on the verified entry point. Never emitted in a game.
import fs from 'node:fs/promises'
import path from 'node:path'
import {createHash} from 'node:crypto'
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
  const invoke=async(op,args)=>{
    let media
    if(args.candidate){
      const {preview,bytes,sha256}=args.candidate
      if(!/^aud_[a-f0-9]{32}$/.test(preview)||bytes>8*1024*1024)throw Error('Invalid preview')
      const file=path.join(path.dirname(config.socket),preview)
      const raw=await fs.readFile(file)
      if(raw.byteLength!==bytes||createHash('sha256').update(raw).digest('hex')!==sha256)
        throw Error('Preview content changed')
      media=raw.toString('base64')
    }
    return page.evaluate(packet=>globalThis.__developmentAudio(packet),{op,args,media})
  }
  return async(op,args)=>{
    if(op==='audio'||op==='audioPrepare'||op==='audioTap')return invoke(op,args)
    if(op!=='detach'&&(!config.controls||!args.requestKey))throw Error('Control attachment required')
    const key=JSON.stringify([op,args.attachment,args.requestKey])
    if(receipts.has(key))return receipts.get(key)
    const next=controls.then(()=>invoke(op,args))
    controls=next.catch(()=>{})
    if(op!=='detach'){
      receipts.set(key,next)
      if(receipts.size>8)receipts.delete(receipts.keys().next().value)
      next.catch(()=>receipts.delete(key))
    }
    return next
  }
}
