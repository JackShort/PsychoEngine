import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import {fileURLToPath} from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const TESTS_DIR = path.join(ROOT, 'tests')
const MANIFEST = JSON.parse(fs.readFileSync(path.join(TESTS_DIR, 'manifest.json'), 'utf8'))
const PKG = JSON.parse(fs.readFileSync(path.join(ROOT, 'package.json'), 'utf8'))

const VALID_TIERS = new Set(Object.keys(MANIFEST.tiers))
const MANAGED_DIRS = ['unit', 'e2e', 'runtime', 'plugins']

test('tests/ root stays clean with only manifest.json and managed directories', () => {
  const looseFiles = fs.readdirSync(TESTS_DIR, {withFileTypes: true})
    .filter(entry => entry.isFile() && !entry.name.startsWith('.') && entry.name !== 'manifest.json')
    .map(entry => entry.name)
    .sort()
  assert.deepEqual(looseFiles, [], `unexpected loose files in tests/ root (place in unit/, e2e/, runtime/, plugins/, or fixtures/): ${looseFiles.join(', ')}`)
})

test('every script in tests/{unit,e2e,runtime,plugins} is classified in tests/manifest.json', () => {
  const actual = []
  for (const dir of MANAGED_DIRS) {
    const full = path.join(TESTS_DIR, dir)
    if (!fs.existsSync(full)) continue
    for (const entry of fs.readdirSync(full, {withFileTypes: true})) {
      if (entry.isFile() && !entry.name.startsWith('.')) {
        actual.push(`${dir}/${entry.name}`)
      }
    }
  }
  actual.sort()
  const declared = Object.keys(MANIFEST.files).sort()

  const missing = actual.filter(name => !(name in MANIFEST.files))
  const stale = declared.filter(name => !actual.includes(name))
  assert.deepEqual(missing, [], `unclassified files in tests/: ${missing.join(', ')}`)
  assert.deepEqual(stale, [], `stale entries in tests/manifest.json: ${stale.join(', ')}`)
})

test('every manifest entry has a valid tier and requires array', () => {
  for (const [name, meta] of Object.entries(MANIFEST.files)) {
    assert.ok(VALID_TIERS.has(meta.tier), `${name}: unknown tier ${meta.tier}`)
    assert.ok(Array.isArray(meta.requires), `${name}: requires must be an array`)
    if (meta.doc !== undefined) {
      assert.ok(fs.existsSync(path.join(ROOT, meta.doc)), `${name}: missing doc ${meta.doc}`)
    }
  }
})

test('package.json npm test stays in exact sync with unit-node tier', () => {
  const npmTests = PKG.scripts.test
    .split(/\s+/)
    .filter(token => token.startsWith('tests/'))
    .map(token => token.slice('tests/'.length))
    .sort()
  const unitNode = Object.entries(MANIFEST.files)
    .filter(([, meta]) => meta.tier === 'unit-node')
    .map(([name]) => name)
    .sort()

  assert.deepEqual(npmTests, unitNode, 'package.json scripts.test drifted from tests/manifest.json unit-node tier')

  for (const name of npmTests) {
    const requires = MANIFEST.files[name].requires
    if (requires.includes('wasm-player')) {
      assert.deepEqual(requires, ['wasm-player'], `unexpected external tools for ${name}`)
      assert.match(PKG.scripts.pretest, /run-tests\.py --prepare-player/)
      const testSource = fs.readFileSync(path.join(TESTS_DIR, name), 'utf8')
      const binding = testSource.match(/import (?:.* from )?'\.\.\/runtime\/((?:display|level|transfer)-player\.mjs)'/)
      assert.ok(binding, `missing compiled test helper for ${name}`)
      const helper = MANIFEST.files[`runtime/${binding[1]}`]
      assert.equal(helper.tier, 'helper')
      assert.deepEqual(helper.requires, ['wasm-player'])
    } else {
      assert.deepEqual(requires, [], `unit-node test ${name} must not require external tools (${requires})`)
    }
  }
})
