// Run with node --test landing/bunker/engine/site.test.mjs
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {appendFileSync,cpSync,existsSync,mkdtempSync,readFileSync,readdirSync,rmSync,truncateSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {resolve} from 'node:path'
import test from 'node:test'

test('a second release cannot reuse immutable URLs for changed files',t=>{
  const root=mkdtempSync(resolve(tmpdir(),'bunker-cache-'))
  t.after(()=>rmSync(root,{recursive:true,force:true}))
  const site=resolve(root,'target/bunker/site')
  const bunker=resolve(root,'landing/bunker')
  for(const path of [
    'assets/favicons','web/embed.mjs','landing/bunker/engine','landing/bunker/player',
    'landing/bunker/media','landing/bunker/glyphs.js','landing/bunker/reveal-logo.js'
  ]){
    cpSync(resolve(import.meta.dirname,'../../..',path),resolve(root,path),{recursive:true})
  }
  const {build}=JSON.parse(readFileSync(resolve(bunker,'player/manifest.json')))
  const runtime='app-'+build+'/runtime.mjs'
  function release(){
    execFileSync(process.execPath,[resolve(bunker,'engine/build.mjs'),'site'],{stdio:'pipe'})
    const html=readFileSync(resolve(site,'index.html'),'utf8')
    const headers=readFileSync(resolve(site,'_headers'),'utf8')
    const dirs={}
    assert.ok(headers.startsWith('/\n  Cache-Control: no-cache\n/index.html\n  Cache-Control: no-cache\n'))
    assert.equal(headers.match(/immutable/g)?.length,3)
    for(const name of ['host','media','player']){
      const dir=readdirSync(site).find(p=>p.startsWith(name+'-'))
      assert.match(dir,/^[a-z]+-[a-f0-9]{20}$/)
      assert.ok(headers.includes('/'+dir+'/*\n  Cache-Control: public, max-age=31536000, immutable\n'))
      dirs[name]=dir
    }
    for(const [,path] of html.matchAll(/(?:src=|href=|from )["']\.\/([^"']+)["']/g)){
      assert.ok(Object.values(dirs).includes(path.split('/')[0]),path)
      assert.ok(existsSync(resolve(site,path)),path)
    }
    assert.ok(html.includes('./'+dirs.player+'/'))
    assert.ok(html.includes('./'+dirs.media+'/rupture.mp4'))
    assert.ok(html.includes('./'+dirs.host+'/sequence.js'))
    assert.ok(existsSync(resolve(site,dirs.player,runtime)))
    return dirs
  }
  const first=release()
  assert.deepEqual(release(),first)
  // Deliberately leave the engine build ID and manifest unchanged.
  appendFileSync(resolve(bunker,'player',runtime),'\n// second release\n')
  const second=release()
  assert.notEqual(second.player,first.player)
  assert.equal(second.media,first.media)
  assert.equal(second.host,first.host)

  appendFileSync(resolve(bunker,'media/room-15.webp'),'change')
  appendFileSync(resolve(bunker,'reveal-logo.js'),'\n// updated nested module\n')
  const third=release()
  assert.equal(third.player,second.player)
  assert.notEqual(third.media,second.media)
  assert.notEqual(third.host,second.host)

  truncateSync(resolve(bunker,'media/rupture.mp4'))
  assert.throws(release,/Missing or empty site media: rupture\.mp4/)
})
