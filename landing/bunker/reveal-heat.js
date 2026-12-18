const tree=D.materials.get('Billowing ash').node_tree,vol=tree.nodes.get('Principled Volume')
vol.inputs.get('Temperature').default_value=1
vol.inputs.get('Blackbody Intensity').default_value=.52
vol.inputs.get('Density').default_value=1.1
return {temp:vol.inputs.get('Temperature Attribute').default_value}
