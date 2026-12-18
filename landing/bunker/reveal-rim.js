const obj=n=>D.objects.get(n),heart=obj('White heat')
obj('Witness').location.x=-.288
obj('Wall behind witness').location.x=-.29
obj('Wall behind witness').data.energy=218
obj('Stopped time').rotation_euler=[.06,-.232,-1.12]
heart.rotation_euler=[-.48,.16,.09]
for(const [frame,r] of [[1,.095],[4,.418],[9,.57],[13,.61],[86,.61],[95,1.02],[103,2.38],[108,3.05]]){
 heart.scale=[r,r,r*.868];heart.keyframe_insert('scale',{frame})
}
C.scene.frame_set(1);return true
