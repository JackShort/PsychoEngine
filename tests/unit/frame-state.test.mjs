import {test} from 'node:test'
import assert from 'node:assert/strict'
import {afterRules} from '../../web/input.mjs'

for (const type of ['frame', 'skip']) {
  test(`sampled state arrives with its ${type} before the next page callback`, async () => {
    const trace = []
    let tick = 31
    const receive = afterRules(({data}) => {
      if (data.type === 'state') {
        assert.equal(data.hud.tick, 37)
        assert.deepEqual(data.events, [{tick: 37}])
        queueMicrotask(() => trace.push(tick))
      } else tick = data.tick
      trace.push(data.type)
    }, assert.fail)
    receive({data: {type, tick: 37, pictureState: {hud: {tick: 37}, events: [{tick: 37}]}}})
    await Promise.resolve()
    assert.deepEqual(trace, ['state', type, 37])
  })
}

test('independent state messages and frames without new state pass through once', () => {
  const rows = []
  const receive = afterRules(message => rows.push(message), assert.fail)
  const input = [{data: {type: 'state', all: true}}, {data: {type: 'frame', tick: 0}}]
  for (const message of input) receive(message)
  assert.deepEqual(rows, input)
})
