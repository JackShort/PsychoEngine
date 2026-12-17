"""Run with python3 -B tests/spectral.py OUTPUT --sdk PUBLIC_SDK --engine PINNED_ENGINE.

Creates an isolated, unshipped measurement guest using Ocean's actual Rust and
WGSL. A direct 8x8 inverse DFT of the alias-folded 128x128 spectrum checks each
sixteenth node in both dimensions against the production WebGPU transforms.
The test uses only Python's standard library, rustc and the SDK browser fixture.
"""
import argparse
import base64
import cmath
import hashlib
import json
import math
import os
import shutil
import statistics
import struct
import subprocess
import sys
from pathlib import Path

TESTS = Path(__file__).resolve().parent
OCEAN = TESTS.parent
sys.path.insert(0, str(OCEAN))
import spectrum

N = 128
SPANS = (192, 48, 8)
CASES = ('combined', 'repeat', 'newSeed', 'swellA', 'swellB', 'swells', 'wind',
         'rotatedWind', 'shortFetch', 'lighterWind', 'calm', 'earlier', 'later', 'opposed')


def payload(folder, sdk):
    guest = folder/'guest'
    guest.mkdir()
    shutil.copytree(sdk/'sdk/simulation', guest/'psy')
    shutil.copy(OCEAN/'src/waves.rs', guest)
    shutil.copy(TESTS/'spectral.rs', guest)
    subprocess.run(['rustc', '--edition', '2024', '--target', 'wasm32-unknown-unknown',
                    '--crate-type=cdylib', '-Cpanic=abort', '-Copt-level=s', '-Cstrip=symbols',
                    '-Clink-arg=-zstack-size=65536', 'spectral.rs'], cwd=guest, check=True)
    gpu = spectrum.graph()
    gpu.update(abi=1, budget=dict(bytes=3000000, invocations=100000, vertices=0))
    gpu['resources'].update(
        probe=dict(kind='buffer', format='f32', bytes=480, channel='probe'),
        coefficients=dict(kind='buffer', format='vec4f', bytes=3*N*N*16),
        atPoints=dict(kind='buffer', format='vec4f', bytes=192))
    gpu['passes'].extend([
        dict(id='readCoefficients', stage='update', groups=[16,16,3], workgroup=[8,8,1],
             bindings=[dict(resource='modes', name='modes'),
                       dict(resource='coefficients', name='outSpectrum', access='readWrite')],
             source=spectrum.coefficient_wgsl+"""
@compute @workgroup_size(8,8,1) fn cs_main(@builtin(global_invocation_id) p:vec3u){
    outSpectrum[(p.z*128u+p.y)*128u+p.x]=fftCoefficients(fftBin(p.x,p.y),p.z);
}"""),
        dict(id='readPoints', stage='update', groups=[1,1,1], workgroup=[12,1,1],
             bindings=spectrum.wave_bindings+[dict(resource='probe', name='points'),
                      dict(resource='atPoints', name='values', access='readWrite')],
             source=spectrum.wave_wgsl+"""
@compute @workgroup_size(12,1,1) fn cs_main(@builtin(local_invocation_index) i:u32){
    values[i]=waves(vec2f(points[i*10u],points[i*10u+1u]));
}""")])
    permissions = ['time.tick', 'channel.write', 'gpu.frame', 'gpu.storage', 'gpu.channels', 'gpu.compute']
    manifest = dict(abi=2, version='1.0.0', profile='simulation-v2', targets=['headless','web'],
                    imports=['psy_v2.frame','psy_v2.publish'], capabilities=permissions,
                    limits=dict(fuel=500000, memoryPages=4, hostCalls=3, outputs=2),
                    simulation=dict(systems=['postPhysics'],channels=dict(
                        modes=dict(maxBytes=spectrum.MODE_BYTES),probe=dict(maxBytes=480))),gpu=gpu)
    return dict(id='spectrum', manifest=manifest, grants=permissions,
                wasm=base64.b64encode((guest/'spectral.wasm').read_bytes()).decode('ascii'))


def run(folder, sdk, engine):
    folder.mkdir(parents=True, exist_ok=False)
    env = dict(os.environ, ENGINE_STATE=str(folder/'state'), PYTHONDONTWRITEBYTECODE='1')
    packet = payload(folder, sdk)
    (folder/'field.data.json').write_text(json.dumps(packet))
    (folder/'field.psy').write_text("""// @use scene
begin("Spectrum","Ocean coefficient checks",{vegetation:0},
  {state:{},controls:{move:false},sdk:{version:1},ui:{title:"Spectrum"}},
  [0,2.7,5],[0,0.25,0],47)
shape("plate",[0,-.12,0],{kind:"box",size:[4.6,.22,4.6],color:"#242933",bevel:.08})
route("ticks",14,[],{"state/ticks":14})
const edit=await assemble()
const {revision}=await call("plugin.install",{
    base:edit.revision,requestKey:ctx.task+"/spectrum",...ctx.input.data
})
return {revision}
""")
    (folder/'field.game.psy').write_text("return {step(f){f.state.ticks=f.tick; return {}}}\n")
    out=folder/'build'
    subprocess.run([sys.executable, '-B', sdk/'scripts/author.py', folder/'field.psy',
                    '--engine', engine, '--out', out, '--browser'], check=True, env=env, cwd=folder)
    receipt=json.loads((out/'author.json').read_text())
    probe_env=dict(env, ENGINE_STATE=str(out/'state'))
    report=json.loads(subprocess.check_output(
        [engine,'--session',receipt['session'],'plugin.run','-'], env=probe_env, cwd=folder,
        input=json.dumps(dict(id='spectrum',case=dict(ticks=14))).encode()))['report']
    (out/'probe.json').write_text(json.dumps(report))
    (out/'engine.sha256').write_text(hashlib.sha256(engine.read_bytes()).hexdigest())
    subprocess.run(['node',TESTS/'spectral.mjs',sdk,out],check=True,env=env,cwd=folder)


def unpack(records, fmt):
    blob = b''.join(base64.b64decode(s, validate=True) for s in records)
    return list(struct.iter_unpack('<'+fmt, blob))


def rms(values):
    values=list(values)
    return math.sqrt(sum(x*x for x in values)/len(values))


def spectrum_check(tile, coeff, band):
    # Dirichlet sampling identity: on every 16th node of a 128x128 lattice,
    # all frequencies with equal residues modulo 8 share the same phase.
    # Accumulate their true amplitudes including each original gradient. A
    # direct (non-FFT) 8x8 inverse then predicts 64 production texels.
    span=SPANS[band]
    folded=[[0j]*4 for _ in range(64)]
    energy=[0.]*4
    tail=[0.]*4
    flux=[0.,0.]
    symmetry=0.
    active=0
    assert len(coeff)==len(tile)==N*N
    assert not any(coeff[0])
    for index,(hr,hi,vr,vi) in enumerate(coeff):
        if not any((hr,hi,vr,vi)):
            continue
        active+=1
        x,z=index%N,index//N
        neg=coeff[(-z%N)*N+(-x%N)]
        h,v=complex(hr,hi),complex(vr,vi)
        symmetry=max(symmetry,abs(h-complex(neg[0],-neg[1])),abs(v-complex(neg[2],-neg[3])))
        nx=x-N if x>=N//2 else x
        nz=z-N if z>=N//2 else z
        kx,kz=math.tau*nx/span,math.tau*nz/span
        length=math.hypot(kx,kz)
        vector=(h,v,1j*kx*h,1j*kz*h)
        alias=folded[(z%8)*8+x%8]
        for j,a in enumerate(vector):
            alias[j]+=a
            energy[j]+=abs(a)**2
            if band==2 or (band==1 and nx*nx+nz*nz>=144):
                tail[j]+=abs(a)**2
        power=-(v*h.conjugate()).imag/math.sqrt(9.81*length)
        flux[0]+=kx/length*power
        flux[1]+=kz/length*power

    assert active>0 and symmetry<1e-7, (active,symmetry)
    differences=[[] for _ in range(4)]
    for z in range(8):
        for x in range(8):
            texel=tile[(z*16)*N+x*16]
            direct=[0j]*4
            for i,values in enumerate(folded):
                twiddle=cmath.exp(1j*math.tau*((i%8)*x+(i//8)*z)/8)
                for j,v in enumerate(values):
                    direct[j]+=v*twiddle
            for j in range(4):
                differences[j].append(abs(direct[j]-texel[j]))
    direct_errors=[rms(d)/math.sqrt(e) for d,e in zip(differences,energy)]
    parseval=[abs(rms(p[j] for p in tile)**2/e-1) for j,e in enumerate(energy)]
    assert max(direct_errors)<0.001 and max(parseval)<0.001, (direct_errors,parseval)
    return dict(spanM=span,grid=[N,N],activeBins=active,maxConjugacyError=symmetry,
                direct8x8RelativeRms=direct_errors,parsevalRelativeError=parseval,
                variance=energy,omittedVariance=tail,directionalEnergy=flux)


def reference_variance(u,fetch):
    # Independent quadrature in angular frequency, avoiding the implementation's
    # wavenumber transform, its quadrature nodes and the GPU's lattice sum.
    alpha=.076*(u*u/(9.81*fetch))**.22
    peak=22*(9.81**2/(u*fetch))**(1/3)
    start=math.sqrt(9.81*math.tau*.65/192)
    end=math.sqrt(9.81*math.tau*54/8)
    width=(end-start)/32768
    variance=0.
    for i in range(32768):
        w=start+(i+.5)*width
        sigma=.07 if w<peak else .09
        bell=math.exp(-.5*((w-peak)/(sigma*peak))**2)
        variance+=alpha*9.81**2/w**5*math.exp(-1.25*(peak/w)**4)*3.3**bell*width
    return variance


def axis_summary(row):
    coeff=unpack(row['spectrum'],'4f')
    bands=[spectrum_check(unpack(tile,'4e'),coeff[i*N*N:(i+1)*N*N],i)
           for i,tile in enumerate(row['tiles'])]
    omitted=[math.sqrt(sum(b['omittedVariance'][j] for b in bands)) for j in range(4)]
    flux=[sum(b['directionalEnergy'][j] for b in bands) for j in range(2)]
    return dict(bands=bands,omittedRms=omitted,headingDegrees=math.degrees(math.atan2(flux[1],flux[0])),
                heightVariance=sum(b['variance'][0] for b in bands))


def resolved_check(row):
    # Reconstruct committed height, normal slopes and full orbital velocity
    # directly from the readback V and H at each of four surrounding nodes.
    # Horizontal velocity follows i*k_hat*V for deep-water orbitals.
    coeff=unpack(row['spectrum'],'4f')
    errors=[]
    for i in range(12):
        x,z,*cpu=row['cpu'][10*i:10*i+8]
        predicted=[0.,0.,0.,0.,-6.,.4]
        for band,period in enumerate(SPANS[:2]):
            gx,gz=x*N/period,z*N/period
            ix,iz=math.floor(gx),math.floor(gz)
            fx,fz=gx-ix,gz-iz
            for nx in range(-15,16):
                for nz in range(-15,16):
                    if band and nx*nx+nz*nz>=144:
                        continue
                    a,b,c,d=coeff[band*N*N+(nz%N)*N+(nx%N)]
                    if not (a or b or c or d):
                        continue
                    h,v=complex(a,b),complex(c,d)
                    length=math.hypot(nx,nz)
                    fields=(h,v,1j*math.tau*nx/period*h,1j*math.tau*nz/period*h,
                            1j*nx/length*v,1j*nz/length*v)
                    for dx,wx in ((0,1-fx),(1,fx)):
                        for dz,wz in ((0,1-fz),(1,fz)):
                            phase=cmath.exp(1j*math.tau*(nx*(ix+dx)+nz*(iz+dz))/N)
                            for j,value in enumerate(fields):
                                predicted[j]+=wx*wz*(value*phase).real
        errors.append([abs(a-b) for a,b in zip(predicted,cpu)])
    maximum=[max(column) for column in zip(*errors)]
    assert max(maximum)<0.00005,maximum
    return maximum


def check_points(row):
    err=[[] for _ in range(4)]
    angles=[]
    for i in range(12):
        cpu=row['cpu'][10*i+2:10*i+6]
        gpu=row['gpu'][4*i:4*i+4]
        assert int(row['cpu'][10*i+9])==row['tick']
        for j in range(4):
            err[j].append(cpu[j]-gpu[j])
        cosine=(1+cpu[2]*gpu[2]+cpu[3]*gpu[3])/(math.hypot(1,*cpu[2:])*math.hypot(1,*gpu[2:]))
        angles.append(math.degrees(math.acos(min(1.,max(-1.,cosine)))))
    seam=max(abs(row['gpu'][4*a+j]-row['gpu'][4*b+j])
             for a,b in [(5,11),(9,10)] for j in range(4))
    assert seam<.003,seam
    return dict(tick=row['tick'],frame=row['frame'],sampleRms=list(map(rms,err)),
                maxHeightM=max(map(abs,err[0])),normalRmsDegrees=rms(angles),
                maxTileSeam=seam,modeDigest=row['channel'][0]['revision'])


def verify(out):
    samples=json.loads((out/'samples.json').read_text())
    probe=json.loads((out/'probe.json').read_text())
    assert len(samples['records'])==len(CASES)
    rows=dict(zip(CASES,samples['records']))
    points={name:check_points(row) for name,row in rows.items()}
    for name in ('combined','wind','rotatedWind'):
        points[name].update(axis_summary(rows[name]))
        points[name]['maxResolvedErrors']=resolved_check(rows[name])
    assert points['combined']['modeDigest']==points['repeat']['modeDigest']
    assert rows['combined']['gpu']==rows['repeat']['gpu']
    assert points['combined']['modeDigest']!=points['newSeed']['modeDigest']
    assert rows['combined']['gpu']!=rows['newSeed']['gpu']
    assert points['opposed']['modeDigest']==probe['channels']['modes']['revision']
    assert not any(rows['calm']['gpu'])
    assert not any(points['calm']['sampleRms'])
    for name in ('swellA','swellB','swells','opposed'):
        assert max(points[name]['sampleRms'])<.002,points[name]
    for name in ('combined','newSeed','wind','rotatedWind','shortFetch','lighterWind'):
        h,v,sx,sz=points[name]['sampleRms']
        assert h<.065 and v<.25 and max(sx,sz)<.16,points[name]
        assert points[name]['normalRmsDegrees']<10.
    superposition=max(abs(a+b-c) for a,b,c in zip(rows['swellA']['gpu'],
                        rows['swellB']['gpu'],rows['swells']['gpu']))
    assert superposition<.003,superposition
    derivative=max(abs((rows['later']['cpu'][i*10+2]-rows['earlier']['cpu'][i*10+2])/.002
                       -rows['combined']['cpu'][i*10+3]) for i in range(12))
    assert derivative<.002,derivative
    for name in ('shortFetch','lighterWind'):
        assert rms(rows[name]['gpu'][::4])<rms(rows['wind']['gpu'][::4])
    wind,turned=points['wind'],points['rotatedWind']
    rotation=(turned['headingDegrees']-wind['headingDegrees'])%360
    assert abs(rotation-90)<.01 and abs(turned['heightVariance']/wind['heightVariance']-1)<1e-5
    reference=reference_variance(13,120000)
    error=abs(wind['heightVariance']/reference-1)
    assert error<.005,error
    max_fuel=max(r['postPhysics']['fuel'] for r in probe['hooks'])
    assert max_fuel<=500000
    gpu={}
    for name in ('fftRows','fftColumns'):
        by_frame={p['frame']:p['gpu'] for p in samples['timings']
                  if p['name'].split('.')[-1]==name and p['source']=='timestamp-query' and p['unit']=='ms'}
        gpu[name]=dict(samplesMs=by_frame,medianMs=statistics.median(by_frame.values()) if by_frame else None)
    summary=dict(engineSha256=(out/'engine.sha256').read_text().strip(),
                 build=json.loads((out/'author.json').read_text())['build'],camera=[0,2.7,5],
                 viewport=[640,360],profile='standard',device=samples['device'],gpuTimings=gpu,
                 maxReportedFuelFor12Samples=max_fuel,windReferenceVarianceM2=reference,
                 windRelativeError=error,rotationDegrees=rotation,superpositionError=superposition,
                 maxVelocityDerivativeErrorMps=derivative,
                 fields=['heightM','verticalMps','dhDx','dhDz'],
                 extraResolvedFields=['horizontalXMps','horizontalZMps'],cases=points)
    (out/'spectral.json').write_text(json.dumps(summary,indent=2,allow_nan=False)+'\n')
    print('PASS',out/'spectral.json', 'JONSWAP relative error',error, 'fuel',max_fuel)


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output',type=Path)
    parser.add_argument('--sdk',type=Path,default=os.environ.get('ENGINE_HOME'))
    parser.add_argument('--engine',type=Path,default=os.environ.get('ENGINE'))
    parser.add_argument('--verify-only',action='store_true')
    args=parser.parse_args()
    folder=args.output.resolve()
    if not args.verify_only:
        if not args.sdk or not args.engine:
            parser.error('provide --sdk and --engine or set ENGINE_HOME and ENGINE')
        run(folder,args.sdk.resolve(),args.engine.resolve())
    verify(folder/'build')
