"""Compile optional orientation stops into portable core rope joints.

Attach a matching ball or hinge at the same pair of anchors. Each rope limits
the distance between two equal-length levers coinciding in the rest pose.
Three orthogonal lever directions conservatively bound arbitrary swing and
twist. A hinge needs one lever perpendicular to its axis. Extra reserve allows
for the simulation's finite number of constraint iterations.
"""
from math import sqrt, sin, pi, isfinite, hypot

def vector(v,n):
    if len(v)!=n or not all(isfinite(x) for x in v):
        raise ValueError(f'Expected {n} finite coordinates')
    return tuple(v)

def cross(a,b):
    x,y,z=a;u,v,w=b
    return (y*w-z*v,z*u-x*w,x*v-y*u)

def rotate(q,v):
    u=q[:3];t=cross(u,v);s=cross(u,t)
    return tuple(x+2*(q[3]*a+b) for x,a,b in zip(v,t,s))

def cone_stops(a,b,angle,*,anchorA=(0.,0.,0.),anchorB=(0.,0.,0.),
               rest=(0.,0.,0.,1.),hingeB=None,lever=.20,reserve=.1,paired=True):
    """Return additional joints for a local cone in radians.

    rest rotates B-local coordinates into A-local coordinates. hingeB is an
    optional B-local unit vector for an existing core hinge. With paired=True
    each lever has an opposite partner so anchor drift cannot mask a twist.
    """
    if a==b or not a or not b:raise ValueError('Two distinct body IDs are required')
    if not (0<angle<=pi and 0<=reserve<1 and 0<lever<1e3):
        raise ValueError('Invalid cone angle, reserve fraction or lever length')
    origin=vector(anchorA,3);offset=vector(anchorB,3);rest=vector(rest,4)
    if abs(hypot(*rest)-1)>1e-5:raise ValueError('Expected unit rest orientation')
    axes=[(1.,0.,0.),(0.,1.,0.),(0.,0.,1.)]
    # At least one of the three perpendicular lever projections has length
    # >= sqrt(2/3) for any unit rotation axis. Its chord bounds the angle.
    factor=sqrt(2/3)
    if hingeB is not None:
        axis=vector(hingeB,3)
        if abs(hypot(*axis)-1)>1e-5:raise ValueError('Expected unit hinge axis')
        perpendicular=cross(axis,axes[min(range(3),key=lambda k:abs(axis[k]))])
        axes=[tuple(v/hypot(*perpendicular) for v in perpendicular)]
        factor=1.
    length=2*lever*factor*sin(.5*angle*(1.-reserve))
    result=[]
    for basis in axes:
        for sign in ((1,-1) if paired else (1,)):
            tip=tuple(sign*lever*v for v in basis)
            left=[x+y for x,y in zip(origin,rotate(rest,tip))]
            right=[x+y for x,y in zip(offset,tip)]
            result.append(dict(a=a,b=b,anchorA=left,anchorB=right,kind=dict(type='rope',length=length)))
    return result
