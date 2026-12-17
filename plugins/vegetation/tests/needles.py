"""Measure conifer tip alignment on source geometry and repeat a public model cook."""
import argparse
import math
from copy import deepcopy
from pathlib import Path

from habitat import Workshop, guestbuild, save, digest

# Pair each cross section at texture v=0.5 with its midrib. Low-detail
# strips have two vertices here and folded strips have a central vertex.
SOURCE = """
const {book,shape,settings}=ctx.input
const tree=vegetation.species(book,'spruce')
tree.leaves={...tree.leaves,shape}
const m=vegetation.generate(tree,settings)
return {wood:m.skeleton,stats:m.stats,poses:[m.colliders,m.joints,m.parts.crown.settings.rig],
         cover:m.parts.crown.geometry.parts.map(({positions,uv})=>({positions,uv}))}
"""
CASES = [(.41, .89, 0), (.55, .45, 1), (.41, 1, 2), (1, 1, 3)]
TOLERANCE = .0003


def assess(info):
    centers = []
    for mesh in info['cover']:
        position, uv = mesh['positions'], mesh['uv']
        for i, point in enumerate(position):
            if uv[i][1] != .5:
                continue
            if uv[i][0] == .5:
                centers.append(point)
            elif uv[i][0] == 1 and uv[i+1] == [0, .5]:
                centers.append([(x+y)*.5 for x, y in zip(point, position[i+1])])
    tips = [(line['key'], line['path'][-1]) for line in info['wood'] if line['order'] == 1]
    assert centers and tips
    distances = sorted((min(math.dist(t, b) for b in centers), key) for key, t in tips)
    return dict(tips=len(tips), midribs=len(centers),
                aligned=sum(d < TOLERANCE for d, _ in distances),
                worst=distances[-1][0], median=distances[len(distances)//2][0],
                wood=digest(info['wood']), poses=digest(info['poses']),
                geometry=digest(info['cover']), stats=info['stats'])


def study(folder):
    folder.mkdir(parents=True, exist_ok=False)
    comparisons = []
    with guestbuild.sandbox() as p:
        ws = Workshop(p, folder)
        for detail, age, variant in CASES:
            settings = dict(detail=detail, age=age, variant=variant)
            pair = {}
            for shape in ('frond', 'needles'):
                inputs = dict(book=ws.book, shape=shape, settings=settings)
                pair[shape] = assess(ws.run(SOURCE, inputs, background=True))
            before, after = pair['frond'], pair['needles']
            assert before['wood'] == after['wood']
            assert before['poses'] == after['poses']
            assert after['aligned'] == after['tips']
            ratio = after['stats']['triangles'] / before['stats']['triangles']
            assert ratio < 1.17
            print('Detail', detail, 'tips', after['aligned'], 'worst in m',
                  after['worst'], 'triangle ratio', round(ratio, 4), flush=True)
            comparisons.append(dict(**settings, triangleRatio=ratio, **pair))
        ws.materials(('bark', 'frond'))
        original = next(x for x in ws.book['species'] if x['id'] == 'spruce')
        alternative = deepcopy(original)
        alternative['leaves']['shape'] = 'needles'
        options = dict(age=.89, detail=.41, variant=0)
        baseline = ws.generate(original, **options)
        proposed = ws.generate(alternative, **options)
        assert ws.generate(alternative, repeat=True, **options) == proposed['geometry']
        assert baseline['geometry']['wood'] == proposed['geometry']['wood']
        assert baseline['geometry']['crown'] != proposed['geometry']['crown']
        for key in ('joints', 'colliders', 'skeleton'):
            assert baseline[key] == proposed[key]
        save(folder / 'contacts.json', dict(toleranceM=TOLERANCE, comparisons=comparisons,
                before=baseline['geometry'], after=proposed['geometry'],
                measures='Source geometry before LOD, skinning and alpha testing'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('out', type=Path)
    study(parser.parse_args().out.resolve())
