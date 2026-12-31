// What `pe verify --play` says about an export: whether it starts and runs. How fast it is depends on the
// computer, so the limits of a measurement decide nothing here. A busy one still makes some of the 60 steps
// a second, and a game that makes next to none stands still.
const deciding=new Set(['player.errors','profile'])

export function startReport({checks=[],metrics={},errors=[],external=[]}){
  const failed=checks.filter(c=>c.pass===false&&deciding.has(c.assert)).map(c=>c.assert)
  if(!(metrics.ticks>(metrics.seconds??0)*3))failed.push('simulation.progress')
  return {
    verdict:failed.length||errors.length||external.length?'fail':'pass',failed,
    firstPlayableMs:metrics.firstPlayableMs??null,ticks:metrics.ticks??0,framesPerSecond:metrics.rate??null,
  }
}
