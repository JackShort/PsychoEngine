"""Import real recordings and check process isolation, selection and provenance.

Usage: scripts/with-env python3 -B tests/e2e/recording_import.py --engine target/release/engine
"""
from argparse import ArgumentParser
from io import BytesIO
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import wave
from zipfile import ZipFile, ZIP_DEFLATED

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'scripts'))
from author import Client


def pcm16():
    stream = BytesIO()
    with wave.open(stream, 'wb') as wav:
        wav.setparams((2, 2, 16000, 0, 'NONE', 'not compressed'))
        wav.writeframes(b''.join(struct.pack('<hh', int(math.sin(i * .13) * 5500),
                                              int(math.sin(i * .17) * 3000))
                                 for i in range(8000)))
    return stream.getvalue()


def request(engine, name, raw, settings, *, bad=False, malformed=False):
    doc = json.dumps(dict(name=name, id='take', kind='memory', settings=settings)).encode()
    frame = b'PEAUDIO1' + struct.pack('<II', len(doc), len(raw)) + doc + raw
    proc = subprocess.run([engine, '__audio'], input=frame[:-1] if malformed else frame,
                          capture_output=True, timeout=40)
    out = proc.stdout
    assert proc.returncode == 0 and out[:8] == b'PEAUDIO1', (proc.returncode, out[:120], proc.stderr[:512])
    code, h, n = struct.unpack_from('<BII', out, 8)
    assert len(out) == 17+h+n
    header = json.loads(out[17:17+h])
    payload = out[17+h:]
    if bad:
        assert code == 1 and not payload and isinstance(header, str) and header, (code, header)
        return header
    assert code == 0 and payload, header
    return header, payload


def run(engine, reference, work):
    os.environ.update(ENGINE_HOME=str(ROOT), ENGINE_RESIDENT='0')
    for v in ('ENGINE_SESSION', 'ENGINE_SOCKET'):
        os.environ.pop(v, None)
    client = Client(engine, work/'state')
    project = work/'project'
    client('project.create', path=str(project), template='blank', requestKey='project')
    client.session = client('session.open', project=str(project), requestKey='open')['session']
    def head():
        return client('session.attach')['revision']

    assets = project/'assets'
    assets.mkdir(exist_ok=True)
    wav = pcm16()
    (assets/'test.wav').write_bytes(wav)

    def local(ext, key, settings):
        return client('asset.import', base=head(), id=key, path='assets/test.' + ext,
                      settings=settings, author='engine test', license='CC0', requestKey=key)

    unchanged = head()
    (assets/'test.ogg').write_bytes(b'OggS' + bytes(80))
    try:
        local('ogg', 'broken', {'stream': True})
        raise AssertionError('accepted damaged Ogg')
    except RuntimeError as exc:
        assert 'invalid_request' in str(exc), str(exc)
    assert unchanged == head()
    (assets/'test.flac').write_bytes(b'fLaC'+bytes(72))
    try:
        local('flac', 'broken-flac', {'stream':True, 'codec':'flac'})
        raise AssertionError('accepted damaged FLAC')
    except RuntimeError as exc:
        assert 'invalid_request' in str(exc) and 'CodecsRaw' not in str(exc), str(exc)
    assert unchanged == head()
    assert 'length' in request(engine, 'test.wav', wav, {}, malformed=True, bad=True)
    assert request(engine, 'bad.mp3', b'not a recording', {}, bad=True)
    print('Damaged FLAC and Ogg, unreadable MP3 and truncated frame refused without changing the project')

    for ext in ('wav', 'flac', 'ogg', 'mp3'):
        path = assets/('test.'+ext)
        if ext != 'wav':
            codec = {'flac': 'flac', 'ogg': 'vorbis', 'mp3': 'libmp3lame'}[ext]
            subprocess.run(['ffmpeg','-y','-loglevel','error','-i',str(assets/'test.wav'),
                            '-c:a',codec,'-strict','experimental',str(path)], check=True, timeout=30)
        if ext == 'flac':
            # ER-165. The plain stream + codec request once failed at the CLI host.
            full = local(ext, 'full-flac', dict(stream=True, codec='flac'))['details']['asset']
            report = full['settings']['report']
            assert (report['channels'], report['frames'], report['rate']) == (2, 8000, 16000), report
            assert (project/'.engine/blobs'/full['digest']).read_bytes().startswith(b'fLaC')
            assert full['settings']['recipe'] == dict(stream=True, codec='flac')
            print('ER-165 FLAC', full['digest'], full['bytes'])
            before = head()
            try:
                local(ext,'bad-codec',dict(stream=True,codec='xxx'))
                raise AssertionError('accepted an unsupported codec')
            except RuntimeError as exc:
                assert 'invalid_request' in str(exc) and 'codec' in str(exc), str(exc)
            assert before == head()
        for codec in ('adpcm','flac'):
            options = dict(stream=True, mono=True, seconds=.125, start=.0625, codec=codec,
                           caption='recording caption')
            got = local(ext, ext+'-'+codec, options)
            row = got['details']['asset']
            assert row, got
            report = row['settings']['report']
            assert report['channels'] == 1 and report['frames'] == 2000 and report['rate'] == 16000, report
            assert row['settings']['caption'] == options['caption']
            assert row['settings']['recipe'] == options
            assert (project/'.engine/blobs'/row['digest']).read_bytes()[:4] == (b'RIFF' if codec == 'adpcm' else b'fLaC')
            if reference and ext in ('wav', 'flac'):
                _, other = request(reference, path.name, path.read_bytes(), options)
                assert other == (project/'.engine/blobs'/row['digest']).read_bytes(), (ext, codec, len(other), row['bytes'])
            print('Stream', ext, codec, report['frames'], row['bytes'])

    settings = dict(start=.1, seconds=.2, gain=1.5, mono=True, fade=.01)
    header, content = request(engine,'test.wav',wav,settings)
    with wave.open(BytesIO(content),'rb') as take:
        assert take.getnframes()==3200 and take.getnchannels()==1 and take.getframerate()==16000
        samples=struct.unpack('<3200h',take.readframes(3200))
        assert samples[0]==samples[-1]==0 and max(samples)>3000
    if reference:
        _, other = request(reference,'test.wav',wav,settings)
        assert other==content, 'PCM edit differs from Rust'
    source_digest = local('wav','raw-source',{'cue':'raw-source'})['details']['asset']['digest']
    blob = project/'.engine/blobs'/source_digest
    blob.parent.mkdir(parents=True,exist_ok=True)
    if not blob.exists():
        blob.write_bytes(wav)
    assert blob.read_bytes()==wav
    source_index = project/'fab'/'sources.json'
    source_index.parent.mkdir(parents=True, exist_ok=True)
    source_index.write_text(json.dumps([dict(digest=source_digest, file='test.wav',
                                           uid='local-test', seller='engine test', license='CC0')]))
    params = dict(id='take', kind='audio', digest=source_digest, file='test.wav', settings=settings)
    before=head()
    client('fab.import', base=before, dryRun=True, requestKey='dry', **params)
    assert before==head()
    rec = client('fab.import', base=before, requestKey='published', **params)['details']['asset']
    assert rec['distribute'] and rec['format']=='wav' and rec['license']=='CC0 1.0'
    assert rec['author']=='engine test'
    assert rec['settings']['provenance']['digest']==source_digest
    assert rec['settings']['audio']['frames']==3200
    assert (project/'.engine/blobs'/rec['digest']).read_bytes()==content
    archive=BytesIO()
    with ZipFile(archive, mode='w', compression=ZIP_DEFLATED) as z:
        z.writestr('choices/test.wav',wav)
        z.writestr('choices/other.wav',wav)
    assert 'multiple' in request(engine,'test.zip',archive.getvalue(),settings,bad=True)
    chosen=dict(file='choices/test.wav',**settings)
    _, selected=request(engine,'test.zip',archive.getvalue(),chosen)
    assert selected==content
    print('PCM edit, Fab dry-run, catalogue provenance, archive selection and reload passed')


if __name__ == '__main__':
    ap=ArgumentParser(description=__doc__)
    ap.add_argument('--engine', type=Path, default=ROOT/'target/release/engine')
    ap.add_argument('--reference', type=Path)
    args=ap.parse_args()
    with TemporaryDirectory(prefix='pe-recording-') as work:
        run(args.engine.resolve(),args.reference and args.reference.resolve(),Path(work))
