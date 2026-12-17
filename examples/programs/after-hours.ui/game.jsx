// @use play

function handle(e,s,u){options(e,s,u)}
function view(v){
 const g=v.game,s=g.state||{}
 if(g.phase==="menu")return <Menu chapter="Night court    /    01" start="Take the court" tips="Hold Space or click and hold. Release in the green zone. Move with WASD."/>
 const charge=Math.min(100,100*s.charge/68),target=(s.target||42)*100/68
 return <>
   <screen id="court">
    <panel class="score">
      <Pill value={s.made+"/5"} label="Buckets"/>
      <Pill value={(8-s.attempts)} label="Left"/>
      <Pill value={s.streak} label="Streak"/>
    </panel>
    {!s.air&&<panel class="power" id="timing">
      <text class="meter-hint">{s.charge?"RELEASE ON GREEN":"HOLD TO SHOOT"}</text>
      <panel class="rail">
        <panel id="fill" style={{width:charge+"%"}}/>
        <panel id="zone" style={{left:(target-7)+"%"}}/>
        <panel id="needle" style={{left:charge+"%"}}/>
      </panel>
    </panel>}
    {s.air>0&&!!s.call&&<text id="call">{s.call}</text>}
   </screen>
   <Overlay success="Five in the bag" failure="Out of shots"/>
 </>
}
