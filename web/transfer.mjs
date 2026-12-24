// Fallback for a static host with no HTTP Brotli negotiation. Decode only the
// engine's bounded RFC 7932 streams (22-bit window, no shared dictionary or
// metadata). The worker checks the encoded SHA-256 before entering this code
// and the complete original SHA-256 before using any output.
const maximum = 512 * 1024 * 1024
const bad = () => { throw Error('Unsupported game transfer') }
function ranges(start, bits) {
  const base = bits.map(width => {
    const offset = start
    start += 1 << width
    return offset
  })
  return {base,bits}
}
const block = ranges(1, [2,2,2,2,3,3,3,3,4,4,4,4,5,5,5,5,6,6,7,8,9,10,11,12,13,24])
const insert = ranges(0, [0,0,0,0,0,0,1,1,2,2,3,3,4,4,5,5,6,7,8,9,10,12,14,24])
const copy = ranges(2, [0,0,0,0,0,0,0,0,1,1,2,2,3,3,4,4,5,5,6,7,8,9,10,24])
const insertGroup = [0,0,0,0,8,8,0,16,8,16,16]
const copyGroup = [0,8,0,8,0,8,16,0,16,8,16]
const order = [1,2,3,4,0,5,17,6,16,7,8,9,10,11,12,13,14,15]

// Literal contexts use only the most recent two bytes. The ASCII classes
// describe whitespace, punctuation, digits and the case of vowels/consonants.
function utf8(b) {
  const s = String.fromCharCode(b)
  if (b >= 128) return (b >= 192 ? 2 : 0) + (b & 1)
  const c = b < 32 || b === 127 ? +'\t\n\r'.includes(s)
    : b === 32 ? 2 : '"\''.includes(s) ? 4 : s === '%' ? 5
    : '(<[{'.includes(s) ? 6 : ')>]}'.includes(s) ? 7
    : ',;:'.includes(s) ? 8 : s === '.' ? 9 : s === '=' ? 10
    : b >= 48 && b <= 57 ? 11
    : b >= 65 && b <= 90 ? ('AEIOU'.includes(s) ? 12 : 13)
    : b >= 97 && b <= 122 ? ('aeiou'.includes(s) ? 14 : 15) : 3
  return c << 2
}
function utf8Prior(b) {
  if (b >= 127) return b >= 224 ? 2 : 0
  if (b >= 97 && b <= 122) return 3
  if ((b >= 65 && b <= 90) || (b >= 48 && b <= 57)) return 2
  return +(b > 32)
}
function signed(b) {
  return b === 0 ? 0 : b < 16 ? 1 : b < 64 ? 2 : b < 128 ? 3
    : b < 192 ? 4 : b < 240 ? 5 : b < 255 ? 6 : 7
}
const recent = new Uint8Array(1024)
const prior = new Uint8Array(1024)
for (let b = 0; b < 256; ++b) {
  recent[b] = b & 63
  recent[b + 256] = b >> 2
  recent[b + 512] = utf8(b)
  prior[b + 512] = utf8Prior(b)
  recent[b + 768] = signed(b) << 3
  prior[b + 768] = signed(b)
}

export function unpack(bytes, size) {
  if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > maximum ||
      !Number.isSafeInteger(size) || size <= 0 || size > maximum) bad()
  const limit = bytes.length * 8
  let bit = 0, budget = 128 * 1024 * 1024, blocks = 0
  function peek() {
    const i = Math.floor(bit / 8)
    return (bytes[i] | bytes[i+1]<<8 | bytes[i+2]<<16 | bytes[i+3]<<24) >>> (bit & 7)
  }
  function read(width) {
    const v = peek() & ((1 << width) - 1)
    bit += width
    if (bit > limit) bad()
    return v
  }
  function align() { if (read((-bit) & 7)) bad() }
  function count() {
    if (!read(1)) return 1
    const n = read(3)
    return 1 + (1 << n) + read(n)
  }
  function length(range, index) { return range.base[index] + read(range.bits[index]) }
  function symbol(table) {
    const code = table[peek() & (table.length-1)]
    bit += code & 15
    if (bit > limit) bad()
    return code >>> 4
  }

  // Canonical codes, in the bit order consumed by the stream. Each entry
  // packs a symbol and its bit count. Single-symbol alphabets use no bits.
  function codes(widths) {
    let max = 0, symbols = 0, only = 0
    for (let i=0; i<widths.length; ++i) {
      if (!widths[i]) continue
      max = Math.max(max,widths[i])
      only = i
      ++symbols
    }
    if (!symbols || max > 15) bad()
    if (symbols === 1) return Uint16Array.of(only<<4)
    const capacity = 1 << max
    budget -= capacity
    if (budget < 0) bad()
    const table = new Uint16Array(capacity)
    let code = 0
    for (let n=1; n<=max; ++n) {
      code <<= 1
      for (let i=0; i<widths.length; ++i) {
        if (widths[i] !== n) continue
        if (code >= (1<<n)) bad()
        let rev = 0
        for (let k=0; k<n; ++k) rev = rev<<1 | ((code >>> k)&1)
        for (let j=rev; j<capacity; j+=1<<n) table[j] = i<<4 | n
        ++code
      }
    }
    if (code !== capacity) bad()
    return table
  }
  function tree(alphabet) {
    const first = read(2)
    const widths = new Uint8Array(alphabet)
    if (first === 1) {
      const ids = Array.from({length: read(2)+1}, () => read(32-Math.clz32(alphabet-1)))
      const lens = ids.length <= 2 ? [1,1] : ids.length === 3 ? [1,2,2]
        : read(1) ? [1,2,3,3] : [2,2,2,2]
      for (let i=0; i<ids.length; ++i) {
        const index = ids[i]
        if (index >= alphabet || widths[index]) bad()
        widths[index] = lens[i]
      }
    } else {
      const meta = new Uint8Array(18)
      let free = 32
      for (let i=first; i<order.length && free>0; ++i) {
        const v = read(2)
        const n = v === 0 ? 0 : v === 1 ? 4 : v === 2 ? 3 : !read(1) ? 2 : read(1) ? 5 : 1
        meta[order[i]] = n
        if (n) free -= 32 >> n
      }
      const book = codes(meta)
      free = 1<<15
      let at=0, previous=8, run=0, repeated=0
      while (free > 0 && at < alphabet) {
        const v = symbol(book)
        let n = v, amount = 1
        if (v < 16) {
          run = 0
          if (v) previous = v
        } else {
          n = v === 16 ? previous : 0
          const extra = v - 14
          const old = repeated === n ? run : 0
          repeated = n
          run = (old ? (old-2)<<extra : 0) + 3 + read(extra)
          amount = run - old
        }
        if (amount <= 0 || at+amount > alphabet) bad()
        widths.fill(n,at,at+amount)
        at += amount
        if (n) free -= amount * (32768>>n)
      }
      if (free !== 0) bad()
    }
    return codes(widths)
  }
  function groups() {
    const n = count()
    if (n === 1) return {n, next: () => 0}
    const types = tree(n+2), lengths = tree(26)
    let prev=1, current=0, left=length(block,symbol(lengths))
    return {n, next() {
      if (!left) {
        const v = symbol(types)
        const next = v === 0 ? prev : v === 1 ? current + 1 : v - 2
        prev = current
        current = next % n
        left = length(block,symbol(lengths))
      }
      --left
      return current
    }}
  }
  function contexts(size) {
    const n = count()
    const map = new Uint8Array(size)
    if (n > 1) {
      const r = read(1) ? read(4)+1 : 0
      const t = tree(n+r)
      let i=0
      while (i < size) {
        const v = symbol(t)
        if (v > r) map[i++] = v-r
        else i += (1 << v) + read(v)
      }
      if (i !== size) bad()
      if (read(1)) {
        const list = Uint8Array.from({length:n}, (_,i) => i)
        for (let j=0; j<size; ++j) {
          const p = map[j]
          if (!p) map[j] = list[0]
          else {
            map[j] = list[p]
            list.copyWithin(1,0,p)
            list[0] = map[j]
          }
        }
      }
    }
    return {n,map}
  }
  if (read(4) !== 11) bad()
  const out = new Uint8Array(size)
  let pos = 0
  const history = [4,11,15,16]
  let last = false
  while (!last) {
    if (++blocks > 32768) bad()
    last = !!read(1)
    if (last && read(1)) break
    const digits = read(2)+4
    if (digits === 7) bad()
    const end = pos + read(digits*4)+1
    if (end > size) bad()
    if (!last && read(1)) {
      align()
      const from = Math.floor(bit / 8)
      bit += (end-pos)*8
      if (bit > limit) bad()
      out.set(bytes.subarray(from,Math.floor(bit / 8)),pos)
      pos = end
      continue
    }
    const literals=groups(), commands=groups(), distances=groups()
    const postfix=read(2), direct=read(4)<<postfix
    const mode=Uint16Array.from({length:literals.n}, () => read(2)<<8)
    const literal=contexts(literals.n*64), distance=contexts(distances.n*4)
    const lit=Array.from({length:literal.n}, () => tree(256))
    const cmd=Array.from({length:commands.n}, () => tree(704))
    const dst=Array.from({length:distance.n}, () => tree(16 + direct + (48<<postfix)))
    while (pos < end) {
      const c = symbol(cmd[commands.next()])
      const run = length(insert,insertGroup[c>>6]+((c>>3)&7))
      const len = length(copy,copyGroup[c>>6]+(c&7))
      if (pos+run > end) bad()
      for (let i=0; i<run; ++i) {
        const group = literals.next(), m = mode[group]
        const ctx = recent[m+(out[pos-1]||0)] | prior[m+(out[pos-2]||0)]
        out[pos++] = symbol(lit[literal.map[64*group+ctx]])
      }
      if (pos === end) break
      const d = c < 128 ? 0 : symbol(dst[distance.map[4*distances.next()+Math.min(3,len-2)]])
      let offset
      if (d < 4) offset = history[d]
      else if (d < 16) offset = history[+(d>=10)] + (d&1 ? 1 : -1) * (1 + (((d-4)%6)>>1))
      else if (d < 16+direct) offset = d-15
      else {
        const value = d-16-direct, high = value >> postfix
        const low = value & ((1<<postfix)-1), n = (high>>1)+1
        offset = 1 + direct + low + ((((2+(high&1))<<n)-4+read(n)) << postfix)
      }
      if (offset < 1 || offset > pos || offset > (1<<22)-16 || pos+len > end) bad()
      if (d) {
        history[3] = history[2]
        history[2] = history[1]
        history[1] = history[0]
        history[0] = offset
      }
      const stop = pos+len
      for (; pos<stop; ++pos) out[pos] = out[pos-offset]
    }
  }
  align()
  if (pos !== size || bit !== limit) bad()
  return out
}
