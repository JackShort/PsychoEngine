"""A two-lane stone bridge. Move a detached wedge between the lanes."""
from recipe import prepare
from bind import binding

def village():
    def block(name,at,size,slot):
        return dict(id=name,source=dict(kind="box",centre=at,size=size,material=slot))
    def tie(name,a,b,point):
        return dict(id=name,first=a,second=b,centre=point,normal=[0,1,0],area=.86)
    bricks=[
      block("west",[-1.4,1.3,0],[.78,2.6,.88],"limestone"),
      block("east",[4.4,1.3,0],[.78,2.6,.88],"limestone"),
      block("lintel",[1.5,2.98,0],[6.68,.76,.98],"keystone"),
      block("lower",[0,.44,0],[1.83,.84,.74],"clay"),
      block("upper",[0,1.29,0],[1.83,.86,.74],"brick")]
    a,_=prepare(dict(id="arch",material="brick",regions=bricks,
               properties=dict(restitution=0.,friction=.64),
               clusters=[dict(id="seal",members=["lower","upper"])],
               anchors=[dict(group="west"),dict(group="east")],
               joins=[tie("archWest","west","lintel",[-1.4,2.6,0]),
                      tie("archEast","east","lintel",[4.4,2.6,0]),
                      tie("mortar","upper","lower",[0,.86,0]),
                      tie("hasp","upper","lintel",[0,2.16,0])]))
    b=binding(a,pool=[["seal"]],body=dict(lockRotation=True,terrain=False),
              effects=dict(floor=0.,launch=[1.2,1.5,0,1.4]))
    return a,b
