D.objects.remove(D.objects.get('Emergency spill'),{do_unlink:true})
let s=C.scene
s.frame_set(1)
const validation=await ba.scene.validate({})
if(!validation.ok)throw new Error(JSON.stringify(validation))
const saved=await ba.session.save({path:params.path,compress:true})
return {validation,saved}
