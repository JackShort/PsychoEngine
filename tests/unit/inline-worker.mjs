import {readFile} from 'node:fs/promises'

// A data URL has no directory. Retain the runtime's actual base for
// import.meta.url and resolve its static imports before embedding it.
export async function workerSource(){
  const url=new URL('../../web/runtime.mjs',import.meta.url)
  const source=await readFile(url,'utf8')
  return source.replaceAll('import.meta.url',JSON.stringify(url.href))
    .replace(/^(import\s+[^\n]+?\s+from\s+)['"](\.\/[^'"]+)['"]/gm,
      (_,prefix,relative)=>prefix+JSON.stringify(new URL(relative,url).href))
}
