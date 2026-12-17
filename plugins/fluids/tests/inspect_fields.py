"""Independent decoding of the public presentation record plus an offline slice viewer."""
import argparse,base64,struct,math,json
from pathlib import Path
from lab import *

def read_layer(frame,slot):
    raw=base64.b64decode(frame['data'],validate=True)
    assert len(raw)==27136 and guestbuild.sha(raw)==frame['sha256']
    packet=list(struct.iter_unpack('<4f',raw[slot*13568:(slot+1)*13568]))
    assert all(math.isfinite(value)for row in packet for value in row)
    head=packet[:16]
    nx,ny,nz,capacity=map(int,head[3])
    cells=[packet[16+j*2]+packet[17+j*2] for j in range(nx*ny*nz)]
    particles=[packet[656+j*2]+packet[657+j*2]for j in range(capacity)if packet[656+j*2][3]>0]
    return dict(tick=frame['tick'],solver=int(head[0][1]),mode=int(head[0][2]),region=int(head[0][0]),
       resolution=[nx,ny,nz],bounds=dict(center=head[1][:3],extent=head[2][:3],rotation=head[4]),
       data=cells,particles=particles,header=head)
def decode(folder):
    spatial=read(folder/'spatial.json')
    a=read(folder/'author.json')
    assert spatial['source']['manifest']==a['manifest']
    return [read_layer(frame,i)for frame in spatial['frames']for i,_ in enumerate(a['plan']['regions'])]
def viewer(folder):
    layers=decode(folder)
    body=(HERE/'viewer.mjs').read_text()
    pre='''<!doctype html><meta charset="utf-8"><title>Fluids · field inspection</title>
<style>body{background:#0d1d28;color:#dce9ef;font:16px system-ui;max-width:1100px;margin:3vh auto;padding:0 16px}
select,label{font:15px system-ui;color:#bff3f5;background:#172f43;border:1px solid #315367;border-radius:4px;padding:8px}
section{display:flex;gap:10px;align-items:center;flex-wrap:wrap;margin:18px 0}
canvas{background:#0c1821;width:min(100%,790px);border:1px solid #40586b}pre{white-space:pre-wrap;font-size:14px;color:#b7d8de}
h1{font-weight:600}p{line-height:1.6}strong{color:#76ece2}</style>
<h1>Fluids · cell inspection</h1>
<p>The selected region uses local axes in metres. Each arrow shows a projected velocity. Hatching marks solid cells.
The upper and lower limits below apply to the selected slice. Hover over a cell for all values.</p>
<section><select id="time"></select><select id="field"></select>
<label>Slice <input type="range" min="0" id="slice"></label>
<label><input type="checkbox" id="arrows" checked> Velocity</label>
<label><input type="checkbox" id="beads" checked> Parcels</label></section>
<p id="scale"></p><canvas width="1000" height="630"></canvas><pre id="data"></pre>
<script>const layers='''
    (folder/'slices.html').write_text(pre+json.dumps(layers,separators=(',',':'))+';\n'+body+'\n</script>',encoding='utf8')
    return layers
if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('folder',type=Path)
    print('Plotted',len(viewer(p.parse_args().folder)),'slices')
