"""Typed schema addition for propulsion, control surfaces and suspension-only parts."""
def schema(field,fields,n,methods,command):
    u='u32'
    number='f32'
    v='vec3'
    def seq(t,lo=None,hi=None,initial=None):
        default=[initial]*n if initial is not None else None
        return field(t,lo,hi,default,n)
    parts=fields(
        count=field(u,0,n,0),ids=field(u,0,16777215,list(range(1,n+1)),n),
        kind=seq(u,0,6),mounts=seq(v,-500,500),
        axes=seq(v,-1,1,[0,0,-1]),up=seq(v,-1,1,[0,1,0]),
        tuning=seq("vec4",-10000000,10000000),extra=seq("vec4",-100000,16777215),
        lift=seq("vec4",-8,8,[0,1.1,.62,0]),drag=seq("vec4",0,10,[.018,.11,.5,1.4]),
        controls=seq("vec2",-1,1),owner=field(u,1,16777215,1),
        wind=field(v,-1000,1000),mask=field(u,1,4294967295,4294967295),
        active=field(u,0,(1<<n)-1,(1<<n)-1),
        provider=seq(u,0,5),stamp=seq(u),height=seq(number,-100000,100000),
        flow=seq(v,-1000,1000),wetness=seq(number,0,1),
        applied=seq('vec2'),force=seq(v),moment=seq(v),point=seq(v),velocity=seq(v),
        relative=seq(v),motion=seq('vec4'),state=seq('vec4'),limit=seq(u),
        source=seq(u),sourceTick=seq(u),available=seq(u),body=seq(u),tick=u,
        detached=seq(u),inputTick=seq(u),hold=field(u,0,36000,0))
    target=fields(target='entity',id=field(u,1,16777215))
    command("setInputs",**target,value=field("vec2",-1,1),owner=field(u,1,16777215,1))
    command("setMedium",target="entity",id=field(u,0,16777215,0),provider=field(u,0,5,0),
            stamp=u,height=field(number,-100000,100000),velocity=field(v,-1000,1000),
            wetness=field(number,0,1),water="bool")
    methods["part"]=dict(mode="query",params=target,results=fields(
        found="bool",id=u,kind=u,active="bool",available="bool",provider=u,stamp=u,tick=u,
        force=v,point=v,moment=v,velocity=v,relative=v,control="vec2",requested="vec2",
        angle=number,speed=number,immersion=number,attack=number,stall="bool",thrust=number,
        spin=number,limit=u,support=u,clearance=number))
    return dict(fields=parts)
