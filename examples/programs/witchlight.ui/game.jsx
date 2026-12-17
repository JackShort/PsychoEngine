// @use play
function handle(e,s,u){options(e,s,u)}
function view(v){
 const g=v.game,h=g.hud||{},s=g.state||{}
 if(g.phase==="menu")return <Menu chapter="The last crossing" start="Enter the wood" tips="WASD to walk. Drag to look. Shift to run. Hold Space at a shrine."/>
 return <>
   <screen id="quest">
     <panel class="score">
       <text class="chapter-no">{s.stage===0?"I":s.stage===1?"II":"III"}</text>
       <text class="objective">{h.task}</text>
       {!h.waiting&&!s.celebrate&&<text class="eyebrow">{h.distance+" m"}</text>}
     </panel>
     {!!h.target&&!s.celebrate&&!h.waiting&&<panel id="northstar" class="sigil" world={h.target}/>}
     {!!h.spell&&<panel class="cast"><text class="incant">{g.touch?"Hold Cast":"Hold Space to cast"}</text>
       <panel class="progress"><panel class="shine" style={{width:Math.round(s.channel*100/48)+"%"}}/></panel></panel>}
     {h.waiting&&<panel class="threshold"/>}
     {g.touch&&<panel class="touch"><Hold name="moveY">Walk</Hold><Hold name="cast">Cast</Hold></panel>}
   </screen>
   <Overlay success="A new dawn" failure="The light fades"/>
 </>
}
