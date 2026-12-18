// Keep repeated printing on a can consistent from every angle.
const tins=Array.from(D.collections.get('20 • Abandoned meals').objects).filter(o=>o.name.startsWith('Ration tin'))
for(const [i,tin] of tins.entries()){
 const label=['BEEF','PEAS','SOUP'][i%3]
 for(const child of tin.children)if(child.name.startsWith('Tin label'))child.data.body=label
}
const packed=Array.from(D.images).filter(i=>i.packed_file)
if(packed.length!==11)throw new Error('Expected eight source maps and three stain masks')
return {tins:tins.length,packed:packed.length,validation:await ba.scene.validate({})}
