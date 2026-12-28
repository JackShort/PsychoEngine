// Decompress textures, generate mips and encode blocks off the presentation worker.
// The parent supplies a verified 0-import Venom WebAssembly.Module. No filesystem or network calls.
import {initSync, prepare_tile, prepare_background, prepare_virtual_page, encode_blocks} from './player.js'
let wasm
self.onmessage=({data})=>{
  const {module,id,bytes,background,virtual,encode,format,edge}=data
  if(module){wasm=initSync({module});return}
  // Only previously cached pages go back. One-use and ordinary material
  // jobs can release the source here as soon as decoding completes.
  const source=data.borrowed ? bytes : undefined
  try{
    // Both kinds of map come back block-encoded for the device, a virtual page
    // with only the masked tiles, or raw RGBA8 blocks via `encode`.
    const tile=encode
      ?encode_blocks(encode.format,bytes,encode.width,encode.height)
      :virtual?prepare_virtual_page(bytes,virtual.mask,virtual.format)
      :background?prepare_background(bytes)
      :prepare_tile(bytes,format,edge)
    const transfers=[tile.buffer]
    if(source)transfers.push(source.buffer)
    postMessage({id,tile,source,bytes:wasm.memory.buffer.byteLength},transfers)
  }catch(e){postMessage({id,error:String(e),source},source?[source.buffer]:[])}
}
