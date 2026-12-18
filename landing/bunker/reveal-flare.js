// From Frozen-Turn.blend. Make the hot parts of each VDB distinct from the soot.
// Distort in object space so every fold stays fixed through the camera orbit.
const s=C.scene
const materials=new Set()
const get=n=>D.objects.get(n)
for(const name of ['White heat','Stopped time','Ground flame','Secondary flame','The last roof']){
 const o=get(name),m=o.data.materials[0],nt=m.node_tree
 if(materials.has(m.name))continue
 materials.add(m.name)
 const big=name==='The last roof',core=name==='White heat'
 const vol=nt.nodes.get('Principled Volume'),energy=nt.nodes.get('Math')
 const add=t=>nt.nodes.new('ShaderNode'+t)
 const input=(n,i,a)=>typeof a==='number'?n.inputs[i].default_value=a:nt.links.new(a,n.inputs[i])
 function math(op,a,b){
  const n=add('Math');n.operation=op;input(n,0,a);input(n,1,b)
  return n.outputs[0]
 }
 const uv=add('TexCoord').outputs.get('Object')
 const squash=add('VectorMath');squash.operation='MULTIPLY'
 squash.inputs[1].default_value=[1,1,.59];input(squash,0,uv)
 const noise=add('TexNoise');input(noise,0,squash.outputs[0])
 noise.inputs.get('Scale').default_value=big?4.9:4.18
 noise.inputs.get('Detail').default_value=4.7
 noise.inputs.get('Roughness').default_value=.64
 noise.inputs.get('Distortion').default_value=.86
 const heat=noise.outputs.get('Fac')
 const ramp=add('ValToRGB'),e=ramp.color_ramp.elements
 e[0].position=.395;e[0].color=[.00024,.000012,0,1]
 e[1].position=.664;e[1].color=[1,.81,.25,1]
 for(const [t,r,g,b] of [[.472,.011,.0005,.00001],[.519,.205,.009,.00008],[.571,1,.177,.001],[.617,1,.47,.011]]){
  e.new(t).color=[r,g,b,1]
 }
 input(ramp,0,heat)
 nt.links.new(ramp.outputs[0],vol.inputs.get('Emission Color'))
 const intensity=math('MULTIPLY',energy.outputs[0],big?2.55:core?3.75:3.36)
 nt.links.new(intensity,vol.inputs.get('Emission Strength'))
 vol.inputs.get('Blackbody Intensity').default_value=.006
 vol.inputs.get('Density').default_value=big?6.8:3.25
 vol.inputs.get('Color').default_value=[.065,.052,.043,1]
}
s.frame_set(12)
return Array.from(materials)
