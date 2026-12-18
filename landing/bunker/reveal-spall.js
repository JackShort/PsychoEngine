const gain=D.materials.get('Billowing ash').node_tree.nodes.get('Math').inputs[1]
for(const [frame,power] of [[1,0],[7,85],[12,15],[19,3.5],[34,.42],[49,0]]){
 gain.default_value=power;gain.keyframe_insert('default_value',{frame})
}
const l=D.lights.get('Breach')
for(let [frame,w] of [[42,4800],[66,4400],[88,4400]]){
 l.energy=w;l.keyframe_insert('energy',{frame})
}
C.scene.frame_set(88);return true
