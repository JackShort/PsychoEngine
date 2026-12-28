// Browser binding for the import-free engine codec. Keep a compiled module,
// never the grow-only memory of the largest transfer. The caller authenticates
// both the encoded input and the exact decoded result against manifest pins.
const bad = () => { throw Error('Unsupported game transfer') }
export function bindTransfer(module) {
  if (WebAssembly.Module.imports(module).length) bad()
  return function unpack(bytes, size, into=undefined) {
    if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > 536870912 ||
        !Number.isSafeInteger(size) || size <= 0 || size > 536870912) bad()
    if (into !== undefined && (!(into instanceof Uint8Array) || into.byteLength !== size || into.buffer === bytes.buffer)) bad()
    try {
      const e = new WebAssembly.Instance(module).exports
      const p = e.pe_transfer_prepare(bytes.length,size) >>> 0
      if (!p) bad()
      try {
        new Uint8Array(e.memory.buffer,p,bytes.length).set(bytes)
        const first = e.pe_transfer_unpack() >>> 0
        if (!first) bad()
        const out = into ?? new Uint8Array(size)
        out.set(new Uint8Array(e.memory.buffer,first,size))
        return out
      } finally { e.pe_transfer_release() }
    } catch { bad() }
  }
}
