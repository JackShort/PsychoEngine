"""Export the real spray kernels with a measured input rather than unknown waves.

Run with ENGINE_HOME and ENGINE pointing to the public SDK and CLI:
    python3 -B tests/spray_proof.py PATH_TO_NEW_FOLDER [--browser]
Only the water, hull and weather inputs are manufactured. The release vertex,
fragment and particle logic is shared without test branches. Five additional
GPU pools make simultaneous counterfactuals at the exact same ticks.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

PACKAGE = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(PACKAGE))
import spray

# A travelling breaker, signed coastal correction, pitched moving hull and rock.
# Each equation below is independently evaluated by the browser test.
FRONT = """
fn waves(p:vec2f)->vec4f {
    let phase = .86*p.x + 2.7*oe.clock.z;
    let abreast = 1.3*p.y - .9*oe.clock.z;
    return vec4f(.52*sin(phase) + .13*sin(abreast),
                 1.404*cos(phase) - .117*cos(abreast),
                 .4472*cos(phase), .169*cos(abreast));
}
fn coastal(p:vec2f)->vec4f {
    return vec4f(.074*cos(.45*p.y+1.6*oe.clock.z),
                 smoothstep(.59,.92,sin(.86*p.x+2.7*oe.clock.z)), 0., 0.);
}
fn interaction(p:vec2f)->vec4f { return vec4f(0.,0.,0.,10.); }
fn seafloor(p:vec2f)->f32 { return -8.; }
"""
FORCING = """
@compute @workgroup_size(1)
fn cs_main() {
    let t = oe.clock.z;
    let pitch = .11 * cos(2. * t);
    let flags = select(oe_params.x, 0u, oe.ids.x > 72u);
    sea[0] = vec4f(1.2,t,f32(oe_params.y),30000.);
    sea[1] = vec4f(-1.,0.,-4.,.28);
    sea[2] = vec4f(-1.,0.,.52,7.306);
    sea[4] = vec4f(221.,f32(flags),1025.,1.);
    sea[5] = vec4f(1.,0.,1.,0.);
    sea[6] = vec4f(2.*t,1.2+.16*sin(t),0.,5.);
    sea[7] = vec4f(2.,.16*cos(t),0.,1.5);
    sea[8] = vec4f(cos(pitch),sin(pitch),0.,1.55);
    sea[9] = vec4f(-sin(pitch),cos(pitch),0.,1.);
    sea[30] = vec4f(.42,5.4,1.46,3.1);
}
"""
PLANE = """
struct Grid { @builtin(position) clip:vec4f, @location(0) p:vec3f, }
@vertex fn vs_main(@builtin(vertex_index) j:u32, @builtin(instance_index) i:u32)->Grid {
    let d = array(vec2f(0,0),vec2f(1,0),vec2f(0,1),vec2f(0,1),vec2f(1,0),vec2f(1,1))[j];
    let p = (vec2f(f32(i%192u),f32(i/192u))+d-96.)*.25;
    let pos = vec3f(p.x,1.2+waves(p).x+coastal(p).x,p.y);
    return Grid(oe.clip*vec4f(pos,1.),pos);
}
@fragment fn fs_main(v:Grid)->OESurface {
    let m = waves(v.p.xz);
    return oe_surface(vec3f(.018,.091,.164)*(1.+.58*m.x+.76*m.z),v.p,v.p,1.);
}
"""


def manifest():
    source = spray._graph([dict(resource='sea', name='sea')], FRONT)
    resources = {}
    shaders = dict(source['shaders'], setFront=FORCING, surfaceProbe=FRONT + PLANE)
    passes = []
    for label, removed in [('', 0), *zip(spray.SOURCES, spray.MASKS), ('wind', 0)]:
        resources['sea' + label] = dict(kind='buffer', format='vec4f', bytes=46 * 16)
        resources.update({k + label: v for k, v in source['resources'].items()})
        passes.append(dict(id='setFront' + label, shader='setFront', stage='update',
                           params=[240 ^ removed, 0 if label == 'wind' else 13, 0, 0],
                           groups=[1, 1, 1], workgroup=[1, 1, 1],
                           bindings=[dict(resource='sea'+label, name='sea', access='readWrite')]))
        for p in source['passes'][:-1]:
            bindings = [dict(b, resource=b['resource'] + label) for b in p['bindings']]
            passes.append(dict(p, id=p['id'] + label, bindings=bindings))
    passes += [dict(id='surfaceProbe', stage='draw', shader='surfaceProbe', bindings=[],
                    vertices=6, instances=192 * 192, depth='write'), source['passes'][-1]]
    gpu = dict(abi=1, resources=resources, shaders=shaders, passes=passes,
               budget=dict(bytes=5000000, invocations=75000, vertices=300000))
    return dict(abi=2, profile='simulation-v2', version='1.0.0', targets=['headless', 'web'],
                imports=[], capabilities=['gpu.compute', 'gpu.render', 'gpu.storage',
                                          'gpu.frame', 'gpu.particles', 'gpu.scene'],
                limits=dict(memoryPages=0, fuel=0, hostCalls=0, outputs=0), gpu=gpu)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder', type=Path)
    parser.add_argument('--browser', action='store_true')
    args = parser.parse_args()
    folder = args.folder.resolve()
    folder.mkdir(parents=True)
    home = Path(os.environ['ENGINE_HOME'])
    engine = Path(os.environ.get('ENGINE', home / 'target/release/engine'))
    env = dict(os.environ, ENGINE_STATE=str(folder / 'sessions'))
    env.pop('ENGINE_SOCKET', None)
    project = folder / 'front'
    session = None

    def call(op, **kw):
        if session:
            kw['session'] = session
        result = subprocess.run([engine, op, '-'], env=env, capture_output=True, text=True,
                                input=json.dumps(kw), timeout=120)
        if result.returncode:
            raise RuntimeError(op + ' ' + (result.stderr or result.stdout))
        return json.loads(result.stdout)

    call('project.create', path=str(project), template='blank', requestKey='blank')
    opened = call('session.open', project=str(project), requestKey='open')
    session = opened['session']
    graph = manifest()
    edit = call('plugin.install', base=opened['revision'], id='sprayprobe',
                manifest=graph, grants=graph['capabilities'], requestKey='test')
    job = call('build.create', revision=edit['revision'], requestKey='compile')
    done = call('job.wait', job=job['id'], timeoutMs=90000)
    assert done['state'] == 'succeeded', done
    build = done['build']
    check = call('build.verify', build=build)
    call('export.web', build=build, path='dist/test', requestKey='export')
    info = call('plugin.inspect', id='sprayprobe')['plugins'][0]
    real = spray.graph()['shaders']
    assert graph['gpu']['shaders']['sprayDraw'] == real['sprayDraw']
    assert real['sprayFlight'].endswith(spray._source('flight'))
    receipt = dict(build=build, export=str(project / 'dist/test'), verified=check,
                   engineSha256=hashlib.sha256(engine.read_bytes()).hexdigest(),
                   sources=spray.SOURCES, fields=spray.FIELDS, pools=spray.POOLS,
                   shaderSha256={k: hashlib.sha256(spray._source(k).encode()).hexdigest()
                                 for k in ['clear', 'flight', 'draw']},
                   estimate=info['gpu']['estimate'])
    (folder / 'spray.json').write_text(json.dumps(receipt, indent=2) + '\n')
    print(build, receipt['estimate'])
    if args.browser:
        subprocess.run(['node', Path(__file__).with_suffix('.mjs'), folder], env=env, check=True)


if __name__ == '__main__':
    main()
