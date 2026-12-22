"""WebGPU presentation from the latest committed snapshot, independent of render cadence."""
from pathlib import Path
SHADERS=Path(__file__).resolve().parent/'shaders'

POOL=64**3
def graph():
    def texture(w,h):
        return dict(kind='texture',format='rgba16float',extent=[w,h])
    def buffer(size,fmt='vec4f',**kw):
        return dict(kind='buffer',format=fmt,bytes=size,**kw)
    resources=dict(
        flow=buffer(27136,channel='field'), kernels=buffer(2*64**3*4,'atomic'),
        fields=texture(512,1024), lit=texture(512,1024), diagnostics=buffer(16*16*2),
        radiance=texture(512,576), ranges=texture(512,576), scattering=texture(512,576),
        # The detailed grids. One pool of 512 bricks of 8x8x8 cells.
        spec=buffer(2*80*16,channel='detail'),ground=buffer(2*1024*4,'f32',channel='ground'),
        ctl=buffer(2*96*16),tally=buffer(64*4,'atomic'),
        cells=buffer(POOL*7*4,'atomic'),
        bodies=buffer(131072*32),fine=buffer(POOL*16,'atomic'),
        sheet=texture(1024,640),draft=texture(1024,640),
        press=buffer(POOL*4,'f32'),rhs=buffer(POOL*4,'f32'),mask=buffer(POOL*4,'u32'),
        bricks=buffer(512*4*16),glow=texture(256,32),sunmap=texture(512,256),
        **{k:texture(512,640) for k in ('va','vb','vc','sa','sb','sc')})
    shaders,passes={},[]
    def stage(name,mode,pieces,reads,writes=(),groups=None,workgroup=(8,8,1),**options):
        source=options.pop('source',name)
        key=options.pop('key',name)
        shaders[key]='\n'.join((SHADERS/(s+'.wgsl')).read_text() for s in pieces.split()+[source])
        bindings=[]
        for ref in reads.split()+list(writes):
            res,_,alias=ref.partition(':')
            # Atomic storage is always readWrite, even for a pass that reads.
            atomic=resources.get(res,{}).get('format')=='atomic'
            rw=('write' if resources[res]['kind']=='texture' else 'readWrite') if ref in writes or atomic else 'read'
            bindings.append(dict(name=alias or res,resource=res,access=rw))
        desc=dict(id=name,stage=mode,shader=key,bindings=bindings,**options)
        if groups:desc.update(groups=list(groups),workgroup=list(workgroup))
        passes.append(desc)
    brick=(8,8,32)
    block=(8,8,4)
    stage('clearMass','update','common','flow',['kernels'],brick,block)
    stage('splat','update','common','flow',['kernels'],(96,2,2),block)
    stage('reconstruct','update','common field noise','flow',['fields','kernels'],brick,block)
    def detail(name,source,pieces,reads,writes,groups,workgroup=(8,8,4),mode='update',**options):
        stage(name,mode,' '.join(p if '/' not in p else 'detail/'+p[1:] for p in pieces.split()),
              'spec '+reads,writes,groups,workgroup,source='detail/'+source,**options)
        # The manifest travels with every project and every plugin.run report.
        # Ship the detail passes without comments and indentation.
        key=options.get('key',name)
        lines=(line.strip() for line in shaders[key].splitlines())
        shaders[key]='\n'.join(x for x in lines if x and (not x.startswith('//') or x.startswith('// oe:')))
    half,bricks=(32,32,1),(32,16,1)
    detail('setup','setup','/grid','flow',['ctl','tally'],(2,1,1),(1,1,1))
    detail('gasAdvect','gasAdvect','noise /coarse /grid /tap','flow ctl va sa @clamp:linearClamp',['vb','sb'],half)
    detail('gasForce','gasForce','noise /grid /tap /solids /forces',
           'ctl va sa vb sb bricks @clamp:linearClamp',['vc','sc'],half)
    for step in range(2):
        def part(name,source,*args,**options):
            detail(name+'AB'[step],source,*args,key=source,**options)
        part('scatter','scatter','/grid /pool','ctl bodies',['cells'],(512,1,1),(256,1,1))
        part('prepare','prepare','/grid /solids noise /forces /bed /surfaceTap','ctl ground bricks sheet @clamp:linearClamp',
             ['mask','cells','vb','sb'],half,params=[step,0,0,0])
        for turn in range(2):
            for color in range(2):
                part('viscous'+'MN'[turn]+'RB'[color],'viscous','/grid /solids','ctl mask vb',['cells'],bricks,params=[color,0,0,0])
        part('divergence','divergence','/grid /mask /solids','ctl mask vc cells',['rhs','press'],half,params=[step,0,0,0])
        relax=lambda tag,color,flags:part('relax'+tag,'relax','/grid','ctl mask rhs bricks',['press'],bricks,params=[color,flags,0,0])
        relax('One',0,0)
        relax('Two',1,0)
        part('restrict','restrict','/grid','mask press rhs',['bricks'],bricks)
        part('lift','lift','/grid','',['bricks'],(2,1,1),(256,1,1))
        relax('Three',0,3)
        relax('Four',1,1)
        part('project','project','/grid /solids','mask press vc sc',['cells','va','sa'],half,params=[step,0,0,0])
        part('move','move','/grid /solids /pool /bed','flow ctl ground va vb',['bodies','tally'],(512,1,1),(256,1,1),params=[step,0,0,0])
    detail('spread','spread','/grid /pool','bodies',['fine'],(512,1,1),(256,1,1))
    detail('skinA','skin','/grid','sc:sheet',['fine','draft:sheetOut'],(64,64,1),key='skin',params=[0,0,0,0])
    detail('skinB','skin','/grid','draft:sheet',['fine','sheet:sheetOut'],(64,64,1),key='skin',params=[1,0,0,0])
    detail('reduce','reduce','/grid /coarse','flow va sa',['bricks'],bricks)
    detail('glowFill','glow','/grid','bricks',['glow:glowOut'],bricks,(256,1,1))
    detail('shade','shade','/grid /tap /solids /sun /surfaceTap /thick','sa sheet @clamp:linearClamp',['sunmap:sunmapOut'],(64,32,1),(8,8,1))
    stage('illuminate','compute','common atlas','flow fields @clamp:linearClamp',['lit'],brick,block)
    stage('survey','compute','common atlas field','flow lit @clamp:linearClamp',['diagnostics'],(2,1,1),(4,1,1))
    stage('integrate','compute','common atlas noise surface normals optics preview',
          'flow lit @clamp:linearClamp @scene:scene @sky:dome @repeat:tile',
          ['radiance','ranges','scattering'],(256,288,2),(64,2,1))
    detail('march','march','common /grid /tap /solids /sun /sunTap /window /glowTap /fire /smooth /smoke /surfaceTap /wet',
           'flow ctl sa sb sheet glow sunmap @clamp:linearClamp @scene:scene @sky:dome @repeat:tile',
           ['radiance','ranges','scattering'],(64,36,2),(8,8,1),'compute')
    stage('resolve','post','common atlas noise surface normals optics lighting coverage','flow radiance ranges scattering @clamp:linearClamp @scene:scene lit @sky:dome @repeat:tile',vertices=3,lighting=dict(version=1,directional=True))
    stage('glints','draw','common atlas normals coverage','flow radiance ranges scattering @clamp:linearClamp @scene:scene lit',
          vertices=3,instances=4,depth='none',blend='add',lighting=dict(version=1,local=True))
    stage('spray','draw','common noise','flow',vertices=6,instances=2*96*6,depth='test',blend='alpha',lighting=dict(version=1,directional=True,local=True))
    # Skipped outright until a region publishes a detailed row.
    rows=dict(instances=2,instanceRows=dict(resource='spec',stride=80*16),depth='none',lighting=dict(version=1,directional=True))
    detail('dim','dim','/grid /solids /sun /sunTap','sunmap @scene:scene @sky:dome @repeat:tile',(),None,
           mode='draw',vertices=3,blend='alpha',**rows)
    detail('detail','detail','noise /grid /tap /solids /window /compose /surfaceTap /liquid',
           'radiance ranges scattering va sheet @clamp:linearClamp @scene:scene @sky:dome @repeat:tile',(),None,
           mode='draw',vertices=6,blend='replace',**rows)
    detail('drops','drops','/grid /solids /pool /surfaceTap','bodies sheet @clamp:linearClamp @sky:dome @repeat:tile',(),None,
           mode='draw',vertices=6*65536,blend='alpha',**dict(rows,depth='test'))
    return dict(resources=resources,shaders=shaders,passes=passes)
