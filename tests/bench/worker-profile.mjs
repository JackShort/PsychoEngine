// A CPU profile of every worker of a page. Playwright only reaches the page itself, so this speaks to
// Chrome directly: openGPU({args:[port.flag]}), then watchWorkers(port) before the page starts them.
import {createServer} from 'node:net'

export async function freePort() {
  const server = createServer()
  await new Promise(ok => server.listen(0, '127.0.0.1', ok))
  const {port} = server.address()
  await new Promise(ok => server.close(ok))
  return {port, flag:`--remote-debugging-port=${port}`}
}

export async function watchWorkers({port}, {everyMicroseconds = 500} = {}) {
  const {webSocketDebuggerUrl} = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json()
  const socket = new WebSocket(webSocketDebuggerUrl)
  await new Promise((ok, no) => { socket.onopen = ok; socket.onerror = no })
  const waiting = new Map(), workers = []
  let last = 0
  const ask = (method, params = {}, sessionId) => new Promise((ok, no) => {
    waiting.set(++last, {ok, no})
    socket.send(JSON.stringify({id:last, method, params, sessionId}))
  })
  // A worker starts workers of its own, and each has to be asked for those
  const attach = session => ask('Target.setAutoAttach', {autoAttach:true, waitForDebuggerOnStart:false, flatten:true}, session)
  const begin = async session => {
    await attach(session)
    await ask('Profiler.enable', {}, session)
    await ask('Profiler.setSamplingInterval', {interval:everyMicroseconds}, session)
    await ask('Profiler.start', {}, session)
    workers.push(session)
  }
  socket.onmessage = ({data}) => {
    const {id, result, error, method, params} = JSON.parse(data)
    if (id) { const {ok, no} = waiting.get(id); waiting.delete(id); error ? no(Error(error.message)) : ok(result) }
    else if (method === 'Target.attachedToTarget' && params.targetInfo.type === 'worker') begin(params.sessionId).catch(e => console.error('no profile of a worker:', e.message))
  }
  const {targetInfos} = await ask('Target.getTargets')
  for (const {type, targetId} of targetInfos) if (type === 'page') {
    const {sessionId} = await ask('Target.attachToTarget', {targetId, flatten:true})
    await attach(sessionId)
  }
  return {
    async stop() {
      const profiles = await Promise.all(workers.map(async session => (await ask('Profiler.stop', {}, session)).profile))
      socket.close()
      return profiles
    }
  }
}

// What each function of a profile took, in ms: by itself, and with all that it called
export function functionTimes({nodes, samples, timeDeltas}) {
  const at = new Map(nodes.map(n => [n.id, {...n, self:0}]))
  samples.forEach((id, i) => { at.get(id).self += timeDeltas[i] / 1000 })
  const told = new Map()
  const walk = (node, above) => {
    const name = node.callFrame.functionName || '(unnamed)'
    const row = told.get(name) ?? told.set(name, {name, self:0, total:0}).get(name)
    row.self += node.self
    const fresh = !above.has(name)
    if (fresh) above.add(name)
    let sum = node.self
    for (const id of node.children ?? []) sum += walk(at.get(id), above)
    if (fresh) { above.delete(name); row.total += sum }
    return sum
  }
  walk(at.get(nodes[0].id), new Set())
  return [...told.values()]
}
