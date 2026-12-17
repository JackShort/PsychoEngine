"""WebGPU presentation from the latest committed snapshot, independent of render cadence."""
from pathlib import Path
SHADERS=Path(__file__).resolve().parent/'shaders'

def graph():
    def texture(w,h):
        return dict(kind='texture',format='rgba16float',extent=[w,h])
    def buffer(size,fmt='vec4f',**kw):
        return dict(kind='buffer',format=fmt,bytes=size,**kw)
    resources=dict(
        flow=buffer(27136,channel='field'), kernels=buffer(2*64**3*4,'atomic'),
        fields=texture(512,1024), lit=texture(512,1024), diagnostics=buffer(16*16*2),
        radiance=texture(512,576), ranges=texture(512,576), scattering=texture(512,576))
    shaders,passes={},[]
    def stage(name,mode,pieces,reads,writes=(),groups=None,workgroup=(8,8,1),**options):
        shaders[name]='\n'.join((SHADERS/(s+'.wgsl')).read_text() for s in pieces.split()+[name])
        bindings=[]
        for ref in reads.split()+list(writes):
            res,_,alias=ref.partition(':')
            rw=('write' if resources[res]['kind']=='texture' else 'readWrite') if ref in writes else 'read'
            bindings.append(dict(name=alias or res,resource=res,access=rw))
        desc=dict(id=name,stage=mode,shader=name,bindings=bindings,**options)
        if groups:desc.update(groups=list(groups),workgroup=list(workgroup))
        passes.append(desc)
    brick=(8,8,32)
    block=(8,8,4)
    stage('clearMass','update','common','flow',['kernels'],brick,block)
    stage('splat','update','common','flow',['kernels'],(96,2,2),block)
    stage('reconstruct','update','common field noise','flow',['fields','kernels'],brick,block)
    stage('illuminate','compute','common atlas','flow fields @clamp:linearClamp',['lit'],brick,block)
    stage('survey','compute','common atlas field','flow lit @clamp:linearClamp',['diagnostics'],(2,1,1),(4,1,1))
    stage('integrate','compute','common atlas noise surface normals optics preview',
          'flow lit @clamp:linearClamp @scene:scene @sky:dome @repeat:tile',
          ['radiance','ranges','scattering'],(256,288,2),(64,2,1))
    stage('resolve','post','common atlas noise surface normals optics lighting coverage','flow radiance ranges scattering @clamp:linearClamp @scene:scene lit @sky:dome @repeat:tile',vertices=3,lighting=dict(version=1,directional=True))
    stage('glints','draw','common atlas normals coverage','flow radiance ranges scattering @clamp:linearClamp @scene:scene lit',
          vertices=3,instances=4,depth='none',blend='add',lighting=dict(version=1,local=True))
    stage('spray','draw','common noise','flow',vertices=6,instances=2*96*6,depth='test',blend='alpha',lighting=dict(version=1,directional=True,local=True))
    return dict(resources=resources,shaders=shaders,passes=passes)
