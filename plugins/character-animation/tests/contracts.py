"""Exercise public animation/transport boundaries in an isolated blank project."""
from pathlib import Path
import json,sys,subprocess
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from build import guestbuild


def probe(folder):
    folder.mkdir(parents=True)
    p=guestbuild.Project(folder)
    sim=p.call('plugin.inspect',sdk='rust')['host']['simulation']
    types=json.loads(subprocess.check_output([p.binary,'sdk.types','{}'],env=p.env))
    lines=json.dumps(types['declarations']).replace('\\n','\n').splitlines()
    declarations=[line for line in lines if any(k in line.lower() for k in
        ('sound(', 'soundcursor','soundcontrol','audiocursor', 'voicecursor', 'sourcecursor', 'transport(', 'audio('))]
    imports=[s['name'] for s in sim['imports']]
    rows=dict(imports=imports,providers=sim['providers'],playback=declarations,
              requirements=dict(bone='A stable joint or socket transform, source tick and stage',
                override='Weight-one local translation on pelvis after clip sampling, before IK',
                transport='Active dialogue cue, decoded source sample, rate and pause state'))
    rows.update(animation=sim['animation'])
    assert sim['animation']['joints']
    for op in ('bone','joint_read','joint_write','sound_cursor'):
        assert 'psy_v2.'+op in imports
    guestbuild.write(folder/'contracts.json',rows)
    print('simulation ABI',sim['abi'],'joints, controls, sample cursor')
    return rows

if __name__=='__main__':probe(Path(sys.argv[1]).resolve())
