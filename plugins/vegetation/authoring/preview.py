"""Read-only inspection guides for a square image captured by the public player.

Keep all guides separate from the archived WebGPU evidence. Inputs are the
camera recorded for that frame, a workshop record, and optional cooked weights.
"""
from html import escape
import math
from pathlib import Path


def projection(camera, side):
    def dot(a,b):
        return sum(x*y for x,y in zip(a,b))
    def cross(a,b):
        return [a[i-2]*b[i-1]-b[i-2]*a[i-1] for i in range(3)]
    def minus(a,b):
        return [x-y for x,y in zip(a,b)]
    def unit(a):
        n=math.sqrt(dot(a,a))
        return [x/n for x in a]
    eye=camera["eye"]
    forward=unit(minus(camera["target"],eye))
    right=unit(cross(forward,[0,1,0]))
    up=cross(right,forward)
    focal=(side/2)/math.tan(math.radians(camera["fov"])*.5)
    def point(p):
        delta=minus(p,eye)
        depth=dot(forward,delta)
        if depth<=0:
            return None
        k=focal/depth
        return (side/2+k*dot(right,delta),side/2-k*dot(up,delta),k)
    return point


def preview(folder,image,camera,model,weights=None,side=768):
    """Write a portable HTML inspection report. These guides use bind pose."""
    project=projection(camera,side)
    lines=[]
    branches=["#fefcb6","#f5b652","#f38064","#e484af"]
    for branch in model["skeleton"]:
        points=list(filter(None,map(project,branch["path"])))
        if len(points)<2:
            continue
        coords=" ".join(f"{p[0]:.2f},{p[1]:.2f}" for p in points)
        order=max(0,min(3,branch["order"]))
        lines.append(f'<polyline points="{coords}" stroke="{branches[order]}" stroke-width="{2.3-.42*order}"/>')
    proxies=[]
    for capsule in model["colliders"]:
        p,q=project(capsule["bottom"]),project(capsule["top"])
        if p and q:
            r=capsule["radius"]*(p[2]+q[2])
            proxies.append(f'<line x1="{p[0]:.2f}" y1="{p[1]:.2f}" x2="{q[0]:.2f}" y2="{q[1]:.2f}" stroke-width="{r:.2f}"/>')
    vertices=[]
    for part in (weights or {}).values():
        for x,y,z,w in part["weights"]:
            p=project([x,y,z])
            if p:
                hue=max(10,190-360*(w-.5))
                vertices.append(f'<circle fill="hsl({hue:.0f} 90% 69%)" cx="{p[0]:.1f}" cy="{p[1]:.1f}" r="1.7"/>')
    out=Path(folder)/"guides.html"
    out.write_text(f"""<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Vegetation · Specimen inspection</title>
<style>
body{{margin:4vw auto;background:#122221;color:#e6eee6;font:16px system-ui;max-width:min(91vw,800px)}}
h1{{font:500 34px Georgia,serif}}p{{line-height:1.6;color:#b8c8bf}}a{{color:#e7ca89}}label{{margin-right:1.2em}}
input{{accent-color:#e7ca89}}figure{{position:relative;margin:1.3em 0}}img,svg{{display:block;width:100%}}
svg{{position:absolute;inset:0}}#b:not(:checked)~figure .b,#c:not(:checked)~figure .c,#w:not(:checked)~figure .w{{display:none}}
</style><h1>{escape(model["specimen"])} &nbsp;·&nbsp; Age {model["age"]:.1f}</h1>
<input type="checkbox" id="b" checked><label for="b">Branch paths</label>
<input type="checkbox" id="c" checked><label for="c">Trunk proxy</label>
<input type="checkbox" id="w"><label for="w">Skin weights</label>
<figure><img src="{escape(image)}" alt="Oak from the sealed game">
<svg viewBox="0 0 {side} {side}" aria-label="Optional bind-pose guides">
<g class="c" stroke="#49ffdb" stroke-linecap="round" opacity=".52">{''.join(proxies)}</g>
<g class="b" fill="none">{''.join(lines)}</g><g class="w">{''.join(vertices)}</g>
</svg></figure><p>These guides project the rest pose. Wind can displace the canopy. The teal band sketches the trunk capsule.
Warm lines mark the trunk and primary branches, pink marks higher orders.
The {len(vertices):,} dots sample every third fine vertex. Cyan indicates a largest joint weight of 0.5 and orange indicates 1.</p>
<p><a href="{escape(image)}">Open the unmodified frame</a> · <a href="weights.json">Cooked weight samples</a> ·
<a href="models/{escape(model['name'])}.json">Specimen record</a></p></html>""")
    return out
