"""Generate the two radial entries of the spherical Gaussian dipole mean.

Run from this directory with python3 -B wake_table.py. The table is fixed
source data. Guest builds have no Python math or numerical integration step.
"""
from pathlib import Path
import math
R,T,N=48,36,42
def entry(r,t):
    a=c=0.
    for k in range(N):
        d=t*math.sqrt(1.-((k+.5)/N)**2)
        for l in range(N):
            az=(l+.5)*math.pi/N
            x=(r-d*math.cos(az))**2
            z=(d*math.sin(az))**2
            w=math.exp(-x-z)
            a+=w*(2*z-1)
            c+=w*(2*x-1)
    return round(a*32767/(N*N)),round(c*32767/(N*N))
if __name__=='__main__':
    with Path('src/propagator.rs').open('w')as f:
        print('// Reproduce with wake_table.py. Each lane uses signed Q15.\n#[rustfmt::skip]',file=f)
        print('pub static MEAN: [[i16; 2]; 48*36] = [',file=f)
        for t in range(T):
            for base in range(0,R,8):
                cells=[entry(i*.2,t*.2)for i in range(base,base+8)]
                print('    '+''.join(f'[{a},{c}],'for a,c in cells),file=f)
        print('];',file=f)

# Velocity impulse. Stretched world coordinates a,b, radius r.
# For radial F=mean(exp(-r^2)), write P=F'/(2 r), Q=F''/2.
# M=F_bb/2=P+b^2 R, R=P'/r. The derivatives of M only require
# R and W=r R'=Q'/r-3 R, since Q=P+r^2 R.
# Integrate convolution in age before quantizing. Simpson integration
# uses the half interval too. The value at t=0 is the analytic limit.
def momentum(r,t):
    if not t:
        e=math.exp(-r*r)
        return 2*e,-4*r*r*e
    p=q=0.
    for k in range(N):
        d=t*math.sqrt(1.-((k+.5)/N)**2)
        for l in range(N):
            az=(l+.5)*math.pi/N
            x=r-d*math.cos(az)
            a=x*x
            z=(d*math.sin(az))**2
            w=math.exp(-a-z)
            if r>0.:
                p+=x*(2-4*z)*w
                q+=x*(6-4*a)*w
            else:
                p+=(4*a-2)*(2*z-1)*w
    R0=p/(N*N*(r if r else 1))
    return R0,q/(N*N*r)-3*R0 if r else 0.
def series(r):
    last=momentum(r,0.)
    yield [v*.5 for v in last]
    integral=[0.,0.]
    for j in range(1,T):
        t=j*.2
        mid=momentum(r,t-.1)
        end=momentum(r,t)
        for k in range(2):
            integral[k]+=.2/6.*((t-.2)*last[k]+4.*(t-.1)*mid[k]+t*end[k])
        yield [v*(1./(t*t)+.25) for v in integral]
        last=end
if __name__=='__main__':
    vel=[list(series(i*.2))for i in range(R)]
    data=[v for c in vel for pair in c for v in pair]
    assert max(map(abs,data))<=1.,(min(data),max(data))
    with Path('src/propagator.rs').open('a')as f:
        print('// Momentum integrals scaled by 1 + 0.25 * tau^2. Q15.\n#[rustfmt::skip]',file=f)
        print('pub static MOMENTUM: [[i16; 2]; 48*36] = [',file=f)
        for t in range(T):
            for base in range(0,R,8):
                cells=[tuple(round(v*32767)for v in vel[i][t])for i in range(base,base+8)]
                print('    '+''.join(f'[{a},{c}],'for a,c in cells),file=f)
        print('];',file=f)
