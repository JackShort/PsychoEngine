"""Join WebGPU inspection samples to the corresponding sealed-player trace.

The harness brackets a running screenshot with two inspections. Each saved
post-capture observation has an exact presentation tick. The image itself
comes from somewhere inside the recorded frame interval.
"""
import csv
import hashlib
import json
import math
import re

def correlate(folder,key):
    frames=folder/'full'
    proof=json.loads((frames/'proof.json').read_text())
    author=json.loads((folder/'author.json').read_text())
    assert proof['build']==author['build'] and not proof['errors']
    rows={int(s['tick']):s for s in csv.DictReader((folder/'flight.csv').read_text().splitlines())}
    matched=[]
    for name,interval in proof['captures'].items():
        data=(frames/(name+'.json')).read_bytes()
        sample=json.loads(data)
        assert hashlib.sha256(data).hexdigest()==interval['stateSha256']
        assert hashlib.sha256((frames/(name+'.png')).read_bytes()).hexdigest()==interval['sha256']
        assert sample['build']==proof['build']
        if name in ('menu','manual','opposite','cut') or sample['tick']>max(rows):
            continue
        present=sample['metrics']['presented']
        tick=sample['hud']['tick']
        assert interval['ticks'][1]==sample['tick']==present['tick']==tick
        assert interval['frames'][1]==present['frame']
        row=rows[tick]
        ui={node['id']:node['name'] for node in sample['ui']['semantics'] if 'id' in node}
        def expect(label,value,precision):
            actual=float(ui[label].split(' ')[0].replace('°',''))
            assert abs(actual-value)<precision+1e-5,(label,actual,value,tick)
        assert int(row['sourceTick'])==tick-1
        assert row['phase']==ui['phase'],(name,ui['phase'],row['phase'])
        if key=='aircraft':
            expect('bank',-math.degrees(float(row['bank'])),.5)
            expect('speed',float(row['speed'])*3.6,.5)
            expect('wind',float(row['windX']),.051)
            expect('height',max(0,float(row['y'])-.778),.05)
            expect('gear',float(row['gearContacts']),0)
            if name=='tail':
                angles=[float(v) for v in re.findall(r'(-?[0-9.]+)°',ui['surface'])]
                assert len(angles)==2 and all(abs(a-math.degrees(float(row[k])))<.05001
                                         for a,k in zip(angles,['elevator','fin']))
        elif key=='spacecraft':
            expect('left',float(row['leftN']),.5)
            expect('right',float(row['rightN']),.5)
            expect('speed',float(row['speed']),.005)
        else:
            expect('gear',float(row['probes']),0)
            expect('speed',float(row['speed']),.005)
        matched.append(dict(name=name,capture=interval,postInspection=present,observedHUD=ui,
                            graphicsSnapshotTick=sample['metrics']['graphics']['tick'],reference=row))
    assert len(matched)>3
    (folder/'matching.json').write_text(json.dumps(matched,indent=2)+'\n')
    print('Matched',len(matched),'presentations to controls and physics',flush=True)
