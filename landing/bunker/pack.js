const s=C.scene
s.frame_set(1)
for(let img of D.images)if(img.source==='FILE'&&!img.packed_file)img.pack()
let packed=Array.from(D.images).filter(i=>!!i.packed_file).map(i=>i.name)
if(packed.length<8)throw new Error('Expected all eight Quixel maps to be packed')
return {packed,validation:await ba.scene.validate({})}
