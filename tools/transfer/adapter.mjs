// Loaded on demand by static hosts. The decoder is compiled separately
// because the application Wasm can itself require this transfer.
function moduleBytes(text) {
  if (Uint8Array.fromBase64) return Uint8Array.fromBase64(text)
  const s = atob(text), out = new Uint8Array(s.length)
  for (let i = 0; i < out.length; ++i) out[i] = s.charCodeAt(i)
  return out
}
const module = await WebAssembly.compile(moduleBytes('VENOM_TRANSFER_WASM'))
let live
const maximum = 512 * 1024 * 1024
const bad = () => { throw Error('Unsupported game transfer') }

// The caller verifies the stream pin before entry and the plain pin after
// return. The compiled engine owns the output limit and all format decisions.
export function unpack(bytes, size) {
  if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > maximum ||
      !Number.isSafeInteger(size) || size <= 0 || size > maximum) bad()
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
    const output = new Uint8Array(size)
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
