// Verify the offline report with no engine or HTTP server.
import {openGPU} from "../../../tests/runtime/harness.mjs"
import {strict as assert} from "node:assert"
import {readFile} from "node:fs/promises"
import {pathToFileURL} from "node:url"
import {resolve} from "node:path"

const dir=resolve(process.argv[2]), data=JSON.parse(await readFile(resolve(dir,"pairs.json")))
const browser=await openGPU({args:["--disable-gpu"]})
try {
  for (const width of [360,768,1240]) {
    const page=await browser.newPage({viewport:{width,height:960}})
    const errors=[]
    page.on("pageerror",e=>errors.push(e.message))
    page.on("requestfailed",r=>errors.push(r.url()))
    await page.goto(pathToFileURL(resolve(dir,"index.html")).href)
    for (const [profile,p] of Object.entries(data)) {
      await page.selectOption("#profile",profile)
      for (const [label,row] of Object.entries(p.pairs)) {
        await page.click('button[value="'+label+'"]')
        assert.deepEqual(await page.evaluate(async()=>{
          const images=Array.from(document.images)
          await Promise.all(images.map(img=>img.decode()))
          return [images.map(img=>img.src.split('/').pop()),document.querySelectorAll('#map span').length,
            document.documentElement.scrollWidth<=innerWidth,
            document.querySelector('button[aria-pressed="true"]').value]
        }),[row.images,row.cells.length,true,label])
        if (row.cells.length) {
          const value=page.locator("#value"), before=await value.textContent()
          await page.press('#map','ArrowLeft')
          assert.notEqual(await value.textContent(), before)
          await page.press('#map','ArrowRight')
          assert.equal(await value.textContent(),before)
        }
      }
    }
    assert.deepEqual(errors,[])
    await page.selectOption("#profile","standard")
    await page.click('button[value=raised]')
    await page.evaluate(()=>Promise.all(Array.from(document.images,i=>i.decode())))
    if(process.argv[3]) await page.screenshot({path:process.argv[3]+"-"+width+".png",fullPage:true})
    await page.close()
    console.log("Checked all 14 pairs at",width,"CSS pixels")
  }
} finally {
  await browser.close()
}
