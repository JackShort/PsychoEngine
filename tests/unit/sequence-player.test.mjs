// This test runs the actual stock player and never evaluates a timeline in JS.
import assert from 'node:assert/strict'
import test from 'node:test'
import {bindings} from '../runtime/display-player.mjs'

const {Game} = bindings
const project = {
  scripts: {game: ''},
  game: {
    schema: 1, id: 'camera-trial', name: 'Camera trial', scene: 'main', rules: 'game', seed: 1, tickLimit: 600,
    environment: {waterY: -10}, terrain: {form: 'void', water: 'dry'},
    play: {state: {}, controls: {move: false, actions: []}, triggers: {bell: {writers: ['sequence']}}},
  },
  scene: {schema: 1, scene: 'main', entities: [{id: 'camera', name: 'Camera', tags: [], components: {
    Transform: {translation: [0, 8, 16], rotation: [0, 0, 0, 1], scale: [1, 1, 1]},
    Camera: {target: [0, 1, 0], fov: 52},
  }}]},
}
const timeline = {
  version: 1, fps: [24, 1], title: 'Walk',
  shots: [
    {id: 'entry', range: [0, 10], startTick: 4, speed: 0, muteEvents: true, tracks: {
      eye: {interpolation: 'linear', keys: [{frame: 0, value: [0, 2, 6]}, {frame: 10, value: [8, 3, 6]}]},
      target: [0, 1, 0], focalMm: 35, rain: 0.2,
    }},
    {id: 'turn', range: [10, 20], startTick: 5, speed: 0.5, camera: 'camera',
      tracks: {target: [4, 2, 0], roll: 0.02, exposure: 1.2, focusMeters: 4}},
    {id: 'finish', range: [20, 24], startTick: 20, speed: 1, camera: 'game'},
  ],
  cues: [{frame: 4, cue: 'spark'}], markers: [{frame: 7, label: 'Watch'}],
  subtitles: [{range: [2, 10], text: {en: 'Welcome'}}],
  triggers: [{frame: 3, name: 'bell', detail: {stage: 1}}],
}
test('sequence playback follows authored keys, cuts, rates and simulation time', () => {
  const g = new Game(JSON.stringify(project), new Uint8Array())
  try {
    const status = () => JSON.parse(g.sequence_status())
    assert.deepEqual(status(), {loaded: false})
    assert.throws(() => g.sequence_play(), /no sequence/)
    assert.equal(JSON.parse(g.load_sequence(JSON.stringify(timeline))).durationSeconds, 1)
    assert.equal(g.tick(), 4)
    const seek = JSON.parse(g.sequence_seek_frame(2.5))
    assert.deepEqual(seek.camera.eye, [2, 2.25, 6])
    assert.deepEqual(JSON.parse(g.game_camera(1)), seek.camera)
    assert.deepEqual(status().subtitle, {en: 'Welcome'})
    g.sequence_play()
    const first = JSON.parse(g.sequence_step(0.22))
    assert.equal(first.cues[0].cue, 'spark')
    assert.equal(first.markers[0].label, 'Watch')
    assert.deepEqual(first.triggers, timeline.triggers)
    assert.deepEqual(status().sample, first)
    assert.throws(() => g.sequence_set_speed(9), /speed/)
    assert.throws(() => g.load_sequence('{"version":1,"shots":[]}'))
    assert.deepEqual(status().sample, first)
    const turn = JSON.parse(g.sequence_step(0.15))
    assert.equal(turn.shot, 'turn')
    assert.deepEqual(turn.camera.eye, [0, 8, 16])
    assert.equal(turn.camera.focus, 4)
    assert.equal(turn.lighting.exposure, 1.2)
    assert.equal(g.tick(), 7)
    assert.ok(Math.abs(turn.takeTick - 6.725) < 1e-6)
    g.sequence_set_speed(-1)
    const reverse = JSON.parse(g.sequence_step(0.375))
    assert.equal(g.tick(), 4)
    assert.deepEqual(reverse.cues, [])
    assert.deepEqual(reverse.triggers, [])
    assert.equal(JSON.parse(g.sequence_seek(0.875)).shot, 'finish')
    g.sequence_set_speed(0)
    assert.equal(JSON.parse(g.sequence_step(0.8)).frame, 21)
    g.sequence_set_looping(true)
    g.sequence_set_speed(2)
    assert.ok(Math.abs(JSON.parse(g.sequence_step(0.1)).frame - 1.8) < 1e-6)
    g.sequence_clear()
    assert.deepEqual(status(), {loaded: false})
  } finally { g.free() }
})

test('the stock player supports partial sequence cameras and reports missing subject cuts', () => {
  const g = new Game(JSON.stringify(project), new Uint8Array())
  const camera = shot => JSON.parse(g.load_sequence(JSON.stringify({
    version: 1, fps: [24, 1], shots: [{id: 'picture', range: [0, 12], ...shot}],
  }))).sample.camera
  try {
    assert.deepEqual(camera({}).eye, [0, 4, 7])
    const partial = camera({tracks: {eye: [4, 5, 8], fov: 35}})
    assert.deepEqual(partial.eye, [4, 5, 8])
    assert.deepEqual(partial.target, [0, 0, 0])
    assert.equal(partial.fov, 35)
    const authored = camera({camera: 'camera', tracks: {nearMeters: 0.25, farMeters: 400, 'gain.ambient': 0.5}})
    assert.equal(authored.nearMeters, 0.25)
    assert.equal(authored.farMeters, 400)
    assert.equal(authored.gains.ambient, 0.5)
    const missing = camera({camera: 'game', follow: 'gone'})
    assert.equal(missing.cut, true)
    assert.deepEqual(missing.eye, [0, 8, 16])
  } finally { g.free() }
})
