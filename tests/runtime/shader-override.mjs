// Live WGSL shader override interceptor for `pe verify --play` (`measure.mjs`).
// Injected exclusively by the Playwright test harness via `page.addInitScript` so the
// shipped `web/player.mjs` stays 100% untouched. Intercepts `GPUDevice.prototype.createShaderModule`
// across Window, module Web Workers (`runtime.mjs`), and nested GPU Submit Workers (`runtime.mjs?gpu`).
import crypto from 'node:crypto'

export const CORE_SHADER_LABEL_ALIASES = Object.freeze({
  screen: ['image formation', 'pe_post_screen', 'pe_post_tonemap'],
  main: ['visual and forward'],
  probes: ['probe traversal', 'pe_probes'],
  probe_carry: ['moved origin', 'pe_probe_carry'],
  clouds: ['volumetric clouds', 'pe-atmosphere.clouds'],
  visibility: ['visibility'],
  vis_raster: ['visibility buffer rasterizer', 'pe_vis_raster'],
  skin: ['skin diffusion', 'pe_skin_diffusion'],
  glossy: ['glossy reflections', 'pe_glossy'],
  cinema: ['linear shutter integration', 'film motion'],
  survey: ['subject coverage'],
  sun_tiles: ['parts of sun maps'],
  local_blit: ['local shadow copies'],
  gas: ['animated gas'],
  clumps: ['clumps of levels'],
  refinement: ['static cluster refinement', 'skinned cluster bounds', 'pe_refinement'],
  relocate: ['shift indices'],
  patches: ['rows that changed'],
  virtual_gather: ['virtual tile feedback'],
  radiance_cache: ['radiance cache'],
  far_stands: ['far models'],
  far_casts: ['far model shadows'],
  far_bake: ['far pictures'],
  far_proxy_shadow: ['cell shadow'],
  sim_xpbd: ['live cloth'],
  cloth_wrap: ['cloth wrapping'],
  stormresolve: ['storm resolve', 'pe-atmosphere.stormresolve'],
  stormdraw: ['storm sprites', 'pe-atmosphere.stormdraw'],
  hillaire_atmosphere: ['pe-atmosphere.hillairesky'],
  upscaler: ['pe_web_upscaler'],
  portable_ui: ['pe_portable_ui'],
  ui: ['pe_portable_ui'],
})

export const GENERIC_SHADER_STEMS = new Set(['common', 'main', 'render', 'shader', 'index', 'default'])

export function normalizeShaderTokens(raw, stripPrefix = true) {
  if (typeof raw !== 'string') return []
  let s = raw.trim().replaceAll('\\', '/')
  if (s.toLowerCase().endsWith('.wgsl')) s = s.slice(0, -5)
  s = s.replace(/([a-z0-9])([A-Z])/g, '$1_$2').toLowerCase()
  const parts = s.split(/[^a-z0-9]+/).filter(Boolean)
  if (!stripPrefix) return parts
  let i = 0
  if (parts.length > 1 && parts[0] === 'pe') i = 1
  if (parts.length - i > 1 && parts[i] === 'render') i += 1
  return parts.slice(i)
}

function normalizeText(s) {
  return typeof s === 'string' ? s.replace(/\r\n/g, '\n') : ''
}

// Mirrors `scripts/shader_texts.py::bare(text)` — core engine shaders embedded in `player_bg.wasm`
// have `//` line comments (and leading spaces before them) stripped while keeping line numbers,
// block comments (`/*OE_...*/`), and `// oe:` / `// pe-authoring-only:` directives intact.
export function stripWgslLineComments(text) {
  const src = normalizeText(text)
  const out = []
  let i = 0, deep = 0
  while (i < src.length) {
    const c0 = src.charCodeAt(i)
    const c1 = i + 1 < src.length ? src.charCodeAt(i + 1) : 0
    if (c0 === 47 && c1 === 42) { // /*
      deep++
      out.push('/*')
      i += 2
    } else if (deep > 0 && c0 === 42 && c1 === 47) { // */
      deep--
      out.push('*/')
      i += 2
    } else if (deep === 0 && c0 === 47 && c1 === 47 && !src.startsWith('// oe:', i) && !src.startsWith('// pe-authoring-only:', i)) {
      while (out.length > 0 && out[out.length - 1] === ' ') out.pop()
      const nl = src.indexOf('\n', i)
      i = nl < 0 ? src.length : nl
    } else {
      out.push(src[i])
      i++
    }
  }
  return out.join('')
}

function keyVariants(raw) {
  if (typeof raw !== 'string') return []
  const trimmed = raw.trim()
  if (!trimmed) return []
  const out = [trimmed]
  const norm = trimmed.replaceAll('\\', '/')
  const pluginMatch = /(?:^|\/)plugins\/([^/]+)\/(?:src\/)?shaders\/(.+?)(?:\.wgsl)?$/i.exec(norm)
  if (pluginMatch) {
    const [, plugin, rest] = pluginMatch
    out.push(`${plugin}/${rest}`, `pe-${plugin}.${rest}`)
    const stem = rest.split('/').pop()
    if (stem && !GENERIC_SHADER_STEMS.has(stem.toLowerCase())) out.push(stem)
  } else {
    const pkgMatch = /(?:^|\/)packages\/([^/]+)\/shaders\/(.+?)(?:\.wgsl)?$/i.exec(norm)
    if (pkgMatch) {
      const [, pkg, rest] = pkgMatch
      out.push(`${pkg}/${rest}`)
      const stem = rest.split('/').pop()
      if (stem) out.push(stem)
    } else if (norm.includes('/')) {
      const base = norm.split('/').pop()
      if (base) out.push(base)
    }
  }
  return out
}

export function matchShaderLabel(moduleLabel, override, aliases = CORE_SHADER_LABEL_ALIASES, genericStems = GENERIC_SHADER_STEMS) {
  if (typeof moduleLabel !== 'string' || !moduleLabel.trim()) return false
  const mTrim = moduleLabel.trim().toLowerCase()
  const mTok = normalizeShaderTokens(moduleLabel, true)
  const mJoined = mTok.join('_')
  const mCompact = mTok.join('')

  const rawKeys = []
  if (Array.isArray(override.targets)) {
    for (const t of override.targets) rawKeys.push(...keyVariants(t))
  }
  if (override.name) rawKeys.push(...keyVariants(override.name))
  const seen = new Set()

  for (const key of rawKeys) {
    const kTrim = key.trim().toLowerCase()
    if (!kTrim || seen.has(kTrim)) continue
    seen.add(kTrim)
    if (mTrim === kTrim) return true
    const kNoExt = kTrim.endsWith('.wgsl') ? kTrim.slice(0, -5) : kTrim
    if (mTrim === kNoExt) return true

    const kTok = normalizeShaderTokens(key, true)
    if (!kTok.length) continue
    const kJoined = kTok.join('_')
    const kCompact = kTok.join('')

    // 1. Exact normalized token sequence or camelCase-collapsed equality
    if (mJoined === kJoined || (mCompact.length >= 3 && mCompact === kCompact)) return true

    // 2. Core engine human-label aliases (e.g. `screen` -> `image formation`)
    const aliasList = aliases[kJoined] || aliases[kCompact]
    if (aliasList) {
      for (const alias of aliasList) {
        if (mTrim === alias.toLowerCase()) return true
        const aTok = normalizeShaderTokens(alias, true)
        if (aTok.length && aTok.join('_') === mJoined) return true
      }
    }

    // 3. Suffix token match on non-generic stems (e.g. `clouds` -> `pe-atmosphere.clouds`)
    const isGenericSingle = kTok.length === 1 && genericStems.has(kTok[0])
    if (!isGenericSingle && mTok.length >= kTok.length) {
      let suffixMatch = true
      const off = mTok.length - kTok.length
      for (let i = 0; i < kTok.length; i++) {
        if (mTok[off + i] !== kTok[i]) { suffixMatch = false; break }
      }
      if (suffixMatch) return true
    }
  }
  return false
}

function hasFramePreamble(code) {
  return /\bstruct\s+Frame\b/.test(code) || /\balias\s+hp\s*=/.test(code) || /@group\(0\)\s*@binding\(0\)\s*var<uniform>\s*f\s*:/.test(code)
}

function countEntryPoints(code) {
  const m = code.match(/@(?:vertex|fragment|compute)\b/g)
  return m ? m.length : 0
}

function isFragmentRequiringSplice(curCode, origCode, overCode) {
  const origHasFrame = hasFramePreamble(origCode)
  const overHasFrame = hasFramePreamble(overCode)
  if (overHasFrame) return false
  if (hasFramePreamble(curCode) && !origHasFrame) return true
  if (!origHasFrame && (/\bf\.[a-zA-Z_]/.test(overCode) || /\/\*OE_/.test(origCode))) return true
  if (countEntryPoints(origCode) > 1 && curCode.length < stripWgslLineComments(origCode).length * 0.75) return true
  return false
}

export function spliceOriginalWgsl(moduleCode, originalCode, overrideCode) {
  const mod = normalizeText(moduleCode)
  const orig = normalizeText(originalCode)
  const over = normalizeText(overrideCode)
  if (!orig.trim()) return { matched: false, fullModuleOverride: false }

  const modHasPreamble = hasFramePreamble(mod)
  const origHasPreamble = hasFramePreamble(orig)
  const overHasPreamble = hasFramePreamble(over)
  if (modHasPreamble && !origHasPreamble && overHasPreamble) {
    return { matched: false, fullModuleOverride: true }
  }

  if (mod.includes(orig)) {
    return { matched: true, code: mod.split(orig).join(over), mode: 'splice', fullModuleOverride: false }
  }
  const bareOrig = stripWgslLineComments(orig)
  if (bareOrig !== orig && bareOrig.trim().length > 0 && mod.includes(bareOrig)) {
    return { matched: true, code: mod.split(bareOrig).join(over), mode: 'splice', fullModuleOverride: false }
  }
  const trimmedOrig = orig.trim()
  if (trimmedOrig.length >= 32 && mod.includes(trimmedOrig)) {
    return { matched: true, code: mod.split(trimmedOrig).join(over.trim()), mode: 'splice', fullModuleOverride: false }
  }
  const trimmedBare = bareOrig.trim()
  if (trimmedBare.length >= 32 && trimmedBare !== trimmedOrig && mod.includes(trimmedBare)) {
    return { matched: true, code: mod.split(trimmedBare).join(over.trim()), mode: 'splice', fullModuleOverride: false }
  }
  return { matched: false, fullModuleOverride: false }
}

function lisPairs(pairs) {
  if (!pairs.length) return []
  const tails = []
  const prev = new Int32Array(pairs.length).fill(-1)
  for (let i = 0; i < pairs.length; i++) {
    const y = pairs[i][1]
    let lo = 0, hi = tails.length
    while (lo < hi) {
      const mid = (lo + hi) >> 1
      if (pairs[tails[mid]][1] < y) lo = mid + 1
      else hi = mid
    }
    if (lo > 0) prev[i] = tails[lo - 1]
    tails[lo] = i
  }
  const out = []
  for (let k = tails[tails.length - 1]; k >= 0; k = prev[k]) out.push(pairs[k])
  out.reverse()
  return out
}

function patienceDiffHunks(origLines, overLines) {
  const hunks = []
  function diffRange(a0, a1, b0, b1) {
    while (a0 < a1 && b0 < b1 && origLines[a0] === overLines[b0]) { a0++; b0++ }
    while (a0 < a1 && b0 < b1 && origLines[a1 - 1] === overLines[b1 - 1]) { a1--; b1-- }
    if (a0 === a1 && b0 === b1) return
    if (a0 === a1 || b0 === b1) {
      hunks.push({ origStart: a0, origEnd: a1, newStart: b0, newEnd: b1, newLines: overLines.slice(b0, b1) })
      return
    }
    const countA = new Map(), idxA = new Map()
    for (let i = a0; i < a1; i++) {
      const line = origLines[i]
      const c = (countA.get(line) || 0) + 1
      countA.set(line, c)
      if (c === 1) idxA.set(line, i)
    }
    const countB = new Map(), idxB = new Map()
    for (let j = b0; j < b1; j++) {
      const line = overLines[j]
      const c = (countB.get(line) || 0) + 1
      countB.set(line, c)
      if (c === 1) idxB.set(line, j)
    }
    const uniquePairs = []
    for (let i = a0; i < a1; i++) {
      const line = origLines[i]
      if (countA.get(line) === 1 && countB.get(line) === 1) {
        uniquePairs.push([i, idxB.get(line)])
      }
    }
    const anchors = lisPairs(uniquePairs)
    if (!anchors.length) {
      hunks.push({ origStart: a0, origEnd: a1, newStart: b0, newEnd: b1, newLines: overLines.slice(b0, b1) })
      return
    }
    let curA = a0, curB = b0
    for (const [ai, bi] of anchors) {
      if (ai > curA || bi > curB) diffRange(curA, ai, curB, bi)
      curA = ai + 1
      curB = bi + 1
    }
    if (curA < a1 || curB < b1) diffRange(curA, a1, curB, b1)
  }
  diffRange(0, origLines.length, 0, overLines.length)
  return hunks
}

function findSequence(haystack, needle, fromIndex) {
  if (!needle.length) return -1
  const last = haystack.length - needle.length
  const first = needle[0]
  outer: for (let i = fromIndex; i <= last; i++) {
    if (haystack[i] !== first) continue
    for (let j = 1; j < needle.length; j++) {
      if (haystack[i + j] !== needle[j]) continue outer
    }
    return i
  }
  return -1
}

function findUniqueSequence(haystack, needle, fromIndex) {
  const first = findSequence(haystack, needle, fromIndex)
  if (first < 0) return -1
  if (findSequence(haystack, needle, first + 1) >= 0) return -1
  return first
}

function locateHunk(working, origLines, h, cursor) {
  const removed = origLines.slice(h.origStart, h.origEnd)
  // 1. Two-sided context (3, 2, 1 lines before and after)
  for (const ctx of [3, 2, 1]) {
    const before = origLines.slice(Math.max(0, h.origStart - ctx), h.origStart)
    const after = origLines.slice(h.origEnd, Math.min(origLines.length, h.origEnd + ctx))
    const needle = [...before, ...removed, ...after]
    if (!needle.length) continue
    const idx = findSequence(working, needle, cursor)
    if (idx >= 0) return { replaceAt: idx + before.length, removeLen: removed.length }
  }
  // 2. One-sided context (handles tree-shaken sibling functions right before/after an edited function)
  for (const ctx of [3, 2, 1]) {
    const after = origLines.slice(h.origEnd, Math.min(origLines.length, h.origEnd + ctx))
    if (after.length && (removed.length + after.length) >= 2) {
      const needle = [...removed, ...after]
      const idx = findUniqueSequence(working, needle, cursor)
      if (idx >= 0) return { replaceAt: idx, removeLen: removed.length }
    }
    const before = origLines.slice(Math.max(0, h.origStart - ctx), h.origStart)
    if (before.length && (before.length + removed.length) >= 2) {
      const needle = [...before, ...removed]
      const idx = findUniqueSequence(working, needle, cursor)
      if (idx >= 0) return { replaceAt: idx + before.length, removeLen: removed.length }
    }
  }
  // 3. Unique zero-context match for self-contained edited line(s) (e.g. single-line fn in tree-shaken module)
  if (removed.length >= 1) {
    const sigLen = removed.reduce((sum, l) => sum + l.trim().length, 0)
    if (sigLen >= 16) {
      const idx = findUniqueSequence(working, removed, cursor)
      if (idx >= 0) return { replaceAt: idx, removeLen: removed.length }
    }
  }
  return null
}

function hunkSpliceLines(mod, orig, over, options) {
  const modLines = mod.split('\n')
  const origLines = orig.split('\n')
  const overLines = over.split('\n')

  if (!options.labelMatched) {
    const modSet = new Set(modLines)
    let nontrivial = 0, present = 0
    for (const line of origLines) {
      const t = line.trim()
      if (t.length < 12 || t.startsWith('//') || t.startsWith('/*')) continue
      nontrivial++
      if (modSet.has(line)) present++
    }
    const minNeeded = nontrivial < 4 ? nontrivial : Math.max(4, Math.ceil(nontrivial * 0.4))
    if (nontrivial === 0 || present < minNeeded) return { matched: false }
  }

  const hunks = patienceDiffHunks(origLines, overLines)
  if (!hunks.length) {
    // Unmodified file: only claim match if this module actually contains lines from orig
    const modSet = new Set(modLines)
    let hits = 0
    for (const line of origLines) {
      if (line.trim().length >= 16 && modSet.has(line)) { hits++; if (hits >= 2) break }
    }
    return hits >= 2 ? { matched: true, code: mod, mode: 'hunk-splice' } : { matched: false }
  }

  const working = modLines.slice()
  let cursor = 0
  let appliedCount = 0
  for (const h of hunks) {
    // Search from cursor first; if tree-shaking reordered declarations, also allow full scan for unique match
    let loc = locateHunk(working, origLines, h, cursor)
    if (!loc && cursor > 0) loc = locateHunk(working, origLines, h, 0)
    if (!loc) {
      if (!options.labelMatched) return { matched: false }
      continue
    }
    working.splice(loc.replaceAt, loc.removeLen, ...h.newLines)
    cursor = loc.replaceAt + h.newLines.length
    appliedCount++
  }
  if (appliedCount === 0) return { matched: false }
  return { matched: true, code: working.join('\n'), mode: 'hunk-splice' }
}

export function hunkSpliceWgsl(moduleCode, originalCode, overrideCode, options = {}) {
  const mod = normalizeText(moduleCode)
  const orig = normalizeText(originalCode)
  const over = normalizeText(overrideCode)
  if (!orig.trim()) return { matched: false }

  const direct = hunkSpliceLines(mod, orig, over, options)
  if (direct.matched) return direct
  const bareOrig = stripWgslLineComments(orig)
  if (bareOrig !== orig) {
    const bareOver = stripWgslLineComments(over)
    const bareRes = hunkSpliceLines(mod, bareOrig, bareOver, options)
    if (bareRes.matched) return bareRes
  }
  return { matched: false }
}

// The declarations at the top of a WGSL text, each with its name, its place and its words without spaces or comments.
function wgslDeclarations(text) {
  const bare = text.replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\//g, c => ' '.repeat(c.length))
  const out = []
  let from = 0, deep = 0
  for (let i = 0; i < bare.length; i++) {
    const c = bare[i]
    if (c === '{' || c === '(' || c === '[') deep++
    else if (c === '}' || c === ')' || c === ']') deep--
    if (deep !== 0 || (c !== ';' && c !== '}')) continue
    const own = bare.slice(from, i + 1)
    const name = /\b(?:(?:fn|const|struct|override|alias)\s+|var\s*(?:<[^>]*>)?\s*)(\w+)/.exec(own)?.[1]
    if (name) {
      const start = from + own.search(/\S/)
      // A number is one word, or an edit of its digits would part them from its point or exponent.
      const places = [...own.matchAll(/(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?\w*|\w+|[^\s\w]/g)].map(m => [from + m.index, from + m.index + m[0].length])
      const words = places.map(([a, b]) => bare.slice(a, b))
      out.push({ name, start, end: i + 1, words, places, key: words.join(' ') })
    }
    from = i + 1
  }
  return out
}

// Where a pass has left out what it does not need inside of a declaration, such as a test for lamps in a scene that has
// some, only the words around a change are the same. Each change goes where its surroundings are found exactly once.
function wordEdits(own, before, after, over) {
  const edits = []
  for (const h of patienceDiffHunks(before.words, after.words)) {
    const gone = before.words.slice(h.origStart, h.origEnd)
    let at = -1, kept = 0
    for (const [left, right] of [[24, 24], [12, 12], [6, 6], [3, 3], [12, 0], [0, 12], [6, 0], [0, 6]]) {
      const head = before.words.slice(Math.max(0, h.origStart - left), h.origStart)
      const tail = before.words.slice(h.origEnd, h.origEnd + right)
      const needle = [...head, ...gone, ...tail]
      if (needle.length < 6) continue
      const found = findUniqueSequence(own.words, needle, 0)
      if (found >= 0) { at = found; kept = head.length; break }
    }
    if (at < 0) return null
    const first = at + kept, last = first + gone.length
    const start = first < own.places.length ? own.places[first][0] : own.end
    edits.push({
      start, end: gone.length ? own.places[last - 1][1] : start,
      text: h.newEnd > h.newStart ? ` ${over.slice(after.places[h.newStart][0], after.places[h.newEnd - 1][1])} ` : ' ',
      words: after.words.slice(h.newStart, h.newEnd),
    })
  }
  return edits
}

// A released player holds its shaders without line breaks and without the functions that a pass does not need, so no
// line of the source is found there. Its declarations are: each changed one takes the place of the one it came from,
// and brings along what it now needs and the pass did not have.
export function declarationSpliceWgsl(moduleCode, originalCode, overrideCode) {
  const mod = normalizeText(moduleCode)
  const over = normalizeText(overrideCode)
  const there = new Map(wgslDeclarations(mod).map(d => [d.name, d]))
  const before = new Map(wgslDeclarations(normalizeText(originalCode)).map(d => [d.name, d]))
  const after = new Map(wgslDeclarations(over).map(d => [d.name, d]))
  const swaps = []
  for (const [name, d] of after) {
    const old = before.get(name), own = there.get(name)
    if (!old || !own || old.key === d.key) continue
    if (own.key === old.key) {
      swaps.push({ start: own.start, end: own.end, text: over.slice(d.start, d.end), words: d.words })
      continue
    }
    const edits = wordEdits(own, old, d, over)
    if (!edits) return { matched: false }
    swaps.push(...edits)
  }
  if (!swaps.length) return { matched: false }
  const needed = [...swaps], added = []
  for (let i = 0; i < needed.length; i++) {
    for (const word of needed[i].words) {
      const d = after.get(word)
      if (!d || there.has(word) || needed.includes(d)) continue
      needed.push(d)
      added.push(d)
    }
  }
  let code = mod
  for (const { start, end, text } of swaps.sort((a, b) => b.start - a.start)) {
    code = code.slice(0, start) + text + code.slice(end)
  }
  for (const d of added) code += '\n' + over.slice(d.start, d.end)
  return { matched: true, code, mode: 'declaration-splice' }
}

export function applyShaderOverrides(label, code, overrides, recordMatch, aliases = CORE_SHADER_LABEL_ALIASES, genericStems = GENERIC_SHADER_STEMS) {
  let curCode = typeof code === 'string' ? code : ''
  let changed = false
  const matchedNames = []

  for (let i = 0; i < overrides.length; i++) {
    const ov = overrides[i]
    const labelHit = matchShaderLabel(label, ov, aliases, genericStems)
    let applied = null

    if (typeof ov.originalCode === 'string' && ov.originalCode.length > 0) {
      const spliced = spliceOriginalWgsl(curCode, ov.originalCode, ov.code)
      if (spliced.matched) {
        applied = { code: spliced.code, mode: spliced.mode }
      } else if (!spliced.fullModuleOverride) {
        const hunked = hunkSpliceWgsl(curCode, ov.originalCode, ov.code, { labelMatched: labelHit })
        const found = hunked.matched ? hunked : declarationSpliceWgsl(curCode, ov.originalCode, ov.code)
        if (found.matched) {
          applied = { code: found.code, mode: found.mode }
        }
      }
      if (!applied && labelHit) {
        // Never overwrite a linked or tree-shaken sub-module with an unlinked partial WGSL fragment
        // (e.g. sibling entry-point sub-modules that do not reference the edited function).
        if (!isFragmentRequiringSplice(curCode, ov.originalCode, ov.code)) {
          applied = { code: ov.code, mode: 'replace' }
        }
      }
    } else if (labelHit) {
      applied = { code: ov.code, mode: 'replace' }
    }

    if (applied) {
      curCode = applied.code
      changed = true
      matchedNames.push(ov.name)
      if (recordMatch) recordMatch(i, label, applied.mode)
    }
  }

  return { code: curCode, changed, matchedNames }
}

export function createShaderOverrideRuntime(overrides, options = {}) {
  const aliases = options.aliases ?? CORE_SHADER_LABEL_ALIASES
  const genericStems = options.genericStems ?? GENERIC_SHADER_STEMS
  const entries = (overrides || []).map(ov => ({
    name: ov.name || ov.path,
    path: ov.path || '',
    matchedCount: 0,
    matchedLabels: [],
    modes: [],
  }))
  const seenLabels = new Set()
  const compileErrors = []
  const pending = []

  function recordMatch(idx, label, mode) {
    const entry = entries[idx]
    if (!entry) return
    entry.matchedCount += 1
    const lbl = label || '<unnamed>'
    if (!entry.matchedLabels.includes(lbl)) entry.matchedLabels.push(lbl)
    if (mode && !entry.modes.includes(mode)) entry.modes.push(mode)
  }

  function recordSeen(label) {
    if (typeof label === 'string' && label.trim()) seenLabels.add(label.trim())
  }

  function recordErrors(errs) {
    for (const err of errs || []) {
      if (err && !compileErrors.includes(err)) compileErrors.push(err)
    }
  }

  function patchDevicePrototype(proto) {
    if (!proto || typeof proto.createShaderModule !== 'function') return false
    if (proto.createShaderModule.__peShaderOverridePatched) return true
    const origCreate = proto.createShaderModule
    const wrapped = function createShaderModule(desc) {
      const label = typeof desc?.label === 'string' ? desc.label : ''
      const code = typeof desc?.code === 'string' ? desc.code : ''
      recordSeen(label)
      const applied = applyShaderOverrides(label, code, overrides, recordMatch, aliases, genericStems)
      const nextDesc = applied.changed ? { ...desc, code: applied.code } : desc
      const mod = origCreate.call(this, nextDesc)
      if (applied.changed && mod && typeof mod.getCompilationInfo === 'function') {
        const p = Promise.resolve(mod.getCompilationInfo()).then(info => {
          const errs = []
          for (const msg of info?.messages ?? []) {
            if (msg?.type === 'error') {
              const loc = msg.lineNum ? `:${msg.lineNum}:${msg.linePos || 1}` : ''
              errs.push(`WGSL compile error in '${label || '<unnamed>'}' (${applied.matchedNames.join(', ')})${loc}: ${msg.message}`)
            }
          }
          if (errs.length) recordErrors(errs)
        }).catch(err => {
          recordErrors([`WGSL getCompilationInfo failed in '${label || '<unnamed>'}': ${err?.message || err}`])
        })
        pending.push(p)
      }
      return mod
    }
    wrapped.__peShaderOverridePatched = true
    proto.createShaderModule = wrapped
    return true
  }

  async function waitPending() {
    if (pending.length) await Promise.allSettled(pending.slice())
  }

  function snapshot() {
    const shaderOverrides = entries.map(e => ({
      name: e.name,
      path: e.path,
      matchedCount: e.matchedCount,
      matchedLabels: e.matchedLabels.slice(),
      mode: e.modes.length ? (e.modes.length === 1 ? e.modes[0] : e.modes.join('+')) : 'unmatched',
    }))
    const unmatchedShaders = shaderOverrides.filter(s => s.matchedCount === 0).map(s => s.name)
    return {
      shaderOverrides,
      unmatchedShaders,
      compileErrors: compileErrors.slice(),
      seenLabels: [...seenLabels].sort(),
    }
  }

  return { patchDevicePrototype, waitPending, snapshot, recordMatch, recordSeen, recordErrors }
}

function buildWorkerPatchModuleSource(overrides, channelName) {
  const fns = [
    normalizeShaderTokens,
    normalizeText,
    stripWgslLineComments,
    keyVariants,
    matchShaderLabel,
    hasFramePreamble,
    countEntryPoints,
    isFragmentRequiringSplice,
    spliceOriginalWgsl,
    lisPairs,
    patienceDiffHunks,
    findSequence,
    findUniqueSequence,
    locateHunk,
    hunkSpliceLines,
    hunkSpliceWgsl,
    wgslDeclarations,
    wordEdits,
    declarationSpliceWgsl,
    applyShaderOverrides,
  ].map(fn => fn.toString()).join('\n\n')

  return `// Auto-generated PsychoEngine test-harness WGSL shader override module.
const CORE_SHADER_LABEL_ALIASES = ${JSON.stringify(CORE_SHADER_LABEL_ALIASES)};
const GENERIC_SHADER_STEMS = new Set(${JSON.stringify([...GENERIC_SHADER_STEMS])});
const OVERRIDES = ${JSON.stringify(overrides)};
const CHANNEL_NAME = ${JSON.stringify(channelName)};
const SELF_PATCH_URL = import.meta.url;

${fns}

let _channel = null;
function emitEvent(evt) {
  try {
    if (!_channel && typeof BroadcastChannel === 'function') {
      _channel = new BroadcastChannel(CHANNEL_NAME);
    }
    _channel?.postMessage(evt);
  } catch {}
}

export function patchDevice(proto) {
  if (!proto || typeof proto.createShaderModule !== 'function') return false;
  if (proto.createShaderModule.__peShaderOverridePatched) return true;
  const origCreate = proto.createShaderModule;
  const wrapped = function createShaderModule(desc) {
    const label = typeof desc?.label === 'string' ? desc.label : '';
    const code = typeof desc?.code === 'string' ? desc.code : '';
    if (label) emitEvent({ type: 'seen', label });
    const applied = applyShaderOverrides(
      label,
      code,
      OVERRIDES,
      (idx, matchedLabel, mode) => emitEvent({ type: 'match', idx, label: matchedLabel, mode }),
      CORE_SHADER_LABEL_ALIASES,
      GENERIC_SHADER_STEMS,
    );
    const nextDesc = applied.changed ? { ...desc, code: applied.code } : desc;
    const mod = origCreate.call(this, nextDesc);
    if (applied.changed && mod && typeof mod.getCompilationInfo === 'function') {
      Promise.resolve(mod.getCompilationInfo()).then(info => {
        const errs = [];
        for (const msg of info?.messages ?? []) {
          if (msg?.type === 'error') {
            const loc = msg.lineNum ? ':' + msg.lineNum + ':' + (msg.linePos || 1) : '';
            errs.push("WGSL compile error in '" + (label || '<unnamed>') + "' (" + applied.matchedNames.join(', ') + ')' + loc + ': ' + msg.message);
          }
        }
        if (errs.length) emitEvent({ type: 'compile-errors', label, errors: errs });
      }).catch(err => {
        emitEvent({ type: 'compile-errors', label, errors: ["WGSL getCompilationInfo failed in '" + (label || '<unnamed>') + "': " + (err?.message || err)] });
      });
    }
    return mod;
  };
  wrapped.__peShaderOverridePatched = true;
  proto.createShaderModule = wrapped;
  return true;
}

export function patchWorkerCtor(baseUrl) {
  const OrigWorker = globalThis.Worker;
  if (typeof OrigWorker !== 'function' || OrigWorker.__peShaderOverrideWrapped) return;
  const WrappedWorker = function Worker(scriptURL, options) {
    if (options?.type === 'module') {
      let absUrl = '';
      try {
        absUrl = new URL(String(scriptURL), baseUrl || globalThis.location?.href).href;
      } catch {
        absUrl = String(scriptURL);
      }
      if (absUrl && !absUrl.startsWith('blob:') && !absUrl.startsWith('data:')) {
        const setupCode =
          'import { installInWorker } from ' + JSON.stringify(SELF_PATCH_URL) + ';\\n' +
          'installInWorker(' + JSON.stringify(absUrl) + ');\\n';
        const setupUrl = URL.createObjectURL(new Blob([setupCode], { type: 'text/javascript' }));
        const entryCode =
          'import ' + JSON.stringify(setupUrl) + ';\\n' +
          'import ' + JSON.stringify(absUrl) + ';\\n';
        const entryUrl = URL.createObjectURL(new Blob([entryCode], { type: 'text/javascript' }));
        return new OrigWorker(entryUrl, options);
      }
    }
    return new OrigWorker(scriptURL, options);
  };
  WrappedWorker.prototype = OrigWorker.prototype;
  Object.setPrototypeOf(WrappedWorker, OrigWorker);
  WrappedWorker.__peShaderOverrideWrapped = true;
  globalThis.Worker = WrappedWorker;
}

export function installInWorker(baseUrl) {
  patchDevice(globalThis.GPUDevice?.prototype);
  patchWorkerCtor(baseUrl);
}
`
}

export async function installShaderOverrides(page, overrides) {
  if (!Array.isArray(overrides) || overrides.length === 0) return null
  const channelName = '__pe_shader_override_' + crypto.randomUUID()
  const workerPatchSource = buildWorkerPatchModuleSource(overrides, channelName)
  const helperSources = [
    normalizeShaderTokens,
    normalizeText,
    stripWgslLineComments,
    keyVariants,
    matchShaderLabel,
    hasFramePreamble,
    countEntryPoints,
    isFragmentRequiringSplice,
    spliceOriginalWgsl,
    lisPairs,
    patienceDiffHunks,
    findSequence,
    findUniqueSequence,
    locateHunk,
    hunkSpliceLines,
    hunkSpliceWgsl,
    wgslDeclarations,
    wordEdits,
    declarationSpliceWgsl,
    applyShaderOverrides,
  ].map(fn => fn.toString()).join('\n\n')

  await page.addInitScript(({ overrides, channelName, workerPatchSource, helperSources, aliases, genericList }) => {
    const CORE_SHADER_LABEL_ALIASES = aliases
    const GENERIC_SHADER_STEMS = new Set(genericList)
    const entries = overrides.map(ov => ({
      name: ov.name || ov.path,
      path: ov.path || '',
      matchedCount: 0,
      matchedLabels: [],
      modes: [],
    }))
    const seenLabels = new Set()
    const compileErrors = []
    const pending = []

    const recordSeen = label => {
      if (typeof label === 'string' && label.trim()) seenLabels.add(label.trim())
    }
    const recordMatch = (idx, label, mode) => {
      const entry = entries[idx]
      if (!entry) return
      entry.matchedCount += 1
      const lbl = label || '<unnamed>'
      if (!entry.matchedLabels.includes(lbl)) entry.matchedLabels.push(lbl)
      if (mode && !entry.modes.includes(mode)) entry.modes.push(mode)
    }
    const recordErrors = errs => {
      for (const err of errs || []) {
        if (err && !compileErrors.includes(err)) compileErrors.push(err)
      }
    }

    // Receive override matches & WGSL compilation errors from all Worker & nested GPU Submit Worker threads.
    let bc = null
    if (typeof BroadcastChannel === 'function') {
      bc = new BroadcastChannel(channelName)
      bc.onmessage = ev => {
        const d = ev?.data
        if (!d) return
        if (d.type === 'seen') recordSeen(d.label)
        else if (d.type === 'match') recordMatch(d.idx, d.label, d.mode)
        else if (d.type === 'compile-errors') recordErrors(d.errors)
      }
    }

    // Also patch GPUDevice.prototype directly on the main Window thread (covers non-worker / fixture mode).
    const applyFn = new Function(
      'CORE_SHADER_LABEL_ALIASES',
      'GENERIC_SHADER_STEMS',
      `${helperSources}\nreturn applyShaderOverrides;`,
    )(CORE_SHADER_LABEL_ALIASES, GENERIC_SHADER_STEMS)

    const proto = globalThis.GPUDevice?.prototype
    if (proto && typeof proto.createShaderModule === 'function' && !proto.createShaderModule.__peShaderOverridePatched) {
      const origCreate = proto.createShaderModule
      const wrapped = function createShaderModule(desc) {
        const label = typeof desc?.label === 'string' ? desc.label : ''
        const code = typeof desc?.code === 'string' ? desc.code : ''
        recordSeen(label)
        const applied = applyFn(label, code, overrides, recordMatch, CORE_SHADER_LABEL_ALIASES, GENERIC_SHADER_STEMS)
        const nextDesc = applied.changed ? { ...desc, code: applied.code } : desc
        const mod = origCreate.call(this, nextDesc)
        if (applied.changed && mod && typeof mod.getCompilationInfo === 'function') {
          const p = Promise.resolve(mod.getCompilationInfo()).then(info => {
            const errs = []
            for (const msg of info?.messages ?? []) {
              if (msg?.type === 'error') {
                const loc = msg.lineNum ? `:${msg.lineNum}:${msg.linePos || 1}` : ''
                errs.push(`WGSL compile error in '${label || '<unnamed>'}' (${applied.matchedNames.join(', ')})${loc}: ${msg.message}`)
              }
            }
            if (errs.length) recordErrors(errs)
          }).catch(err => {
            recordErrors([`WGSL getCompilationInfo failed in '${label || '<unnamed>'}': ${err?.message || err}`])
          })
          pending.push(p)
        }
        return mod
      }
      wrapped.__peShaderOverridePatched = true
      proto.createShaderModule = wrapped
    }

    // Wrap `Worker` so module workers (`runtime.mjs` and nested `runtime.mjs?gpu`) execute
    // the shader override patch module statically BEFORE evaluating the worker entry script.
    const patchBlobUrl = URL.createObjectURL(new Blob([workerPatchSource], { type: 'text/javascript' }))
    const OrigWorker = globalThis.Worker
    if (typeof OrigWorker === 'function' && !OrigWorker.__peShaderOverrideWrapped) {
      const WrappedWorker = function Worker(scriptURL, options) {
        if (options?.type === 'module') {
          let absUrl = ''
          try {
            absUrl = new URL(String(scriptURL), globalThis.location?.href).href
          } catch {
            absUrl = String(scriptURL)
          }
          if (absUrl && !absUrl.startsWith('blob:') && !absUrl.startsWith('data:')) {
            const setupCode =
              `import { installInWorker } from ${JSON.stringify(patchBlobUrl)};\n` +
              `installInWorker(${JSON.stringify(absUrl)});\n`
            const setupUrl = URL.createObjectURL(new Blob([setupCode], { type: 'text/javascript' }))
            const entryCode =
              `import ${JSON.stringify(setupUrl)};\n` +
              `import ${JSON.stringify(absUrl)};\n`
            const entryUrl = URL.createObjectURL(new Blob([entryCode], { type: 'text/javascript' }))
            return new OrigWorker(entryUrl, options)
          }
        }
        return new OrigWorker(scriptURL, options)
      }
      WrappedWorker.prototype = OrigWorker.prototype
      Object.setPrototypeOf(WrappedWorker, OrigWorker)
      WrappedWorker.__peShaderOverrideWrapped = true
      globalThis.Worker = WrappedWorker
    }

    window.__peShaderOverrides = {
      async collect() {
        if (pending.length) await Promise.allSettled(pending.slice())
        // Allow any in-flight worker `getCompilationInfo()` BroadcastChannel messages to arrive.
        await new Promise(resolve => setTimeout(resolve, 75))
        const shaderOverrides = entries.map(e => ({
          name: e.name,
          path: e.path,
          matchedCount: e.matchedCount,
          matchedLabels: e.matchedLabels.slice(),
          mode: e.modes.length ? (e.modes.length === 1 ? e.modes[0] : e.modes.join('+')) : 'unmatched',
        }))
        const unmatchedShaders = shaderOverrides.filter(s => s.matchedCount === 0).map(s => s.name)
        return {
          shaderOverrides,
          unmatchedShaders,
          compileErrors: compileErrors.slice(),
          seenLabels: [...seenLabels].sort(),
        }
      },
    }
  }, {
    overrides,
    channelName,
    workerPatchSource,
    helperSources,
    aliases: CORE_SHADER_LABEL_ALIASES,
    genericList: [...GENERIC_SHADER_STEMS],
  })

  return channelName
}

export async function collectShaderOverrides(page, report) {
  if (!page) return null
  const result = await page.evaluate(() => window.__peShaderOverrides?.collect?.()).catch(() => null)
  if (!result) return null
  report.shaderOverrides = result.shaderOverrides
  if (result.unmatchedShaders.length) {
    report.unmatchedShaders = result.unmatchedShaders
  }
  if (result.seenLabels.length) {
    report.seenShaderLabels = result.seenLabels
  }
  for (const err of result.compileErrors) {
    if (!report.errors.includes(err) && report.errors.length < 32) {
      report.errors.push(err)
    }
  }
  return result
}
