// Rasterize the floor's scratch paths once. Only the white underline advances.
function drawLettering(canvas,underline,button,glyph){
  let ctx=canvas.getContext('2d')
  let seed=4086
  function random(){seed=seed*16807%2147483647;return seed/2147483647}
  const range=(lo,hi)=>lo+random()*(hi-lo)
  function cut([x,y],[u,v],radius){
    const dx=u-x,dy=v-y,len=Math.hypot(dx,dy)
    if(!len)return
    ctx.save()
    ctx.translate(x,y)
    ctx.rotate(Math.atan2(dy,dx))
    const steps=Math.max(6,Math.ceil(len/2.4))
    function scratch(start,stop,a,b,r,opacity){
      ctx.globalAlpha=opacity
      ctx.beginPath()
      for(const sign of [1,-1]){
        for(let i=0;i<=steps;i++){
          const t=sign>0?i/steps:1-i/steps
          const taper=Math.min(1,t*6,(1-t)*5)
          const edge=sign*r*range(.55,1.25)*(.04+taper)
          ctx.lineTo((start+(stop-start)*t)*len,a+(b-a)*t+edge)
        }
      }
      ctx.closePath()
      ctx.fill()
    }
    scratch(-.68*radius/len,1+radius/len,0,0,radius,range(.74,.98))
    for(const side of [-1,1])for(let j=0;j<4;j++){
      scratch(range(-.27,.25),range(.6,1.34),side*range(.3,1.6)*radius,
        side*range(.35,1.5)*radius,range(.05,.19)*radius,range(.3,.75))
    }
    ctx.restore()
  }
  function line(text,x,y,w,h){
    for(const char of text){
      if(char===' '){x+=.47*w;continue}
      const height=h*range(.92,1.054),base=y+range(-.039,.053)*h
      const pad=range(.078,.155)
      for(const path of glyph[char]){
        const pts=path.map(([a,b])=>[x+w*(.79*a+b*pad),base-b*height])
        for(let i=1;i<pts.length;i++)cut(pts[i-1],pts[i],h*range(.036,.058))
      }
      x+=w*(char==='I'?.48:1)
    }
  }
  ctx.translate(800,400)
  ctx.rotate(-.055)
  ctx.fillStyle='#dedcd0'
  line('LOADING YOUR',-636,-68,116,158)
  line('BUNKER',-657,233,221,259)
  ctx.globalCompositeOperation='destination-out'
  for(let i=0;i<38000;i++){
    ctx.globalAlpha=range(.1,.86)
    ctx.fillRect(range(-700,700),range(-260,260),range(.6,3.5),range(.5,3))
  }
  ctx=underline.getContext('2d')
  ctx.translate(800,400)
  ctx.rotate(-.055)
  ctx.fillStyle='#fff'
  cut([-615,335],[612,314],6)
  cut([-465,342],[506,309],2)

  ctx=button.getContext('2d')
  ctx.fillStyle='#f2eade'
  // Overlapping chisel marks let the four corners overshoot one another.
  cut([33,8],[29,201],5)
  cut([15,26],[880,20],4.4)
  cut([74,19],[856,25],2.3)
  cut([876,3],[870,204],4.8)
  cut([7,185],[890,181],5.3)
  cut([36,179],[743,189],2.4)
  line('VIEW ON GITHUB',206,143,52,78)
  ctx.save()
  ctx.translate(76,59)
  ctx.scale(5.7,5.7)
  ctx.fill(new Path2D('M8 0a8 8 0 0 0-2.53 15.59c.4.07.55-.17.55-.38l-.01-1.49c-2.23.49-2.69-.94-2.69-.94-.37-.93-.89-1.17-.89-1.17-.73-.5.05-.49.05-.49.81.06 1.23.83 1.23.83.71 1.22 1.87.87 2.33.67.07-.52.28-.87.51-1.07-1.78-.2-3.65-.89-3.65-3.96 0-.88.31-1.6.83-2.16-.08-.2-.36-1.02.08-2.13 0 0 .67-.22 2.2.82a7.65 7.65 0 0 1 4 0c1.53-1.04 2.2-.82 2.2-.82.44 1.11.16 1.93.08 2.13.52.56.83 1.28.83 2.16 0 3.08-1.88 3.75-3.66 3.95.29.25.54.74.54 1.5l-.01 2.17c0 .21.15.46.55.38A8 8 0 0 0 8 0Z'))
  ctx.restore()
  ctx.globalCompositeOperation='destination-out'
  for(let i=0;i<2000;i++){
    ctx.globalAlpha=range(.12,.8)
    ctx.fillRect(range(16,883),range(14,194),range(1,4),range(.5,2))
  }
}
