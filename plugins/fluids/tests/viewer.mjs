// Static, local vector slice inspection. The enclosing report embeds layers.
const select=id=>document.getElementById(id)
const time=select('time'),field=select('field'),slice=select('slice'),tips=select('data'),scale=select('scale')
const canvas=document.querySelector('canvas'),ctx=canvas.getContext('2d')
const solvers=['','Gas XY','Gas XYZ','Shallow XZ','FLIP XY','FLIP XYZ']
const channels=['Velocity X','Velocity Y','Velocity Z','Concentration / depth / occupancy','Heat','Pressure or impulse','Bed','Solid','Speed']
const fmt=v=>Number(v.toPrecision(5))
channels.forEach((name,j)=>field.add(new Option(name,String(j))))
layers.forEach((v,i)=>time.add(new Option('Tick '+v.tick+' · '+solvers[v.solver]+' '+v.region,String(i))))
field.value='3'
let locator
function refresh(reset){
 const v=layers[+time.value],shallow=v.solver===3
 const [nx,ny,nz]=v.resolution,n=nx,h=shallow?nz:ny,d=shallow?ny:nz
 slice.max=d-1
 if(reset)slice.value=Math.floor(d/2)
 const cut=+slice.value,k=+field.value,plane=shallow?2:1
 const cells=[]
 for(let i=0;i<h;i++)for(let j=0;j<n;j++){
   const data=v.data[j+nx*(shallow?cut+ny*i:i+ny*cut)]
   const speed=Math.hypot(...data.slice(0,3))
   cells.push({j,i,data,speed,value:k<8?data[k]:speed})
 }
 const low=Math.min(...cells.map(p=>p.value)),high=Math.max(...cells.map(p=>p.value))
 const peak=Math.max(...cells.map(p=>p.speed),.0001)
 const w=Math.min(930/n,567/h),x0=(1000-n*w)/2,y0=(630-h*w)/2
 const start=(x,y)=>[x0+x*w,y0+(h-y)*w]
 scale.textContent='Local '+(shallow?'Y':'Z')+' slice '+cut+' / '+(d-1)+'    ·    '+v.resolution.join(' × ')+' cells    ·    Range '+fmt(low)+' to '+fmt(high)+'    ·    Peak '+fmt(peak)+' m/s'
 tips.textContent='World centre ['+v.bounds.center.map(fmt)+']     Extents ['+v.bounds.extent.map(fmt)+']     '+v.particles.length+' liquid parcels'
 ctx.clearRect(0,0,1000,630)
 ctx.font='17px monospace'
 for(const p of cells){
   const [x,y]=start(p.j,p.i+1)
   const a=(p.value-low)/Math.max(1e-9,high-low)
   ctx.fillStyle='hsl('+(215-173*a)+' 67% '+(19+39*a)+'%)'
   ctx.fillRect(x,y,w-1,w-1)
   if(p.data[7]){
      ctx.save();ctx.beginPath();ctx.rect(x,y,w,w);ctx.clip()
      ctx.strokeStyle='#e2c592'
      for(let j=-w;j<w;j+=9){ctx.beginPath();ctx.moveTo(x+j,y);ctx.lineTo(x+j+w,y+w);ctx.stroke()}
      ctx.restore()
   }else if(select('arrows').checked&&p.speed>.0005){
      const dx=p.data[0],dy=-p.data[plane]
      const m=.37*w*Math.hypot(dx,dy)/peak
      if(m<1)continue
      ctx.save();ctx.translate(x+w/2,y+w/2);ctx.rotate(Math.atan2(dy,dx))
      ctx.lineWidth=1.5;ctx.strokeStyle='#f8f6df';ctx.beginPath()
      ctx.moveTo(-m*.55,0);ctx.lineTo(m,0);ctx.lineTo(m-4,3);ctx.moveTo(m,0);ctx.lineTo(m-4,-3);ctx.stroke()
      ctx.restore()
   }
 }
 if(select('beads').checked){
   const size=v.bounds.extent
   for(const p of v.particles){
     if(Math.min(d-1,Math.floor(p[2]*d/size[2]))!==cut)continue
     const [x,y]=start(p[0]*n/size[0],p[1]*h/size[1])
     ctx.fillStyle='#fff3af';ctx.beginPath();ctx.arc(x,y,4,0,Math.PI*2);ctx.fill()
   }
 }
 ctx.fillStyle='#b1fff1';ctx.fillText('+X →',x0+n*w-56,y0+h*w+23)
 ctx.fillText(shallow?'+Z ↑':'+Y ↑',x0,y0-9)
 locator=(x,y)=>{
   const j=Math.floor((x-x0)/w),i=h-1-Math.floor((y-y0)/w)
   if(j<0||i<0||j>=n||i>=h)return
   const c=cells[j+n*i]
   tips.textContent='Cell '+[j,shallow?cut:i,shallow?i:cut].join(', ')+'\n'+[...c.data,c.speed].map((x,k)=>channels[k]+'  '+fmt(x)).join('\n')
 }
}
canvas.addEventListener('mousemove',e=>locator(e.offsetX*1000/canvas.clientWidth,e.offsetY*630/canvas.clientHeight))
document.querySelectorAll('input,select').forEach(element=>element.oninput=()=>refresh(element===time))
refresh(true)
