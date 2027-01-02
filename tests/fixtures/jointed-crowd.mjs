// A crowd of jointed bodies that never comes to rest, for tests and timings of the physics.
// Every figure has 16 capsules on 15 joints, falls onto flat ground and is kept moving by motors in
// its knees and elbows. The figures stand too far apart to touch, so each is a group of its own.

// [part, parent, centre, radius, half the length of the straight piece, mass, place of the joint]
const PARTS = [
  ['pelvis', null, [0, 1, 0], .11, .05, 14],
  ['spine', 'pelvis', [0, 1.17, 0], .1, .04, 13, [0, 1.09, 0]],
  ['chest', 'spine', [0, 1.38, 0], .12, .06, 20, [0, 1.26, 0]],
  ['head', 'chest', [0, 1.67, 0], .09, .03, 8, [0, 1.55, 0]],
  ...[-1, 1].flatMap(side => {
    const [s, leg, arm] = [side < 0 ? 'left' : 'right', side * .1, side * .24]
    return [
      [s + 'Thigh', 'pelvis', [leg, .72, 0], .07, .14, 10, [leg, .92, 0]],
      [s + 'Shin', s + 'Thigh', [leg, .3, 0], .05, .15, 5, [leg, .5, 0]],
      [s + 'Foot', s + 'Shin', [leg, .05, .05], .04, .05, 1.5, [leg, .08, 0]],
      [s + 'Arm', 'chest', [arm, 1.32, 0], .045, .1, 3, [arm, 1.47, 0]],
      [s + 'Forearm', s + 'Arm', [arm, 1.04, 0], .04, .1, 2, [arm, 1.18, 0]],
      [s + 'Hand', s + 'Forearm', [arm, .85, 0], .035, .03, 1.5, [arm, .9, 0]],
    ]
  }),
]

const COLORS = ['#8d3b2f', '#35586f', '#6d6a4a', '#8f8a80']
const minus = (a, b) => a.map((v, i) => +(v - b[i]).toFixed(6))

/** A project of `people` figures that plays by itself, as the players read it. */
export function jointedCrowd(people, {tickLimit = 20000} = {}) {
  const wide = Math.ceil(Math.sqrt(people))
  const entities = [{id:'eye', name:'Eye', components:{
    Transform:{translation:[0, 4, wide * 1.5 + 6]}, Camera:{target:[0, 1, 0], fov:50}}}]
  const joints = []
  const middles = Object.fromEntries(PARTS.map(part => [part[0], part[2]]))
  for (let i = 0; i < people; i++) {
    const who = 'man' + String(i).padStart(4, '0')
    const at = [(i % wide - wide / 2) * 3, .3 + i % 7 * .1, (Math.floor(i / wide) - wide / 2) * 3]
    for (const [part, parent, middle, radius, halfHeight, mass, joint] of PARTS) {
      const id = who + '.' + part
      entities.push({id, name:id, components:{
        Transform:{translation:middle.map((v, k) => +(v + at[k]).toFixed(6))}, Driver:{},
        Body:{kind:'dynamic', mass, group:i + 1, shape:{type:'capsule', radius, halfHeight}},
        Visual:{kind:'capsule', size:[radius * 2, (radius + halfHeight) * 2, radius * 2], color:COLORS[i % COLORS.length]}}})
      if (!parent) continue
      const turns = /Shin|Forearm/.test(part)
      joints.push({a:id, b:who + '.' + parent, anchorA:minus(joint, middle), anchorB:minus(joint, middles[parent]),
        kind:turns
          ? {type:'hinge', axisA:[1, 0, 0], axisB:[1, 0, 0], motorSpeed:5 + i % 5, maxTorque:60}
          : {type:'coneTwist', axisA:[0, 1, 0], axisB:[0, 1, 0], swing:.8, twist:[-.5, .5]}})
    }
  }
  return {
    game:{schema:1, id:'jointed-crowd', name:'Jointed crowd', scene:'main', seed:1, tickLimit, rules:'game',
      terrain:{form:'flat', water:'dry'}, environment:{},
      play:{state:{}, controls:{move:false, actions:[]}, physics:{joints}}},
    scene:{schema:1, scene:'main', entities}, scripts:{game:''}, assets:{}}
}
