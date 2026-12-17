// Decompress textures and generate mips off the presentation worker.
// The parent supplies a verified WebAssembly.Module. No filesystem or network calls.
import {initSync, prepare_tile} from './player.js'
let wasm
self.onmessage=({data})=>{
  const {module,id,bytes}=data
  if(module){wasm=initSync({module});return}
  try{
    const tile=prepare_tile(bytes)
    postMessage({id,tile,bytes:wasm.memory.buffer.byteLength},[tile.buffer])
  }catch(e){postMessage({id,error:String(e)})}
}
