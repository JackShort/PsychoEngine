import {light,aim} from './studio.js'
const obj=n=>D.objects.get(n)
obj('RATIONS').data.body='RESERVE'
obj('RATIONS.001').data.body='RATIONS'
obj('Ration tin.015').location=[-1.697,-.872,.074]
obj('Ration tin.015').rotation_euler[2]=-.164
obj('Ration tin.016').location=[-1.423,.44,.074]
obj('Ration tin.016').rotation_euler[2]=1.038
obj('Ration tin.018').location=[-.821,1.478,.074]
obj('Rotted loaf.002').location=[-1.263,-.969,.003]
obj('Rotted loaf.003').location=[-1.387,.107,.003]
const c=D.collections.get('20 • Abandoned meals')
let l=light(c,'Hatch reflection','AREA',[.241,4.52,1.929],[.57,.69,.7],8,.974)
aim(l,[1.236,6.3,1.41])
let f=light(c,'Return reflection','AREA',[.194,-1.439,1.13],[.51,.664,.695],5,.74)
aim(f,[1.45,-.354,.6])
C.scene.frame_set(1)
C.view_layer.update()
let test=await ba.scene.overlaps({objects:['Ration tin.015','Ration tin.016','Ration tin.018','Sunken apple.003','Rotted loaf.002','Rotted loaf.003','Ember • scroll'],exact:true,include_children:true,ignore_same_hierarchy:true,limit:5})
return {pairs:test.pairs,count:test.overlap_count,validation:await ba.scene.validate({})}
