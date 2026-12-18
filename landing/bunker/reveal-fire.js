const tree=D.materials.get('Billowing ash').node_tree,vol=tree.nodes.get('Principled Volume')
const field=tree.nodes.new('ShaderNodeAttribute');field.attribute_name='flame'
const scale=tree.nodes.new('ShaderNodeMath');scale.operation='MULTIPLY'
tree.links.new(field.outputs.get('Fac'),scale.inputs[0])
tree.links.new(scale.outputs[0],vol.inputs.get('Emission Strength'))
vol.inputs.get('Emission Color').default_value=[1,.12,.006,1]
vol.inputs.get('Density').default_value=4.7
for(const [frame,power] of [[1,0],[7,85],[12,38],[19,17],[34,.55],[49,0]]){
 scale.inputs[1].default_value=power;scale.inputs[1].keyframe_insert('default_value',{frame})
}
return true
