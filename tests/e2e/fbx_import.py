"""Import FBX files with the real program, which reads them in a process of its own.

Usage: scripts/with-env python3 -B tests/e2e/fbx_import.py --engine target/release/engine
"""
from argparse import ArgumentParser
from io import BytesIO
import json
import os
from pathlib import Path
import subprocess
import sys
import time
from tempfile import TemporaryDirectory
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
from author import Client

# A plate of one metre by two, in centimetres and with Z up, that is painted and slides by three metres in a second
PLATE = '''; FBX 7.4.0 project file
FBXHeaderExtension: {
 FBXVersion: 7400
}
GlobalSettings: {
 Properties70: {
  P: "UnitScaleFactor", "double", "Number", "",1
  P: "UpAxis", "int", "Integer", "",2
  P: "UpAxisSign", "int", "Integer", "",1
  P: "FrontAxis", "int", "Integer", "",1
  P: "FrontAxisSign", "int", "Integer", "",-1
  P: "CoordAxis", "int", "Integer", "",0
  P: "CoordAxisSign", "int", "Integer", "",1
 }
}
Objects: {
 Geometry: 100, "Geometry::Plate", "Mesh" {
  Vertices: *12 { a: 0,0,0,100,0,0,100,0,200,0,0,200 }
  PolygonVertexIndex: *4 { a: 0,1,2,-4 }
  LayerElementUV: 0 {
   Name: "map1"
   MappingInformationType: "ByPolygonVertex"
   ReferenceInformationType: "Direct"
   UV: *8 { a: 0,0,1,0,1,1,0,1 }
  }
 }
 Model: 200, "Model::Plate", "Mesh" { Version: 232 }
 Material: 250, "Material::paint", "" {
  ShadingModel: "phong"
  Properties70: {
   P: "DiffuseColor", "Color", "", "A",0.8,0.4,0.2
  }
 }
 Texture: 260, "Texture::paint", "" { RelativeFilename: "gone.png" }
 AnimationStack: 300, "AnimStack::Slide", "" {
  Properties70: {
   P: "LocalStart", "KTime", "Time", "",0
   P: "LocalStop", "KTime", "Time", "",46186158000
  }
 }
 AnimationLayer: 310, "AnimLayer::Base", "" { Version: 100 }
 AnimationCurveNode: 320, "AnimCurveNode::T", "" {
  Properties70: {
   P: "d|X", "Number", "", "A",0
   P: "d|Y", "Number", "", "A",0
   P: "d|Z", "Number", "", "A",0
  }
 }
 AnimationCurve: 330, "AnimCurve::", "" {
  KeyTime: *2 { a: 0,46186158000 }
  KeyValueFloat: *2 { a: 0,300 }
  KeyAttrFlags: *1 { a: 260 }
  KeyAttrDataFloat: *4 { a: 0,0,0,0 }
  KeyAttrRefCount: *1 { a: 2 }
 }
}
Connections: {
 C: "OO",100,200
 C: "OO",200,0
 C: "OO",250,200
 C: "OP",260,250,"DiffuseColor"
 C: "OO",310,300
 C: "OO",320,310
 C: "OP",320,200,"Lcl Translation"
 C: "OP",330,320,"d|X"
}
'''.encode()


def read(engine, file):
    """What the program answers that reads the file."""
    proc = subprocess.run([engine, '__fbx', '3', '2'], input=file, capture_output=True, timeout=60)
    assert proc.returncode == 0, (proc.returncode, proc.stderr[:512])
    return proc.stdout


def run(engine, work):
    block = read(engine, PLATE)
    assert block[:4] == b'PFBX' and b'Plate' in block and b'Slide' in block, block[:80]
    assert read(engine, PLATE) == block
    for file, words in ((b'', 'ends too early'), (b'no model, only words in a file', 'is no FBX file'), (PLATE[:1500], 'is damaged')):
        said = read(engine, file).decode()
        assert words in said, said

    os.environ.update(ENGINE_HOME=str(ROOT), ENGINE_RESIDENT='0')
    for v in ('ENGINE_SESSION', 'ENGINE_SOCKET'):
        os.environ.pop(v, None)
    client = Client(engine, work/'state')
    project = work/'project'
    client('project.create', path=str(project), template='blank', requestKey='project')
    client.session = client('session.open', project=str(project), requestKey='open')['session']

    def head():
        return client('session.attach')['revision']

    (project/'assets').mkdir(exist_ok=True)

    def bring(name, key, settings={}):
        return client('asset.import', base=head(), id=key, path='assets/' + name, settings=settings,
                      author='engine test', license='CC0-1.0', distribute=True, requestKey=key)['details']['asset']

    (project/'assets/plate.fbx').write_bytes(PLATE)
    with ZipFile(project/'assets/plate.zip', 'w') as z:
        z.writestr('kit/plate.fbx', PLATE)
    for name, key in (('plate.fbx', 'plate'), ('plate.zip', 'packed')):
        asset = bring(name, key)
        report = asset['settings']['report']
        said = json.dumps(report)
        assert report['triangles'] == 2, report
        assert 'paint names the color picture gone.png' in said, said
        size = [b - a for a, b in zip(report['bounds']['min'], report['bounds']['max'])]
        assert max(abs(x - y) for x, y in zip(size, (1, 2, 0))) < 1e-4, size
        assert [c['name'] for c in report['clips']] == ['Slide'], report['clips']
        print(name, asset['bytes'], 'bytes')

    asset = bring('plate.fbx', 'roomy', {'readLimits': {'memoryGiB': 5, 'minutes': 3}})
    assert asset['settings']['report']['triangles'] == 2, asset
    unchanged = head()
    try:
        bring('plate.fbx', 'greedy', {'readLimits': {'memoryGiB': 5000}})
        raise AssertionError('accepted 5000 GiB')
    except RuntimeError as exc:
        assert 'memoryGiB from 1 to 1024' in str(exc), str(exc)
    (project/'assets/broken.fbx').write_bytes(PLATE[:1500])
    try:
        bring('broken.fbx', 'broken')
        raise AssertionError('accepted half an FBX file')
    except RuntimeError as exc:
        assert 'is damaged' in str(exc), str(exc)
    assert unchanged == head()
    print('Half a file is refused and changes nothing')

    # Many small files, each a little different, so that none is read for another
    files = [PLATE.replace(b'200,0,0,200', b'%d,0,0,%d' % (200 + i, 200 + i)) for i in range(40)]
    began = time.monotonic()
    batch = client('import.batch', items=[dict(file=f'{i}.fbx', text=f.decode()) for i, f in enumerate(files)])
    assert batch['succeeded'] == 40 and len({r['digest'] for r in batch['rows']}) == 40, batch
    print(f'40 files in one batch: {time.monotonic() - began:.2f} s')


if __name__ == '__main__':
    ap = ArgumentParser(description=__doc__)
    ap.add_argument('--engine', type=Path, default=ROOT/'target/release/engine')
    args = ap.parse_args()
    with TemporaryDirectory(prefix='pe-fbx-') as work:
        run(args.engine.resolve(), Path(work))
