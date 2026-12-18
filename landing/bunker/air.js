const nt=D.materials.get('Still air').node_tree
nt.nodes.remove(nt.nodes.get('Principled BSDF'))
D.objects.get('Haze').display_type='WIRE'
C.scene.frame_set(1)
return await ba.scene.validate({})
