"""Local shoaling, swash and interaction patch. All history belongs to the renderer.

The public sampler returns corrections to the FFT, allowing the near field to
fade without tiling or pinning the open sea to the finite coastline grid.
"""
from pathlib import Path

N, SPACING_MM = 256, 500
SUBSTEPS = 4
_SHADERS = Path(__file__).parent / "shaders"


def _shader(name):
    return (_SHADERS / ("coast_" + name + ".wgsl")).read_text(encoding="utf8")


def _bind(resource, name=None, write=False):
    binding = {"resource": resource, "name": name or resource}
    if write:
        binding["access"] = "write"
    return binding


def _writer(resource, name=None):
    return _bind(resource, name, True)


coast_bindings = [_bind("bed"), _bind("coast"), _bind("wake"), _bind("@clamp", "oClamp")]
coast_wgsl = _shader("sample")


def graph():
    from spectrum import wave_bindings, wave_wgsl
    return _solver(wave_bindings, wave_wgsl)


def _solver(wave_bindings, wave_wgsl):
    """The conformance fixture injects a calibrated plane wave at this boundary."""
    resources = dict(bed=dict(kind="terrain", origin=[-64, -64], spacingMm=SPACING_MM, extent=[N, N]))
    names = ("coast", "wake", "coastBase", "coastDrive", "coastPressure", "coastMemory",
             "coastWaveA", "coastWaveB", "coastSurfA", "coastSurfB")
    resources.update({name: dict(kind="texture", format="rgba16float", extent=[N, N]) for name in names})
    shaders = {
        "coastFloor": _shader("floor"),
        "coastForce": wave_wgsl + "\n" + _shader("transport") + _shader("force"),
        "coastStep": _shader("transport") + _shader("step"),
        "coastFinish": _shader("finish"),
    }
    passes = []

    def dispatch(name, bindings, shader=None, params=None):
        passes.append(dict(id=name, stage="update", shader=shader or name, bindings=bindings,
                           groups=[N//8, N//8, 1], workgroup=[8, 8, 1], params=params or [0]*4))

    dispatch("coastFloor", [_bind("sea"), _bind("bed"), _writer("coastBase")])
    dispatch("coastForce", wave_bindings + [
        _bind("sea"), _bind("coastBase"), _bind("coast"), _bind("coastWaveB","wake"), _bind("coastSurfA"),
        _bind("@clamp", "oClamp"), _writer("coastDrive"), _writer("coastPressure"),
        _writer("coastMemory"), _writer("coastWaveA")])
    for step in range(SUBSTEPS):
        old, new = ("A", "B") if step % 2 == 0 else ("B", "A")
        dispatch("coastFlux" + str(step + 1), [
            _bind("sea"), _bind("coastDrive"), _bind("coastPressure"),
            _bind("coastSurf" + old, "oldSurf"), _bind("coastWave" + old, "oldWave"), _bind("@clamp", "velocityClamp"),
            _writer("coastSurf" + new, "newSurf"), _writer("coastWave" + new, "newWave")],
            shader="coastStep", params=[step, SUBSTEPS, 0, 0])
    dispatch("coastFinish", [_bind("sea"), _bind("coastDrive"), _bind("coastPressure"),
                             _bind("coastMemory"), _bind("coastSurfA"), _bind("coastWaveA"),
                             _writer("coast"), _writer("wake"), _writer("coastWaveB","headHistory")])
    return dict(resources=resources, shaders=shaders, passes=passes)
