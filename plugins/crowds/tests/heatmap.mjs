// A portable chart of physical play traces. The JSON sidecar keeps the numeric data.
export function chart(scenario, cells, count, duration){
 if(!cells.length)return ""
 const axis=k=>cells.map(row=>row[k])
 const left=Math.min(...axis(0)),right=Math.max(...axis(0))+1
 const low=Math.min(...axis(1)),high=Math.max(...axis(1))+1
 const w=right-left,h=high-low,scale=Math.min(38,748/w,602/h)
 const x0=438-scale*w/2,y0=391-scale*h/2
 const density=Math.max(...axis(2)),speed=Math.max(.01,...axis(3)),wait=Math.max(...axis(6))
 const map=(x,z)=>[x0+scale*(x-left),y0+scale*(high-1-z)]
 const color=t=>{
   const keys=[[26,43,59],[18,113,137],[86,202,186],[255,217,131]]
   const q=Math.min(2,Math.floor(3*t)),f=3*t-q
   return "rgb("+keys[q].map((a,i)=>Math.round(a*(1-f)+keys[q+1][i]*f)).join(",")+")"
 }
 const text=(x,y,label,size=13,fill="#bdcfd9",anchor="start")=>
   '<text x="'+x+'" y="'+y+'" text-anchor="'+anchor+'" font-size="'+size+'" fill="'+fill+'">'+label+'</text>'
 const esc=s=>s.replaceAll("&","&amp;").replaceAll("<","&lt;").replaceAll(">","&gt;")
 let svg='<svg xmlns="http://www.w3.org/2000/svg" width="900" height="826" viewBox="0 0 900 826" font-family="system-ui, sans-serif">'
 svg+='<rect width="900" height="826" fill="#0E1B26"/>'
 svg+=text(44,42,esc(scenario)+"   /   movement density",24,"#F6FBFA")+text(44,66,count+" members   ·   "+duration.toFixed(2)+" seconds   ·   all heights projected onto a 1 m grid")
 for(let i=left;i<right;i+=Math.max(1,Math.ceil(w/14)))svg+=text(map(i,0)[0]+scale*.5,y0+scale*h+18,i,11,"#8EA7B8","middle")
 for(let j=low;j<high;j+=Math.max(1,Math.ceil(h/16)))svg+=text(x0-10,map(0,j)[1]+scale*.5+4,j,11,"#8EA7B8","end")
 svg+=text(x0+scale*w+14,y0+scale*h+18,"X",12)+text(x0-14,y0-6,"Z",12)
 for(const [x,z,n,v,u,w,delay] of cells){
   const [a,b]=map(x,z),cx=a+scale/2,cy=b+scale/2
   const tip=[cx+.42*scale*u/speed,cy-.42*scale*w/speed]
   svg+='<g><title>('+x+', '+z+') · '+n.toFixed(3)+' members/m² · '+v.toFixed(2)+' m/s · '+delay.toFixed(2)+' s waiting</title>'
   svg+='<rect x="'+a+'" y="'+b+'" width="'+(scale-.35)+'" height="'+(scale-.35)+'" fill="'+color(n/density)+'"/>'
   if(delay>0)svg+='<circle cx="'+cx+'" cy="'+cy+'" r="'+Math.max(.9,.37*scale*Math.sqrt(delay/wait))+'" fill="none" stroke="#ff926b" stroke-width="1.4"/>'
   if(Math.hypot(u,w)>.12){
    svg+='<path stroke="#f5fcff" stroke-width="1.3" d="M'+cx+' '+cy+' L'+tip.join(" ")+'"/><circle cx="'+tip[0]+'" cy="'+tip[1]+'" r="1.6" fill="#f5fcff"/>'
   }
   svg+='</g>'
 }
 for(let i=0;i<256;i++)svg+='<rect x="'+(45+i)+'" y="751" width="1.1" height="10" fill="'+color(i/255)+'"/>'
 svg+=text(45,781,"0")+text(301,781,density.toFixed(3)+" mean members/m²",13,"#bed2db","end")
 svg+=text(350,761,"White stem and tip show mean velocity. Scale max "+speed.toFixed(2)+" m/s")
 svg+=text(350,782,"Orange rings show time waiting. Peak "+wait.toFixed(2)+" member-seconds")
 return svg+"</svg>\n"
}
