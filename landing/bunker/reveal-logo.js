// Paths traced in the original docs/assets/psycho-engine-banner.png coordinates.
// Keep the letterforms. Stack the two words for the widescreen aerial.
export const rows=[
 [
 // P
 [[494,337],[503,246],[509,158]],[[483,198],[548,130],[579,129],[584,154],[558,192],[508,234]],
 // S
 [[693,178],[684,155],[633,176],[594,216],[654,228],[679,267],[652,307],[584,339],[611,315],[651,295]],
 // Y
 [[704,124],[715,181],[736,226],[824,123]],[[737,221],[710,355]],
 // C and cross stroke of H
 [[906,191],[889,161],[839,195],[805,299],[837,327],[927,265],[1030,213]],
 [[851,218],[822,294],[835,310],[896,286]],
 [[951,145],[932,338]],[[1016,128],[988,350]],
 // O
 [[1081,321],[1050,319],[1042,258],[1073,192],[1102,154],[1121,194],[1125,257],[1081,321]],[[1066,209],[1085,181],[1109,165]]
 ],
 [
 // E
 [[1206,197],[1313,127]],[[1240,182],[1219,343],[1302,294],[1228,322]],[[1199,264],[1294,207]],
 // N
 [[1320,329],[1348,156],[1393,331],[1423,149]],
 // G
 [[1528,160],[1509,137],[1445,214],[1432,297],[1468,326],[1538,213],[1467,250],[1526,228]],[[1538,213],[1490,350]],
 // I
 [[1544,208],[1617,157]],[[1583,184],[1560,320]],[[1530,336],[1605,295]],
 // N
 [[1604,355],[1640,131],[1677,300],[1719,139]],[[1714,149],[1691,286]],
 // E
 [[1721,204],[1833,158]],[[1754,194],[1709,355],[1815,277]],[[1709,270],[1815,207]]
 ]
]
export const anchor=[541,175]
export const sx=3.04,sy=2.04
export const center=[(804-anchor[0])*sx,-(370-anchor[1])*sy]
export const top=2430
const lines=[]
for(let line=0;line<2;line++)for(const path of rows[line]){
 const pts=path.map(([x,y])=>[(x-anchor[0]-(line?715:0))*sx,(anchor[1]-y-line*265)*sy])
 for(let i=1;i<pts.length;i++){
   const [x,y]=pts[i-1],dx=pts[i][0]-x,dy=pts[i][1]-y
   const l=Math.hypot(dx,dy)
   lines.push({x,y,dx,dy,l,a:i===1,b:i===pts.length-1})
 }
}
// Sample a continuous contour against an orthogonal floor plan. The final
// opening is the negative space inside the P, centred on the camera origin.
export function distance(x,y){
 let d=1e6
 for(const seg of lines){
  const dx=x-seg.x,dy=y-seg.y
  if(Math.abs(dx)>Math.abs(seg.dx)+70||Math.abs(dy)>Math.abs(seg.dy)+70)continue
  const t=Math.min(1,Math.max(0,(dx*seg.dx+dy*seg.dy)/(seg.l*seg.l)))
  const tip=Math.min(seg.a?t*seg.l:100,seg.b?(1-t)*seg.l:100)
  const taper=Math.min(1,.21+tip/48)
  d=Math.min(d,Math.hypot(dx-t*seg.dx,dy-t*seg.dy)-19.6*taper)
 }
 return d
}
