// Original heraldry shared by the menu, roster, map, and result card.
const icons={
 sound:'M3 9h4l5-4v14l-5-4H3z M16 8q4 4 0 8 M19 5q7 7 0 14',
 muted:'M3 9h4l5-4v14l-5-4H3z M16 9l6 6M22 9l-6 6',
 settings:'M9 3l.8-1h4.4l.8 2.1 2.2 1.1 2.3-.3 2.1 3.7-1.4 1.9v3l1.4 1.9-2.1 3.7-2.3-.3-2.2 1.1-.8 2.1H9.8L9 19.9l-2.2-1.1-2.3.3-2.1-3.7 1.4-1.9v-3L2.4 8.6l2.1-3.7 2.3.3L9 4.1z M15.8 12a3.8 3.8 0 1 1-7.6 0 3.8 3.8 0 1 1 7.6 0',
 view:'M1.6 12Q12-3.9 22.4 12 12 27.9 1.6 12z M15.7 12a3.7 3.7 0 1 1-7.4 0 3.7 3.7 0 1 1 7.4 0',
 book:'M2 4q6-1.3 10 2 4-3.3 10-2v15q-5.5-1.2-10 2-4.5-3.2-10-2z M12 6v15 M5 8q2-.3 4 1 M5 12q2-.3 4 1 M15 9q2-1.3 4-1 M15 13q2-1.3 4-1',
 close:'M5 5l14 14M19 5L5 19',
 back:'M20 12H4M12 4l-8 8 8 8',
 next:'M4 12h16M12 4l8 8-8 8',
 arrow:'M2 12h20M15 5l7 7-7 7',
 play:'M6 3l14 9-14 9z',
 pause:'M6 4h4v16H6z M14 4h4v16h-4z',
 replay:'M5 7a9 9 0 1 1-1.3 8M5 2v5h5 M10 9l5 3-5 3z',
 menu:'M3 6h18M3 12h18M3 18h18',
 save:'M4 3h12l5 5v13H3V3zM7 3v6h9V3M7 21v-8h10v8',
 upload:'M12 16V3M6 9l6-6 6 6M3 15v6h18v-6',
 download:'M12 3v13M6 10l6 6 6-6M3 16v5h18v-5',
 compass:'M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0 M16 7l-2.4 6.2L7 17l3.4-6.8z',
 focus:'M3 8V3h5M16 3h5v5M21 16v5h-5M8 21H3v-5M16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0',
 overview:'M1 5l7-2 8 3 7-2v15l-7 2-8-3-7 2zM8 3v15M16 6v15',
 in:'M4 12h16M12 4v16',out:'M4 12h16',
 advance:'M5 19l7-7 7 7M5 11l7-7 7 7',
 hold:'M12 2l8 3v6q0 6-8 11-8-5-8-11V5zM8 11h8',
 rally:'M5 22V3M5 4q4-3 8 0t8-1v11q-4 3-8 0t-8 1',
 regroup:'M3 8V3h5M21 8V3h-5M3 16v5h5M21 16v5h-5M3 3l7 7M21 3l-7 7M3 21l7-7M21 21l-7-7',
 queue:'M2 5h14M2 11h11M2 17h9M18 12v10M13 17h10',
 all:'M8 5l4-2 4 2v7q0 3-4 6-4-3-4-6zM5 7L2 8v6q0 3 4 6l2-2M19 7l3 1v6q0 3-4 6l-2-2',
 check:'M3 12l6 6L21 5',
 clock:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 6v6l4 2',
 coin:'M20 12a8 8 0 1 1-16 0 8 8 0 1 1 16 0M12 6v12M7 12h10',
 foot:'M4 10q0-7 8-8 8 1 8 8v3h-2v7l-4 2v-8h-4v8l-4-2v-7H4zM4 11h16M12 2v9',
 cavalry:'M5 21q8-6 8-10L5 14l-2-3 6-7-1-3 6 3 3-2v4q5 6 3 15zM10 8h1M16 8q.5 6-4 10',
 siege:'M21 14a8 8 0 1 1-16 0 8 8 0 1 1 16 0M13 6v16M5 14h16M7.4 8.4l11.2 11.2M7.4 19.6L18.6 8.4M4 6V2h6M16 2h5v4',
 flag:'M5 22V3M5 4h15l-4 5 4 5H5',
 crown:'M3 6l5 4 4-7 4 7 5-4-2 11H5z M5 20h14',
 chev:'M7 4l9 8-9 8',
 camera:'M8 6l2-3h5l2 3h5v14H2V6zM16 13a4 4 0 1 1-8 0 4 4 0 1 1 8 0',
 fullscreen:'M3 9V3h6M15 3h6v6M21 15v6h-6M9 21H3v-6',
 drag:'M12 2v20M8 6l4-4 4 4M8 18l4 4 4-4M2 12h20M6 8l-4 4 4 4M18 8l4 4-4 4',
 keyboard:'M2 5h20v14H2zM5 9h1M9 9h1M13 9h1M17 9h1M5 12h1M9 12h1M13 12h1M17 12h1M8 15h8'
}
export const icon=(id,size=20)=>'<svg class="glyph" aria-hidden="true" width="'+size+'" height="'+size+'" viewBox="0 0 24 24" fill="'+(['play','pause'].includes(id)?'currentColor':'none')+'" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="'+(icons[id]||icons.flag)+'"/></svg>'
export const stamp=(el,id)=>{el.innerHTML=icon(id)}
const devices={
 oak:'M0-17C-3-17-5-13-4-10C-10-15-12-9-9-6C-16-8-15-2-10 2C-16 3-12 9-6 10L-2 13-1 18H1L2 13 6 10C12 9 16 3 10 2C15-2 16-8 9-6C12-9 10-15 4-10C5-13 3-17 0-17M0-11L1 4 7-1 1 7 0 13-1 7-7 1-1 4Z',
 sun:'M0-18L3-11 9-15 8-8 16-9 11-3 18 0 11 3 16 9 8 8 9 16 3 11 0 18-3 11-9 16-8 8-16 9-11 3-18 0-11-3-16-9-8-8-9-15-3-11Z M0-9a9 9 0 1 0 .01 0M0-7a7 7 0 1 0 .01 0',
 river:'M-15-8q8-8 15-3t15-2v5q-8 8-15 3t-15 2zM-15 1q8-8 15-3t15-2v5q-8 8-15 3t-15 2zM-15 10q8-8 15-3t15-2v5q-8 8-15 3t-15 2z',
 thorn:'M0-19L14 0 0 19-14 0ZM0-9L6.5 0 0 9-6.5 0ZM0-4L3 0 0 4-3 0Z'
}
let nextId=0
export function shield(army,size=54,pattern=true) {
  if(!army)return ''
  const n='crest'+(++nextId)
  const leaf=devices[army.emblem]||devices.oak
  const rim=army.emblem==='sun'?'#ffdf8a':'#eac576'
  const color=army.emblem==='sun'?'#5e300b':'#ffedbc'
  const shape='M4 4Q18 6 32 1Q46 6 60 4V30Q60 58 32 75Q4 58 4 30Z'
  return '<svg aria-hidden="true" class="crest" width="'+size+'" height="'+(size*1.2)+'" viewBox="0 0 64 77"><defs><linearGradient id="'+n+'" x2=".28" y2="1"><stop stop-color="#fff" stop-opacity=".17"/><stop offset=".38" stop-opacity=".04"/><stop offset="1" stop-opacity=".57"/></linearGradient></defs>'+
  '<path d="'+shape+'" fill="'+army.color+'" stroke="'+rim+'" stroke-width="2.5"/><path d="'+shape+'" fill="url(#'+n+')"/>'+
  (pattern?'<path d="'+shape+'" transform="translate(3.85 4.14) scale(.88)" stroke="'+rim+'" stroke-opacity=".72" fill="none" stroke-width="1.25"/>':'')+
  '<path fill="#fff" opacity=".085" d="M5 6Q18 7 32 2V73Q5 56 5 30Z"/>'+
  '<path fill="'+color+'" fill-rule="evenodd" transform="translate(32 34) scale(1.17)" d="'+leaf+'"/></svg>'
}
export function emblemPath(army){return new Path2D(devices[army.emblem]||devices.oak)}
export function hydrateIcons(root=document) {
  root.querySelectorAll('[data-icon]').forEach(e=>{e.innerHTML=icon(e.dataset.icon,Number(e.dataset.size)||20)})
}
