"""Estimate project limits for a small site without changing the pinned release.

Pass the JSON result as plugin.package.install.budgets. For an installed release
use its crowds entry with plugin.budget or run examples/budget.psy. Measure the
largest intended route and denied tick before exporting a project.
"""
import argparse
import json


def budget(walkers=0,birds=8,controllers=0):
    """Counts are active dynamic ground members, 3D flock and character movers."""
    if any(type(x) is not int or x<0 for x in (walkers,birds,controllers)):
        raise ValueError("Member counts must be nonnegative integers")
    n=walkers+birds+controllers
    if not 1<=n<=12:
        raise ValueError("This measured configuration targets one to twelve active members")
    return dict(systemFuel=dict(prePhysics=85_000+14_000*walkers+17_000*birds+22_000*controllers,
                                postPhysics=65_000+13_000*n+6_000*controllers),
                methodFuel=dict(configure=20_000,formation=115_000,move=50_000,
                                inspect=42_000,trace=18_000,page=28_000))


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for field in ("walkers","birds","controllers"):
        cli.add_argument("--"+field,type=int,default=0)
    args=cli.parse_args()
    print(json.dumps(dict(crowds=budget(**vars(args))),indent=2))
