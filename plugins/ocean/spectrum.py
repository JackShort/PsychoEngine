"""Ocean ABI 1 GPU graph. Independent of the sea renderer and guest loader."""
import base64
import math
import struct
from pathlib import Path

_SHADERS = Path(__file__).resolve().parent / 'shaders'
_TILES = ('fftLong', 'fftMid', 'fftShort')
MODE_BYTES = 823 * 16


def _shader(name):
    return (_SHADERS / ('fft' + name + '.wgsl')).read_text(encoding='utf8')


def _bind(name, access='read'):
    return dict(resource=name, name=name, access=access)


coefficient_wgsl = _shader('Coefficients')
wave_wgsl = _shader('Sample')
wave_bindings = [_bind(k) for k in _TILES] + [dict(resource='@repeat', name='oRepeat')]


def graph():
    # One source of twiddles for all six transforms. Add a column of padding to
    # the transposed buffer to avoid a power-of-two stride on the row writes.
    twiddles = b''.join(struct.pack('<ff', math.cos(i*math.tau/128), math.sin(i*math.tau/128))
                        for i in range(64))
    resources = dict(
        modes=dict(kind='buffer', format='vec4f', bytes=MODE_BYTES, channel='modes'),
        fftRows=dict(kind='buffer', format='vec4f', bytes=3*128*129*16),
        roots=dict(kind='buffer', format='vec2f', bytes=len(twiddles),
                   data=base64.b64encode(twiddles).decode('ascii')),
    )
    resources.update({k: dict(kind='texture', format='rgba16float', extent=[128, 128]) for k in _TILES})
    shaders = {'fft'+axis: _shader(axis)+'\n'+_shader('Axis') for axis in ('Rows', 'Columns')}

    shaders['fftRows'] = coefficient_wgsl + '\n' + shaders['fftRows']

    def dispatch(shader, bindings):
        return dict(id=shader, shader=shader, stage='update', groups=[128, 3, 1],
                    workgroup=[64, 1, 1], bindings=[_bind('roots'), *bindings])

    passes = [
        dispatch('fftRows', [_bind('modes'), _bind('fftRows', 'readWrite')]),
        dispatch('fftColumns', [_bind('fftRows'), *[_bind(k, 'write') for k in _TILES]]),
    ]
    return dict(resources=resources, shaders=shaders, passes=passes)
