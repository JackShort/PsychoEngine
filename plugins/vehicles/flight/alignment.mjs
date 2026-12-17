// Read only public Game.ledger() entries from the exact exported module.
import {fs,path,assert,folder,load,save,release,recording,g,advance,measurement,y,z,mul,rotate,add,diff} from './ledger.mjs'
const space=release.preset==='spacecraft'
const rows=[],transitions=[]
const columns=['tick','sourceTick','phase','x','y','z','vx','vy','vz','speed','heading','yawRate']
columns.push(...space?['leftN','rightN','momentNm','rangeM','leftCommand','rightCommand']:
  ['probes','gapM','liftN','verticalSupportMps','fanN','fanSpin','heightOfPlatform',
   'frontLeftN','frontRightN','rearLeftN','rearRightN','frontLeftGap','frontRightGap','rearLeftGap','rearRightGap'])
const errors={position:0,attitude:0,speed:0,force:0,fan:0}
const compare=(k,a,b)=>{errors[k]=Math.max(errors[k],diff(a,b))}
let previous,entry
let peakTurn=0,peakSupport=0,peakPad=0,loss=0,minGap=Infinity
let stationKeeping=0,cutoff=0,peakFall=0
for(let tick=1;tick<=recording.ticks;tick++){
 const p=advance(),s=p.state
 if(!previous){previous=p;continue}
 const m=previous.extensions.vehicles.components.craft.Parts
 const body=previous.physics.bodies.craft.pose
 const pose=p.poses.shell
 const slot=name=>s.bindings[name].index
 assert.equal(s.sourceTick,tick-1)
 assert.equal(m.tick,tick-1)
 assert.equal(m.count,space?2:5)
 compare('position',pose.translation,body.translation)
 compare('attitude',pose.rotation,body.rotation)
 compare('speed',[s.speed],[Math.hypot(...body.velocity)])
 const row=[tick,s.sourceTick,s.phase,...s.position,...s.velocity,s.speed,s.heading,s.yawRate]
 if(s.phase!==entry)transitions.push({tick,phase:s.phase,at:s.position})
 entry=s.phase
 if(space){
   for(const name of ['left','right']){
     const j=slot(name)
     assert.equal(m.source[j],5)
     assert.equal(p.poses[name+'Jet'].visible,s[name]>1)
     compare('position',p.poses[name+'Jet'].translation,add(body.translation,rotate(body.rotation,m.mounts[j])))
     compare('force',[s[name]],[Math.hypot(...m.force[j])])
   }
   peakTurn=Math.max(peakTurn,Math.abs(s.moment))
   if(s.acquired)stationKeeping++
   if(tick===61){
     assert(Math.abs(s.velocity[2]+1)<.001)
     assert(Math.abs(s.yawRate)<1e-6)
   }
   if(tick>=130&&tick<=239){
     assert.deepEqual([s.left,s.right],[0,0])
     assert(Math.abs(s.velocity[2]+2)<.001)
     cutoff++
   }
   row.push(s.left,s.right,s.moment,s.range,m.applied[slot('left')][0],m.applied[slot('right')][0])
 }else{
   const forces=[],gaps=[]
   let supported=0
   for(const name of ['frontLeft','frontRight','rearLeft','rearRight']){
     const j=slot(name)
     const thrust=Math.hypot(...m.force[j])
     assert(thrust<=m.tuning[j][3]+.005)
     if(m.available[j]){
       supported++
       minGap=Math.min(minGap,m.state[j][3])
       peakSupport=Math.max(peakSupport,m.velocity[j][1])
     }else{
       assert(m.limit[j]&64)
       assert.equal(thrust,0)
     }
     peakPad=Math.max(peakPad,thrust)
     compare('position',p.poses[name+'Pad'].translation,add(body.translation,rotate(body.rotation,m.mounts[j])))
     assert.equal(p.poses[name+'Pad'].visible,m.force[j][1]>60)
     forces.push(m.force[j][1])
     gaps.push(m.available[j]?m.state[j][3]:'')
   }
   assert.equal(s.probes,supported)
   compare('force',[s.lift],[forces.reduce((x,y)=>x+y,0)])
   if(tick>260&&tick<=420)assert(Math.abs(s.gap-1.3)<.005)
   if(supported===0){
      assert.equal(s.lift,0)
      peakFall=Math.max(peakFall,-s.velocity[1])
      loss++
   }
   const fan=slot('fan')
   const [angle,,,phase]=m.motion[fan]
   compare('fan',p.poses.blades.rotation,mul(body.rotation,mul(y(-angle),z(phase))))
   row.push(s.probes,s.gap,s.lift,s.platform,s.fan,phase,s.platformY,...forces,...gaps)
 }
 rows.push(row)
 previous=p
}
fs.writeFileSync(path.join(folder,'flight.csv'),[columns,...rows].map(a=>a.join(',')).join('\n')+'\n')
const report={traceRows:rows.length,digest:g.digest(),transitions,errors,tickMs:measurement(),
  ...(space?{peakTurn,cutoff,stationKeeping,range:previous.state.range,speed:previous.state.speed}:
  {peakSupport,peakPad,loss,minGap,peakFall,endSpeed:previous.state.speed})}
save('contacts',report)
console.log(report)
assert.equal(report.digest,load('parity').native)
assert(errors.position<.0002&&errors.attitude<.00001&&errors.speed<.00001&&errors.force<.01&&errors.fan<.00001)
if(space)assert(peakTurn>490&&cutoff===110&&stationKeeping>=130&&report.range<.03&&report.speed<.001)
else assert(peakSupport>.31&&loss>=25&&peakFall>6&&minGap>1&&peakPad>7200&&report.endSpeed<.04)
