"""Author a compact versioned solve profile from the prepared skeleton in fitted metres."""
from math import cos, dist, pi, sqrt, isfinite
from hashlib import sha256
from json import dumps

def padded(rows, n, fill=(0.,0.,0.,0.)):
    if len(rows)>n:
        raise ValueError(f'{len(rows)} rows exceeds declared capacity {n}')
    return list(rows)+[list(fill) for i in range(n-len(rows))]


def profile(key, joints, *, chains, spine=None, pairs=(), roles=None, optional=(),
            springs=(), colliders=(), morphs=None, sockets=None, control=(.18,.31,.2,.84),
            grips=None, digits=(), scale=1):
    """Use fitted positions, fitted rotations and direct two-link chains.
    Returns editable role, symmetry and attachment maps alongside the wire Rig.
    Public model rows and custom rig declarations use the same name/parent keys.
    """
    def require(ok, path, detail):
        if not ok:
            raise ValueError(f'{key}.{path}: {detail}')
    require(0<len(joints)<=48,'joints','requires 1..48 unique solve joints')
    require(len(chains)<=12,'chains','maximum 12 independent effectors')
    require(scale>0 and isfinite(scale),'scale','must be positive')
    order={j['name']:i for i,j in enumerate(joints)}
    require(len(order)==len(joints),'joints','ambiguous name')
    parent={}
    for i,j in enumerate(joints):
        p=j.get('parent')
        if isinstance(p,int):
            require(-1<=p<len(joints),f'joints[{i}].parent',f'unknown index {p}')
            p=None if p<0 else joints[p]['name']
        require(p is None or p in order,f'joints[{i}].parent',f'missing {p}')
        parent[j['name']]=p
    names=[]
    def visit(name,stack):
        if name is None or name in names:return
        require(name not in stack,f'joints.{name}.parent','cyclic chain')
        visit(parent[name],stack+[name])
        names.append(name)
    for name in order:visit(name,[])
    def lookup(name,path):
        require(name in order,path,f'missing joint {name}')
        return names.index(name)
    skipped=[]
    resolved={}
    for role,name in (roles or {}).items():
        if role in optional and name not in order:
            skipped.append(role)
        else:
            resolved[role]=lookup(name,'roles.'+role)
    bind=[];frame=[];axis=[];mirror=list(range(48));limits=[]
    for name in names:
        j=joints[order[name]]
        coords=[x*scale for x in j['position']]
        require(len(coords)==3 and all(map(isfinite,coords)),f'joints.{name}.position','non-finite point')
        bind.append(coords+[names.index(parent[name])+1 if parent[name] else 0])
        frame.append(j.get('orientation',[0,0,0,1]))
        axis.append([*j.get('axis',[0,1,0]),j.get('radius',.025)*scale])
        limits.append([0,0,-1,.62])
    for i,(left,right) in enumerate(pairs):
        a,b=(lookup(name,f'pairs[{i}]') for name in [left,right])
        require(left!=right and mirror[a]==a and mirror[b]==b,f'pairs[{i}]','ambiguous symmetry')
        mirror[a],mirror[b]=b,a
    occupied=set();roles_by_id={};limbs=[];tips=[];poles=[]
    for i,limb in enumerate(chains):
        path=f'chains[{i}]'
        limb_id=limb['id']
        require(limb_id not in roles_by_id,path+'.id','duplicate effector')
        if limb.get('optional') and any(x not in order for x in limb['nodes']):
            skipped.append(limb_id);continue
        a,b,c=[lookup(x,path+'.nodes') for x in limb['nodes']]
        require(bind[b][3]==a+1 and bind[c][3]==b+1,path,'require direct parent links')
        require(not {a,b,c}&occupied,path,'ambiguous actuator ownership')
        occupied.update([a,b,c])
        x,y=[dist(bind[j][:3],bind[k][:3]) for j,k in [(a,b),(b,c)]]
        require(min(x,y)>.0005,path,'degenerate segment')
        low,high=limb.get('flex',[0,2.91]);swing=limb.get('swing',pi)
        require(0<=low<high<=pi and 0<=swing<=pi,path+'.limits','require radians in [0,π]')
        def reach(angle):return sqrt(max(0,x*x+y*y+2*x*y*cos(angle)))
        limits[b][:2]=[reach(high),reach(low)]
        limits[a][2:]=[cos(swing),limb.get('stiffness',.62)]
        roles_by_id[limb_id]=len(limbs)
        limbs.append([a,b,c,dict(point=0,support=1,palm=2)[limb['kind']]])
        tips.append([*(x*scale for x in limb.get('tip',[0,0,0])),limb.get('tolerance',.01)])
        poles.append([*limb['bend'],0])
    digit_rows=[]
    for i,entry in enumerate(digits):
        j=lookup(entry['joint'],f'digits[{i}]')
        finger=entry['finger'];hand=entry['hand']
        require(hand in roles_by_id and 0<=finger<=4 and j not in occupied,f'digits[{i}]','invalid digit owner')
        chain=roles_by_id[hand]
        ancestor=bind[j][3]-1
        while ancestor>=0 and ancestor!=limbs[chain][2]:
            ancestor=bind[ancestor][3]-1
        require(ancestor>=0,f'digits[{i}]','joint must descend from this palm')
        axis[j][:3]=entry.get('axis',[1,0,0])
        digit_rows.append([j+1,chain,finger,entry.get('curl',1.3)])
        occupied.add(j)
    spring_rows=[];collider_rows=[]
    for s in springs:
        j=lookup(s['joint'],'springs')
        require(bind[j][3]>0 and j not in occupied,'springs','spring must have a free child')
        limits[j][2]=cos(s.get('swing',.7))
        spring_rows.append([j+1,s.get('k',75),s.get('damping',7),s.get('gravity',.33)])
    for c in colliders:
        collider_rows.append([lookup(c['joint'],'colliders')+1,c['radius']*scale,0,0])
    rig=dict(version=1,joints=len(names),count=len(limbs),spine=lookup(spine,'spine') if spine else 0,
             bind=padded(bind,48),frame=padded(frame,48,[0,0,0,1]),axis=padded(axis,48),
             mirror=mirror,limits=padded(limits,48),chains=padded(limbs,12),tips=padded(tips,12),
             digits=padded(digit_rows,16),poles=padded(poles,12),springs=padded(spring_rows,8),colliders=padded(collider_rows,8),
             control=list(control))
    data=dict(name=key,version=1,units=['metre','radian','second'],scale=scale,joints=names,
              effectors=roles_by_id,roles=resolved,skipped=skipped,grips=grips or {},
              sockets=sockets or {},morphs=morphs or {},rig=rig)
    data['digest']=sha256(dumps(data,sort_keys=True,separators=(',',':')).encode()).hexdigest()
    return data


def joint_index(value,count,path):
    """Read an index from a component vector or profile without truncation."""
    if type(value) not in (int,float) or not 0<=value<count or int(value)!=value:
        raise ValueError(f'{path}: expected an integer in 0..{count-1}')
    return int(value)


def frame_to_local(profile, positions, rotations):
    """Fitted global solution to stored local TRS, no dependence on the previous draw."""
    def mul(a,b):
        x,y,z,w=a; q,r,s,t=b
        return [w*q+x*t+y*s-z*r,w*r-x*s+y*t+z*q,w*s+x*r-y*q+z*t,w*t-x*q-y*r-z*s]
    def inv(q):return [-q[0],-q[1],-q[2],q[3]]
    def rotate(q,v):return mul(mul(q,[*v,0]),inv(q))[:3]
    out=[]
    for j,name in enumerate(profile['joints']):
        parent=joint_index(profile['rig']['bind'][j][3],j+1,f'bind[{j}].parent')-1
        q=inv(rotations[parent]) if parent>=0 else [0,0,0,1]
        p=positions[parent] if parent>=0 else [0,0,0]
        delta=[(positions[j][k]-p[k])/profile['scale'] for k in range(3)]
        out.append(dict(node=name,translation=rotate(q,delta),rotation=mul(q,rotations[j]),weight=1))
    return out
