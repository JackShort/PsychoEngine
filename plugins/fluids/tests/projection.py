"""Compare the published gas velocity field with its stated projection residual."""
from math import prod, sqrt
from statistics import mean
from lab import call

def grid(suite, dim, iterations, sign=1, moving=False, open_top=True):
    n = (4, 6, 4 if dim == 3 else 1)
    h = (.5, .58, .44 if dim == 3 else 1)
    rows = [
        call('create', solver=dim-1, size=[a*b for a,b in zip(n,h)], resolution=n,
             openFaces=8 if open_top else 0, iterations=iterations),
        call('material', density=1.2, drag=.025, buoyancy=3, vorticity=.44, viscosity=.000012),
        call('field', id=1, kind=5, vector=[sign*.3, 1, -.14], strength=8,
             falloff=.62, half=[.95,1.5,1.1], center=[sign*.1,-.24,.01]),
    ]
    if moving:
        rows.append(call('collider', id=1, half=[.31,.43,.58], center=[-.396,.34,0],
                         velocity=[.43,-.09,0]))
    rows.append(call('profile', 10))
    start = len(rows)
    rows.extend(call('slice', 10, start=j) for j in range(0, prod(n), 16))
    result = suite.try_case(10, rows)
    profile = result[start-1]
    pages = result[start:]
    assert all(p['tick']==9 for p in pages)
    v = [row for page in pages for row in page['values'][:page['count']]]
    wall = [row[3]!=0 for page in pages for row in page['detail'][:page['count']]]
    assert len(v)==len(wall)==prod(n)
    assert any(wall)==moving and not profile['clipped']
    divergence = []
    for i in range(prod(n)):
        if wall[i]:
            continue
        value = 0.
        for k in range(dim):
            stride = prod(n[:k])
            coord = i//stride % n[k]
            for side in (-1, 1):
                j = i+side*stride
                if 0<=coord+side<n[k]:
                    flux = v[j][k] if wall[j] else .5*(v[i][k]+v[j][k])
                elif open_top and k==1 and side==1:
                    flux = v[i][k]
                else:
                    flux = 0.
                value += side*flux/h[k]
        divergence.append(value)
    peak = max(map(abs,divergence))
    assert abs(peak-profile['residual'])<1e-6
    assert peak<profile['divergence']
    return dict(dimensions=dim, iterations=iterations, moving=moving, openTop=open_top,
                rms=sqrt(mean(x*x for x in divergence)), reported=profile['residual'],
                maximum=peak, before=profile['divergence'], fuel=suite.peak), v

def projection(suite):
    cases = []
    for dim in (2,3):
        for moving in (False,True):
            for vent in (False,True):
                initial,_ = grid(suite,dim,3,moving=moving,open_top=vent)
                refined,_ = grid(suite,dim,16,moving=moving,open_top=vent)
                assert refined['rms']<initial['rms']
                cases.extend((initial,refined))
    _,left = grid(suite,3,3)
    _,right = grid(suite,3,3,sign=-1)
    error = max(abs(a[k]-(-1 if k==0 else 1)*right[i//4*4+3-i%4][k])
                for i,a in enumerate(left) for k in range(3))
    assert error<2e-6
    suite.record('gasProjection', cells='4 × 6 and 4 × 6 × 4', cases=cases, mirrorErrorMps=error)
