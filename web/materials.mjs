// Decompress textures and generate mips off the presentation worker.
// The parent supplies a verified WebAssembly.Module. No filesystem or network calls.
import {initSync, prepare_tile, prepare_background, prepare_virtual_page} from './player.js'
let wasm
self.onmessage=({data})=>{
  const {module,id,bytes,background,virtual,edge}=data
  if(module){wasm=initSync({module});return}
  try{
    // A virtual page yields only the masked tiles, block-encoded for the device.
    const tile=virtual?prepare_virtual_page(bytes,virtual.mask,virtual.format):background?prepare_background(bytes):prepare_tile(bytes,edge)
    postMessage({id,tile,bytes:wasm.memory.buffer.byteLength},[tile.buffer])
  }catch(e){postMessage({id,error:String(e)})}
}
