import {pathToFileURL} from "node:url"
import assert from "node:assert/strict"
import path from "node:path"
const {openGPU,observe,serve}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,"tests/runtime/harness.mjs")))
const server=await serve(path.resolve(process.argv[2]))
const browser=await openGPU()
try{
  for(const width of [1260,396]){
    const page=await browser.newPage({viewport:{width,height:880}})
    const errors=observe(page)
    await page.goto(server.url+"review.html")
    const status=await page.evaluate(async()=>{
      const read=async id=>{const image=document.getElementById(id);await image.decode();return image.naturalWidth}
      const n=document.querySelectorAll("#sets button").length
      let count=0
      for(let k=0;k<n;k++){
        document.querySelectorAll("#sets button")[k].click()
        const len=document.querySelectorAll("#views button").length
        for(let i=0;i<len;i++){
          document.querySelectorAll("#views button")[i].click()
          if(!await read("shot"))throw Error("Shot absent")
          count++
        }
      }
      document.getElementById("next").click()
      if(!await read("left")||!await read("right"))throw Error("Missing frames")
      return {count,frame:document.getElementById("seek").value,extra:document.body.scrollWidth-innerWidth}
    })
    assert.equal(errors.length,0)
    assert.equal(status.count,26)
    assert.equal(status.frame,"18")
    assert.equal(status.extra,0)
    console.log(width,status)
    await page.close()
  }
}finally{await browser.close();await server.close()}
