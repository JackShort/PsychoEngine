"""WebGPU surface and shoreline lighting. No host-specific uniforms or scripts."""
from pathlib import Path
from coast import coast_bindings, coast_wgsl
from spectrum import wave_bindings, wave_wgsl
from ocean_shared import sea_binding

SHADERS = Path(__file__).resolve().parent/"shaders"


def code(name):
    return (SHADERS/(name+".wgsl")).read_text(encoding="utf8")


def graph():
    surface = "\n".join((wave_wgsl, coast_wgsl, code("light")))
    bindings = [sea_binding, *wave_bindings, *coast_bindings,
                dict(resource="@sky",name="dome"),dict(resource="@scene",name="sceneColor"),
                dict(resource="airCells",name="bubbles"),dict(resource="coastSurfA",name="flow"),dict(resource="coastWaveA",name="waterplane")]
    resources = dict(airCells=dict(kind="texture",format="rgba8unorm",extent=[256,256]))
    shaders = dict(frothMap=code("froth"), surfaceDraw=surface+"\n"+code("surface"),
                   waterFilm=surface+"\n"+code("film"))
    sectors, bands = 256, 192
    passes = [
        dict(id="frothMap",stage="init",shader="frothMap",groups=[32,32,1],
             workgroup=[8,8,1],bindings=[dict(resource="airCells",name="tile",access="write")]),
        dict(id="surfaceDraw",stage="draw",lighting=dict(version=1,directional=True,local=True),shader="surfaceDraw",depth="write",
             blend="replace",vertices=sectors*bands*6,params=[sectors,bands,0,0],
             bindings=bindings+[dict(resource="coastDrive",name="drive")]),
        dict(id="waterFilm",stage="post",lighting=dict(version=1,directional=True,local=True),shader="waterFilm",vertices=3,bindings=bindings)]
    return dict(resources=resources,shaders=shaders,passes=passes)
