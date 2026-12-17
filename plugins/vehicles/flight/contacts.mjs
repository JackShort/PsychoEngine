// Public sealed-player ledger. Compare each rendered actor transform against
// the exact committed extension tick consumed by that Psychoscript step.
import {fs,path,assert,folder,load,save,recording,g,advance,measurement,x,y,z,mul,rotate,add,diff} from './ledger.mjs'
const errors={deflectionRad:0,rotation:0,wheelMetres:0,propSpin:0}
const check=(k,a,b)=>{const d=diff(a,b);errors[k]=Math.max(errors[k],d)}
let prev
let peakHeight=0,peakBank=0,peakCrosswind=0,maxOffset=0,landingImpulse=0
const transitions=[],rows=[]
let earlier=4
for(let i=1;i<=recording.ticks;i++){
 const p=advance(),s=p.state
 if(prev){
   const b=prev.extensions.vehicles.components.airframe
   const root=prev.poses.airframe
   assert.equal(s.resultTick,i-1)
   assert.equal(s.contacts,b.Vehicle.contacts)
   assert.equal(b.Parts.tick,i-1)
   const angles=[]
   for(const [index,name] of ['elevator','fin','wingLeft','wingRight'].entries()){
      const j=s.wires[name].index
      const a=b.Parts.applied[j][0]*b.Parts.tuning[j][2]
      angles.push(a)
      check('deflectionRad',[a],[s.deflections[index]])
      const node=['tailplane','rudder','aileronL','aileronR'][index]
      const rot=[x(a),y(-a),mul(z(-.069),x(.055+a)),mul(z(.069),x(.055+a))][index]
      check('rotation',mul(root.rotation,rot),p.poses[node].rotation)
   }
   const prop=s.wires.prop.index
   check('propSpin',mul(root.rotation,z(b.Parts.motion[prop][3])),p.poses.propeller.rotation)
   const loads=[]
   for(let j=0;j<4;j++){
      const [sx,sy,sz]=b.Vehicle.mounts[j]
      const pt=add(root.translation,rotate(root.rotation,[sx,sy-b.Vehicle.wheels[j][0],sz]))
      check('wheelMetres',pt,p.poses['wheel'+j].translation)
      loads.push(b.Vehicle.forces[j][2])
   }
   peakHeight=Math.max(peakHeight,s.h)
   peakBank=Math.max(peakBank,Math.abs(s.bank))
   peakCrosswind=Math.max(peakCrosswind,s.windAtWing[0])
   maxOffset=Math.max(maxOffset,s.position[0])
   landingImpulse=Math.max(landingImpulse,s.landingImpulse)
   if(earlier!==s.contacts){transitions.push([i,i-1,earlier,s.contacts,s.h,s.velocity[1]]);earlier=s.contacts}
   rows.push([i,s.resultTick,s.phase,...s.position,...s.velocity,s.bank,s.pitch,s.heading,s.speed,
    s.windTick,...s.windAtWing,...angles,s.thrust,s.attack,s.contacts,...loads,...s.extensions,s.landingImpulse])
 }
 prev=p
}
const columns=['tick','sourceTick','phase','x','y','z','vx','vy','vz','bank','pitch','heading',
 'speed','windTick','windX','windY','windZ','elevator','fin','wingLeft','wingRight','thrust',
 'attack','gearContacts','loadFL','loadFR','loadRL','loadRR','strutFL','strutFR','strutRL','strutRR','landingImpulse']
fs.writeFileSync(path.join(folder,'flight.csv'),[columns,...rows].map(a=>a.join(',')).join('\n')+'\n')
const report={tickMs:measurement(),traceRows:rows.length,digest:g.digest(),peakHeight,peakBank,peakCrosswind,maxOffset,
              landingImpulse,transitions,errors}
save('contacts',report)
console.log(report)
assert.equal(g.digest(),load('parity').native)
assert(peakHeight>30&&peakBank>.2&&peakCrosswind===5&&maxOffset>35)
assert(errors.deflectionRad<.00001&&errors.rotation<.00001&&errors.propSpin<.00001&&errors.wheelMetres<.0004)
assert.deepEqual(transitions.map(t=>t.slice(2,4)),[[4,2],[2,0],[0,2],[2,3],[3,4]])
assert(landingImpulse>0&&transitions[2][5]<0&&transitions[2][5]>-1.8)
