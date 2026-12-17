"""Numeric wire contract for reusable character solvers."""
def expand(components, methods, f, fields):
    V='vec3'; W='vec4'; U='u32'; F='f32'; B='bool'; E='entity'; Q='quat'
    def vec(n, bound=10000):
        return f(W,-bound,bound,count=n)
    def ident():
        return f(U,1,16777215)
    def unit(v=1):
        return f(F,0,1,v)
    def cmd(cmd_name, **kw):
        methods[cmd_name]=dict(mode='command',params=fields(**kw),results=fields(accepted=B,code=U))
    def query(name, params, **kw):
        methods[name]=dict(mode='query',params=fields(**params),results=fields(**kw))
    def record(name, **kw):
        components[name]=dict(fields=fields(**kw))
    slot=f(U,0,11)
    ticks=f(U,0,600,6)
    record('Rig',version=f(U,1,1,1),joints=f(U,1,48),count=f(U,0,12),spine=f(U,0,47),
           bind=vec(48),frame=f(Q,count=48),limits=vec(48),chains=vec(12),tips=vec(12),
           digits=vec(16),poles=vec(12),springs=vec(8),colliders=vec(8),axis=vec(48),mirror=f(U,0,47,count=48),
           control=f(W,0,10,[.18,.31,.2,.84]))
    record('Posture',rig=E,iterations=f(U,1,10,6),manualBase=B,base=vec(48),
           basis=f(Q,count=48),plantMask=f(U,0,4095),groundMask=f(U,0,4294967295,1),
           reset=B,acceleration=f(V,-100,100),attention=f(V,-100,100,[0,0,1]),
           offsets=vec(12),socket=vec(12),socketRotation=f(Q,count=12),
           solvedTick=U,status=U,used=U,active=U,worst=F,pelvis=V,lean=V,
           achieved=f(W,count=48),orientation=f(W,count=48),targets=f(W,count=12),
           residuals=f(W,count=12),rotation=f(W,count=12),grips=f(W,count=12),
           thumb=f(F,count=12),owners=f(E,count=12))
    cmd('reach',actor=E,id=ident(),slot=slot,space=f(U,0,3),relativeTo=E,
        point=f(V,-100000,100000),orientation=Q,weight=unit(),priority=f(U,0,255,40),
        tolerance=f(F,.0001,10,.01),fadeTicks=ticks,releaseTicks=ticks)
    cmd('release',actor=E,id=ident(),fadeTicks=ticks)
    cmd('grip',actor=E,id=ident(),fingers=f(W,0,1),thumb=unit(),name=f(U,0,16777215))
    query('constraint',dict(actor=E,slot=slot),found=B,id=U,owner=E,space=U,slot=U,
          weight=F,priority=U,grip=U,local=V,goal=V,achieved=V,error=F,limit=U,
          tolerance=F,converged=B,tick=U)
    query('joint',dict(actor=E,index=f(U,0,47)),found=B,base=V,solved=V,rotation=W,
          tick=U,active=U,iterations=U,status=U)


    record('ContactIndex',common=f(U,0,4095,count=128))
    record('MotionPage',samples=vec(256))
    record('Library',count=f(U,1,128),points=f(U,1,8),pages=f(E,count=128),
           tags=vec(128,32767),format=vec(128),centroid=vec(128),span=vec(128),
           fallback=f(U,1,256,1),normalization=f(W,.001,100,[.26,2.8,.7,.65]))
    record('Mover',library=E,sourceTick=U,input=vec(6),weight=f(W,0,100,count=2),
           state=vec(6,16777215))
    record('MotionDetails',identity=U,history=vec(12),offsets=vec(16),pose=vec(8),
           costs=vec(2,1e12),alternatives=vec(3,1e12),rejected=vec(2),
           correction=vec(2),sourceTick=U)
    cmd('intent',actor=E,input=vec(6))
    query('match',dict(actor=E),found=B,state=vec(6,16777215),costs=vec(2,1e12),
          alternatives=vec(3,1e12),rejected=vec(2),correction=vec(2),sourceTick=U)
    record('Warp',target=E,point=f(V,-10000,10000),heading=f('vec2',-1,1,[0,1]),
           window=f(W,0,3600),bounds=f(W,0,100,[1.5,2,1.35,.025]),
           origin=V,requested=V,accepted=V,desired=V,facing='vec2',
           adjustments=W,active=B,blocked=B,remaining=F,age=U)

    record('AttentionPlan',anchor=E,point=f(V,-100000,100000),keep=f(E,count=8),
           slots=f(U,1,32,12),changes=f(U,1,8,3),interval=f(U,1,240,12),fade=f(U,1,120,8),
           margin=f(F,0,100,1.25),active=f(E,count=32),entering=f(E,count=8),leaving=f(E,count=8),
           epoch=U,sampleTick=U,blendTicks=U,focus=V,population=U,
           radius=f(F,0,100000),pairs=f(E,count=256),eligible=U,watchers=f(U,0,256),headingHistory=B)
    record('Attention',placement=f(U,count=4),mesh=f(U,count=8),basis=Q,
           point=f(V,-100000,100000),target=E,limits=f('vec2',0,1.5,[.52,.29]),
           response=f('vec2',.05,35,[12.,2.7]),noise=f(F,0,.25,.016),weight=unit(),
           cadence=f(U,1,12,1),capture=B,sampleTick=U,sourceTick=U,observedTick=U,
           motion=W,requested='vec2',incoming=V,prior=V,solved=V,historyTick=U,history='vec2')

    # Optional style sharing. The wearer retains ownership and cadence.
    # Filter and diagnostic state is checkpointed in the guest Store.
    record('AttentionStyle',placement=f(U,count=4),mesh=f(U,count=8),basis=Q,
           point=f(V,-100000,100000),target=E,limits=f('vec2',0,1.5,[.52,.29]),
           response=f('vec2',.05,35,[12.,2.7]),noise=f(F,0,.25,.016),weight=unit())
    record('AttentionMember',style=E,cadence=f(U,1,12,1),capture=B)
    query('gazeState',dict(actor=E),found=B,shared=B,style=E,cadence=U,capture=B,
          sampleTick=U,sourceTick=U,observedTick=U,motion=W,requested='vec2',incoming=V,
          prior=V,solved=V,historyTick=U,history='vec2')
    record('Follower',leader=E,phase=f(F,0,1),detail=f(U,1,4,2),clock=W,support=U,sourceTick=U)

    # An ensemble supports different participant skeletons and clip durations.
    record('Ensemble',count=f(U,2,4,2),people=f(E,count=4),anchors=f(E,count=4),
           clips=f(U,0,65535,count=4),seconds=f(F,0,3600,count=4),duration=f(U,1,86400,60),
           windows=vec(4,86400),offsets=vec(4),rotations=f(Q,count=4),
           markers=vec(24,16777215),limits=f(W,0,1000,[4,3.1416,.2,1]),
           speed=f(F,0,4,1),cursor=F,phase=F,seed=U,epoch=U,status=U,
           seen=f(U,count=4),interruptTick=U,held=f(F,count=4),events=U)
    record('Role',group=E,index=U,owner=E,goal=V,orientation=Q,clip=U,seconds=F,
           lock=F,driver=B,active=B,started=U,released=U,raised=U,sourceTick=U,
           socket=V,socketOrientation=Q,contact=vec(4),reached=vec(4))
    cmd('enter',group=E,occurrence=ident())
    cmd('interrupt',group=E,occurrence=ident())
    cmd('retime',group=E,occurrence=ident(),tick=f(F,-1,86400,-1),speed=f(F,0,4,1))
    query('phase',dict(group=E),playing=B,status=U,cursor=F,phase=F,
          events=U,occurrence=U,participants=f(E,count=4),locks=f(F,count=4),seen=f(U,count=4))


    record('Puppet',count=f(U,1,16,1),bodies=f(E,count=16),root=f(U,0,15),mask=U,
           clearance=f(V,.01,20,[.26,.62,.9]),worldMask=f(U,1,4294967295,1),
           recoveryClips=f(U,0,65535,count=2),axis=f(V,-1,1,[0,0,1]),
           strength=f(F,0,1,1),mode=U,owner=U,start=U,span=U,prior=U,
           transition=F,clip=U,faceUp=B,blocked=U,align=V,heading=Q,
           support=E,sampleTick=U,linear=f(V,-200,200),angular=f(V,-200,200))
    record('Drive',puppet=E,joint=f(U,0,47),point=f(V,-50,50),orientation=Q,
           stiffness=f(W,0,2000,[175,24,160,22]),clamp=f(W,0,5000,[140,100,15,18]),
           offset=f(V,-50,50),jointRotation=Q,followBase=B,relativeTo=E,rest=Q,
           cone=f(W,0,1000),violation=F,reaction=V,projected=B,animated=V,previous=Q,ready=B,weight=F,initial=F,
           solved=V,rotation=Q,frozen=V,held=Q,force=V,torque=V,sourceTick=U,
           handoff=V,spin=V)
    cmd('physical',actor=E,mask=f(U,0,65535),strength=unit(),ticks=ticks,linear=f(V,-200,200),angular=f(V,-200,200))
    cmd('recover',actor=E,ticks=f(U,2,600,30))
    query('physicalState',dict(actor=E),mode=U,owner=U,mask=U,
          transition=F,faceUp=B,clip=U,blocked=U,support=E,align=V,heading=Q,tick=U)


    record('SpeechPage',frames=vec(256,16777215))
    record('Utterance',pages=f(E,count=128),size=f(U,1,8192,1),fps=f(U,10,120,60),
           quality=f(U,1,7,7),track=U)
    record('Dialogue',line=E,requested=f(U,1,3,3),allowed=f(U,0,7,7),channels=f(U,0,65535,65535),
           instance=U,generation=U,revision=U,sourceRate=U,frames=U,audioFlags=U,sampleRemainder=U,
           source=f(F,0,86400),sample=U,sourceTick=U,speed=f(F,0,4,1),manual=B,start=U,
           pause=B,loop=B,delivered=U,reason=U,confidence=F,cue=U,active=B,frame=U,
           mood=f(W,-1,1),aim=f(V,-10000,10000,[0,0,1]),headWeight=unit(.44),
           autoBlink=f(B,default=True),blink=unit(0),mouth=W,expression=W,eyes=W,focus=V,gesture=W,
           overrides=vec(4,16777215),values=f(W,-1,1,count=4),on=U)
    cmd('line',actor=E,line=E,quality=f(U,1,3),allowed=f(U,0,7,7),source=f(F,0,86400),
        speed=f(F,0,4,1))
    cmd('transport',actor=E,source=f(F,-1,86400,-1),speed=f(F,0,4,1),pause=B)
    cmd('gaze',actor=E,aim=f(V,-10000,10000),headWeight=unit(.44))
    cmd('expression',actor=E,mood=f(W,-1,1),blink=unit(0))
    cmd('direct',actor=E,channel=f(U,0,3),value=f(W,-1,1),mask=f(U,1,15,15),
        ticks=f(U,1,36000),fadeTicks=ticks)
    query('face',dict(actor=E),found=B,requested=U,delivered=U,reason=U,
          cue=U,frame=U,source=F,sourceTick=U,active=B,instance=U,generation=U,revision=U,
          sourceRate=U,frames=U,audioFlags=U,sampleRemainder=U,sample=U,confidence=F,
          mouth=W,expression=W,eyes=W,focus=V,gesture=W,on=U)


    record('PoseInput',source=E,part=U,asset=U,mesh=f(U,count=8),nodes=f(U,count=48),
           strict=f(B,default=True),feed=B,stage=f(U,0,2),weights=f(F,0,1,count=48),
           capture=B,finalPose=vec(48,1e7),finalOrientation=f(Q,count=48),finalTick=U,
           written=U,controlled=U,status=U,observed=U,previousTick=U,
           current=vec(48,1e7),prior=vec(48,1e7),rotations=f(Q,count=48))
    record('Attachments',source=E,part=U,asset=U,mesh=f(U,count=8),nodes=f(U,count=12),
           mask=f(U,0,4095),role=B,status=U,observed=U)
    query('sampleBone',dict(actor=E,part=U,asset=U,mesh=f(U,count=8),node=U),found=B,
          status=U,tick=U,previousTick=U,current=f(F,count=16),previous=f(F,count=16),flags=U)
    query('presentation',dict(actor=E),sourceTick=U,solvedTick=U,status=U,active=U,
          stage=U,feed=B,written=U,clock=W,motion=W,rate=F,fade=F,cut=B,
          voiceTick=U,speaking=B,mouth=W,expression=W,eyes=W,gesture=W,focus=V)
    for method in methods.values():
        method['fuel']=110000
    methods['match']['fuel']=1250000


    record('Adaptation',landmarks=f(U,0,8,count=12),shift=vec(12),owned=f(U,0,4095),
           applyContacts=B,limits=f(W,0,2,[.2,.52,.48,.14]),mix=unit(),
           corrected=vec(12),requested=W,applied=W,clipped=U,plantMask=U,sourceTick=U)


    query('clocks',dict(actors=f(E,count=32)),tick=U,clock=vec(32,16777215),
          meta=vec(32,16777215),bindings=U)
    methods['clocks']['fuel']=160000
