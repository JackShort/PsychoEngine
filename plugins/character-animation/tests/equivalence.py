"""Compare exported active and plugin-free poses at the same authored ticks."""
import json,sys
from math import dist
from pathlib import Path
from api import build

def compare(path,left='voyage',right='baked'):
    frames=[]
    for profile in ['standard','compact']:
        root=Path(path)/profile
        def read(name):
            rows=json.loads((root/name/'frames.json').read_text())
            return {row['tick']:row for row in rows}
        a=read(left);b=read(right)
        assert set(a)==set(b) and len(a)>=10
        for tick,v in a.items():
            other=b[tick]
            assert v['camera']==other['camera']
            assert set(v['joints'])==set(other['joints'])
            assert len(v['morphs'])==len(other['morphs'])==12
            positions={k:dist(m[12:15],other['joints'][k][12:15]) for k,m in v['joints'].items()}
            rotation={k:max(abs(x-y) for x,y in zip(m[:12],other['joints'][k][:12])) for k,m in v['joints'].items()}
            values={row['target']:row['weight'] for row in other['morphs']}
            facial={row['target']:abs(row['weight']-values[row['target']]) for row in v['morphs']}
            frames.append(dict(profile=profile,tick=tick,positionM=max(positions.values()),
                 matrix=max(rotation.values()),morph=max(facial.values()),joints=positions,
                 rotations=rotation,weights=facial,sole=v['soles'],contactM=v['tipErrorsM'],
                 renderedPositionM=v['maxJointM']))
    build.guestbuild.write(Path(path)/'matched-poses.json',frames)
    summary={k:max(row[k] for row in frames) for k in ('positionM','matrix','morph','renderedPositionM')}
    print('live vs baked',len(frames),'frames',summary)
    assert max(summary.values())<.0001
    return summary

if __name__=='__main__':compare(sys.argv[1])
