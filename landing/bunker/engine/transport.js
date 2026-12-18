// Probe the static room from the entrance. All live elements are excluded.
const s=C.scene,cam=s.camera
for(const o of D.collections.get('07 • Scroll track').objects)o.hide_render=true
cam.data.lens=36*9/32/Math.tan(63.48*Math.PI/360)
cam.data.shift_y=0
cam.rotation_euler=Vector([-.23,3.6,-.025]).sub(cam.location).to_track_quat('-Z','Y').to_euler()
s.frame_set(1)
C.view_layer.update()
return {lens:cam.data.lens,pos:cam.location.toArray(),angle:cam.rotation_euler.toArray(),hidden:D.collections.get('07 • Scroll track').objects.length}
