"""Run a packaged Ocean module in a fresh empty project."""
from contextlib import contextmanager
from pathlib import Path
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from build import install, guestbuild


@contextmanager
def project():
    with guestbuild.sandbox() as p:
        p.revision = install(p, p.base)
        yield p


def conditions(**kw):
    return dict(dict(level=0,wind=[-13,2],fetch=120000,current=[-6,0.4],
                     swellA=[-1,0.24,1.24,30],swellB=[-0.75,-0.9,0.48,15],
                     seed=11,sources=511,weather=0,foamLife=1),**kw)
