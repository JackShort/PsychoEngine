"""Independent reference for pressure-induced horizontal velocity.

Deposit exactly one 1/60 s impulse and compare the installed sensor to
direct, double precision integration over age, polar angle and azimuth.
No generated table, solver code or recorded trajectory enters the integral.
"""
import json
import math
from statistics import mean

from pressure_transfer import WIDTHS, KEEL
from hydro_proof import CALM, craft, project

G = 9.81
SPEED = 9.
TIMES = list(range(2, 127, 4))
FRACTION = sum(a*b for a, b in zip(WIDTHS, KEEL)) / sum(a*(1+b) for a, b in zip(WIDTHS, KEEL))
IMPULSE = 4*FRACTION*(1-FRACTION)*.34*SPEED*SPEED/(8*60)


def gauss(n):
    """Gauss-Legendre nodes and weights on [0,1]."""
    nodes = []
    for k in range(n):
        x = math.cos(math.pi*(k+.75)/(n+.5))
        for _ in range(9):
            a, b = 1., x
            for j in range(2, n+1):
                a, b = b, ((2*j-1)*x*b-(j-1)*a)/j
            derivative = n*(x*b-a)/(x*x-1)
            x -= b/derivative
        nodes.append(((x+1)*.5, 1/((1-x*x)*derivative*derivative)))
    assert abs(sum(w for _, w in nodes)-1) < 1e-12
    return nodes


def cubature(n):
    polar, age = gauss(n), gauss(n)
    directions = []
    for phi in range(2*n):
        az = math.pi*(phi+.5)/n
        co, si = math.cos(az), math.sin(az)
        for mu, a in polar:
            radius = math.sqrt(1-mu*mu)
            for u, b in age:
                directions.append((co*radius*u, si*radius*u, a*b*u/(2*n)))
    assert abs(sum(w for _, _, w in directions)-.5) < 1e-11
    return directions


def integrate(directions, x, z, tick):
    # The first commit positions the source at SPEED/60, aged half a tick.
    t = (tick-1.5)/60.
    total_x = total_z = 0.
    for center, width, scale in [(.72, 8/math.sqrt(13), 1.), (-.81, 8/3, .72)]:
        a = (x-SPEED/60.-center*8.)/width
        b = z/2.5
        tau = t*math.sqrt(G*.72/(width*2.5))
        sx = sz = 0.
        for i, j, w in directions:
            aa, bb = a+tau*i, b+tau*j
            h = w*math.exp(-aa*aa-bb*bb)
            sx += aa*(2-4*bb*bb)*h
            sz += bb*(6-4*bb*bb)*h
        total_x += scale*sx/width
        total_z += scale*sz/2.5
    coefficient = -G*t*t*math.exp(-.31*t)*IMPULSE
    return [total_x*coefficient, total_z*coefficient]


def trial(p, x, z, directions):
    source = craft("tow", kind="kinematic", velocity=[SPEED, 0, 0])
    calls = [dict(tick=1, method="configure", args=CALM),
             dict(tick=2, method="sources", args=dict(enabled=507))]
    calls += [dict(tick=t, method="sample", args=dict(point=[x, 0, z])) for t in TIMES]
    case = dict(ticks=max(TIMES), seed=21, entities=[source], calls=calls,
                terrain=dict(form="flat", elevation=-12, water="dry"))
    report = p.call("plugin.run", id="ocean", case=case)["report"]
    actual = [q["result"]["velocity"][::2] for q in report["methods"] if q["method"] == "sample"]
    assert len(actual) == len(TIMES)
    reference = [integrate(directions, x, z, t) for t in TIMES]
    residual = [math.dist(a, b) for a, b in zip(actual, reference)]
    return dict(x=x, z=z, samples=len(actual), peakError=max(residual),
                rmsError=math.sqrt(mean(d*d for d in residual)),
                rmsReference=math.sqrt(mean(a*a+b*b for a, b in reference)))


if __name__ == "__main__":
    grid = cubature(18)
    with project() as installed:
        # Fully exposed positions outside the projected travelling body.
        sites = [(5.8, 3.4), (9., 6.), (-5.8, 3.6), (-1.2, 5.), (10., 3.2), (14., 6.), (-10., 0.)]
        cases = [trial(installed, x, z, grid) for x, z in sites]
        assert max(r["peakError"] for r in cases) < .002
        assert max(r["rmsReference"] for r in cases) > .01
        print(json.dumps(cases, indent=2, allow_nan=False))
