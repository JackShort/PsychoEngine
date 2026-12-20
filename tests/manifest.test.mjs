import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import test from 'node:test'
import {fileURLToPath} from 'node:url'

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const TESTS_DIR = path.join(ROOT, 'tests')
const MANIFEST = JSON.parse(fs.readFileSync(path.join(TESTS_DIR, 'manifest.json'), 'utf8'))
const PKG = JSON.parse(fs.readFileSync(path.join(ROOT, 'package.json'), 'utf8'))

const VALID_TIERS = new Set(Object.keys(MANIFEST.tiers))

test('every top-level file in tests/ is classified in tests/manifest.json', () => {
  const actual = fs.readdirSync(TESTS_DIR, {withFileTypes: true})
    .filter(entry => entry.isFile() && !entry.name.startsWith('.'))
    .map(entry => entry.name)
    .sort()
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
    assert.equal(typeof meta.referenced, 'boolean', `${name}: referenced must be boolean`)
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
    assert.deepEqual(requires, [], `unit-node test ${name} must not require external tools (${requires})`)
  }
})
