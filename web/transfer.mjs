const maximum = 512 * 1024 * 1024
const bad = () => { throw Error('Unsupported game transfer') }

// The caller verifies the stream pin before entry and the plain pin after
// return. The compiled engine owns the output limit and all format decisions.
export function bindTransfer(module) {
  if (WebAssembly.Module.imports(module).length) bad()
  let live = new WebAssembly.Instance(module).exports
  if (!(live.memory?.buffer instanceof ArrayBuffer)) bad()
  const calls = {blood_alloc: 2, blood_free: 2, pe_decode: 3, pe_read: 4, pe_release: 1}
  for (const [name, arity] of Object.entries(calls)) {
    if (typeof live[name] !== 'function' || live[name].length !== arity) bad()
  }
  return function unpack(bytes, size, into = undefined) {
    if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > maximum ||
        !Number.isSafeInteger(size) || size <= 0 || size > maximum) bad()
    // A foundation reader may already own the exact destination range.
    // Reject aliasing before decoding and leave neighboring ranges untouched.
    if (into !== undefined && (!(into instanceof Uint8Array) ||
        into.byteLength !== size || into.buffer === bytes.buffer)) bad()
    const e = live ??= new WebAssembly.Instance(module).exports
    const chunk = Math.min(size, 256 * 1024)
    let handle, src, dst
    try {
      src = e.blood_alloc(bytes.length, 16) >>> 0
      if (!src) bad()
      new Uint8Array(e.memory.buffer, src, bytes.length).set(bytes)
      handle = e.pe_decode(src, bytes.length, size)
      if (!handle) bad()
      e.blood_free(src, bytes.length)
      src = 0
      dst = e.blood_alloc(chunk, 16) >>> 0
      if (!dst) bad()
      const output = into ?? new Uint8Array(size)
      for (let at = 0; at < size; at += chunk) {
        const n = Math.min(chunk, size - at)
        if (e.pe_read(handle, at, dst, n) !== n) bad()
        output.set(new Uint8Array(e.memory.buffer, dst, n), at)
      }
      return output
    } catch (error) {
      // A trapped allocator may no longer be usable. Discard this instance.
      live = null
      throw error
    } finally {
      if (live) {
        if (dst) e.blood_free(dst, chunk)
        if (handle) e.pe_release(handle)
        if (src) e.blood_free(src, bytes.length)
        // Wasm memory does not shrink. Keep the common small page arena,
        // but release a large startup allocation before the first frame.
        if (e.memory.buffer.byteLength > 32 * 1024 * 1024) live = null
      }
    }
  }
}
