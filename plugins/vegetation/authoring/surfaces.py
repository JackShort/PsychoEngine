"""Generate original, redistributable bark and foliage PBR textures from equations.

Only the standard library is required. Archives are deterministic, with a fixed
file order and timestamps. Regenerating a map changes its content address.
"""

from io import BytesIO
from functools import lru_cache
import hashlib
import math
from pathlib import Path
import struct
from zipfile import ZipFile, ZipInfo, ZIP_DEFLATED
import zlib

PI = math.pi
TAU = 2 * PI


def png(n, data):
    def chunk(tag, raw):
        return struct.pack(">I", len(raw)) + tag + raw + struct.pack(">I", zlib.crc32(tag + raw))
    rows = b"".join(b"\0" + data[i:i + n * 4] for i in range(0, n * n * 4, n * 4))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) +
            chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


def u8(x):
    return max(0, min(255, round(x)))


def grain_cells(cols, rows, seed):
    # Wrapping anisotropic Voronoi edges break the ridges into interlocking
    # pieces. A cell's colour variation is stable under texture repetition.
    def value(i, j, c):
        h = ((i + 1) * 2854981 + (j + 1) * 196613 + c * 92837111 + seed) & 0xffffffff
        h = ((h ^ (h >> 16)) * 2246822519) & 0xffffffff
        h = ((h ^ (h >> 13)) * 3266489917) & 0xffffffff
        return (h ^ (h >> 16)) / 4294967296
    lut = [[(.1+.8*value(i,j,0), .1+.8*value(i,j,1), value(i,j,2))
            for i in range(cols)] for j in range(rows)]

    def evaluate(x, y):
        x, y = x*cols, y*rows
        ix, iy = math.floor(x), math.floor(y)
        d, e, hue = 20, 20, 0
        for j in range(iy-1, iy+2):
            row = lut[j % rows]
            for i in range(ix-1, ix+2):
                u, v, tint = row[i % cols]
                a, b = i + u - x, j + v - y
                r = a*a + b*b
                if r < d:
                    e, d, hue = d, r, tint
                elif r < e:
                    e = r
        return math.sqrt(e)-math.sqrt(d), hue
    return evaluate


def noise(nx,ny,seed):
    """Periodic cubic value field without image or external data."""
    def lattice(x,y):
        h = (x*7814669 + y*16255139 + seed*9731) & 0xffffffff
        h = ((h ^ (h >> 16)) * 2246822519) & 0xffffffff
        h = ((h ^ (h >> 13)) * 3266489917) & 0xffffffff
        return (h ^ (h >> 16)) * (2./4294967296) - 1
    data = [[lattice(x,y) for x in range(nx)] for y in range(ny)]
    def field(u,v):
        x,y = u*nx,v*ny
        i,j = math.floor(x),math.floor(y)
        s,t = x-i,y-j
        s,t = s*s*(3-2*s),t*t*(3-2*t)
        lo,hi = data[j%ny],data[(j+1)%ny]
        i,k = i%nx,(i+1)%nx
        return ((1-s)*lo[i]+s*lo[k])*(1-t) + ((1-s)*hi[i]+s*hi[k])*t
    return field


def bark(n):
    coarse, fine = grain_cells(13, 4, 731), grain_cells(35, 9, 5247)
    weather, stain, pores = noise(7,9,283), noise(19,17,2342), noise(117,105,178)
    curl, knots = noise(6,5,1481), noise(23,16,7772)
    fibre, rays = noise(97,18,186), noise(152,74,6224)
    heights, lichen = [], []
    for j in range(n):
        v = (j+.5)/n
        for i in range(n):
            u = (i+.5)/n
            a = knots(u,v)
            x = u + .018*curl(u,v) + .004*a + .002*math.sin(TAU*(11*v-4*u))
            y = v + .051*curl(v,u) + .019*knots(v,u)
            x += .002*pores(x,y)
            crack, scale = coarse(x,y)
            second, fleck = fine(x+.011*stain(x,y), y)
            dust = pores(u,v)
            thread = fibre(x,y)
            grain = rays(x,y)
            plate = min(1, crack*3.15)**.53
            flake = min(1, second*4.25)**.45
            h = plate*(.7+.35*scale) + flake*(.19+.11*fleck)
            h += .17*thread + .11*grain + .042*dust + .12*a
            heights.append(h)
            patch = .83*weather(x,y) + .59*stain(x,y) + .31*dust + .18*grain
            lichen.append(min(1,max(0,2.25*(patch-.56))))
    for i,h in enumerate(heights):
        y,x=divmod(i,n)
        dx = heights[y*n+(x+1)%n]-heights[y*n+(x-1)%n]
        dy = heights[(i+n)%(n*n)]-heights[(i-n)%(n*n)]
        strength=122/math.sqrt(.45+dx*dx+dy*dy)
        grain = 43 + h*70
        moss = lichen[i]
        yield ((u8(grain+23*moss),u8(grain*.946+42*moss),u8(grain*.825+39*moss),255),
               (u8(128-dx*strength),u8(128-dy*strength),u8(128+.67*strength),255),
               (u8(162+h*72),u8(241-h*29+22*moss),0,255))


def foliage(n, kind):
    # Render masked leaflets in UV space. +V is down. Local V=1 is the petiole.
    colors = [(177, 184, 150, 0)] * (n * n)
    normals = [(128, 128, 255, 255)] * (n * n)
    def blade(x, y, dx, dy, r, k, vein=True, twist=0):
        length = math.hypot(dx, dy)
        ex, ey = dx / length, dy / length
        for j in range(max(0, int((min(y, y + dy) - r * 1.5) * n)),
                       min(n, int((max(y, y + dy) + r * 1.5) * n) + 1)):
            for i in range(max(0, int((min(x, x + dx) - r * 1.5) * n)),
                           min(n, int((max(x, x + dx) + r * 1.5) * n) + 1)):
                px, py = (i + .5) / n - x, (j + .5) / n - y
                t = (px * ex + py * ey) / length
                if t <= 0 or t >= 1:
                    continue
                s = (py * ex - px * ey) / r - twist * math.sin(PI * t)
                w = math.sin(PI * t) ** (.54 if kind == "broad" else .8)
                if kind == "broad":
                    w *= ((.76 + .35*t) *
                          (1 - .19*math.cos(9*PI*t+s*.68+twist) - .041*math.sin(31*PI*t+s)))
                if abs(s) > (w + (2.2/(r*n) if kind=="broad" else 0) if vein else 1):
                    continue
                idx = j * n + i
                if vein and kind=="broad":
                    # Authored leaf masks are sampled under subpixel projection.
                    # Carry colour through a narrow transparent gutter. A pixel
                    # exactly on the contour has half coverage.
                    side = abs(s)
                    alpha = u8(127.5 + (w - side) * r * n * 220)
                    if alpha < colors[idx][3] and alpha < 128:
                        continue
                    age = math.sin(1.3*k + 5*x + 13*y)
                    rib_width = max(.018, .79 / (r*n))
                    ridge = math.exp(-((side/rib_width)**2))
                    shaft = (t + .016*math.sin(6*t + age)) * 5.3
                    rib = math.cos(TAU * (shaft - .74*side + .11*side*side))
                    vein_tint = 22*ridge + (9*max(rib,0)**10 + 4*rib)*(1-side*.57)
                    # Broken sunlight off the waxy face; the vein ridge and
                    # varying leaflet inclination share the same normal map.
                    noise = 3*math.cos(i*3.9 + j*7.2) + 4*math.sin(11*t + 7*s + k)
                    br = k*.91 + vein_tint + 8*t - 33*side*side + noise
                    br += 7*math.sin(6*t + 2.7*s + age)
                    colors[idx] = (u8(br*(.81+.087*age)+vein_tint*.44),
                                   u8(br), u8(br*(.93-.094*age)), alpha)
                    tangent = 23*math.cos(k*.97) + 34*(t-.44) - 6*math.sin(PI*t)
                    curl = 39*math.sin(k) + 51*s + (9 if s < 0 else -9) - 7*ridge
                    n2 = math.sqrt(max(0, 126*126 - tangent*tangent - curl*curl))
                    normals[idx] = (u8(128+ex*tangent-ey*curl),u8(128+ey*tangent+ex*curl),u8(128+n2),255)
                elif vein:
                    rib = abs(s) < .032 or math.cos(41 * t - abs(s) * 2.8) > .986
                    br = k + (20 if rib else 0) + 12 * math.cos(6 * t + s * 3) - 23 * abs(s)
                    colors[idx] = (u8(br * .96), u8(br), u8(br * .81), 255)
                    normal = 42 * s + (9 if s < 0 else -9)
                    normals[idx] = (u8(128 - ey * normal), u8(128 + ex * normal), 250, 255)
                else:
                    colors[idx] = (135, 124, 82, 255)
    if kind == "broad":
        # One compound spray of lateral shoots and a terminal rosette.
        blade(.5, 1, 0, -.9, .009, 106, False)
        for j in range(4):
            for s in (-1, 1):
                dx, y = (.313 - .032 * j) * s, .88 - .18 * j - .028 * s
                blade(.5, y, dx, -.18, .006, 110, False)
                for i in range(7):
                    t = .143 + .139 * i
                    a = 1.04 if i == 6 else (.14 + j * .069 if i % 2 == 0 else 2.23 + .09 * math.sin(j))
                    a += .143*math.sin(13*j-5*i-22*s)
                    blade(.5 + dx * t, y - .18 * t, s * (.14 + .009 * j) * math.sin(a),
                          -(.122 + .008 * j) * math.cos(a), .048, 148 + (i * 37 + j * 89 + s * 43) % 96,
                          twist=.23 * s)
        for j in range(5):
            a = (j - 2) * .53
            blade(.5, .246, .23 * math.sin(a), -.23 * math.cos(a), .075, 184 + 29 * math.sin(j), twist=.37*math.sin(j*3.6))
    elif kind == "frond":
        blade(.5, 1, 0, -.97, .012, 120, False)
        for j in range(17):
            for s in (-1, 1):
                v = j / 17
                blade(.5, .97 - v * .85, s * (.16 + .303 * math.sin((.22 + v * .814) * PI)),
                      -.095 - .07 * math.sin(v * PI), .032, 155 + (j * 41 + s * 31) % 93, twist=-s * .4)
        blade(.5, .19, 0, -.18, .04, 221)
    else:
        raise ValueError("Unknown surface " + kind)
    # A transparent gutter prevents small leaf tips from wrapping onto
    # the opposite edge at oblique angles. Preserve the petiole anchor.
    border = max(1, n // 128)
    for y in range(n):
        for x in range(n):
            if y < border or x < border or x >= n-border or (y >= n-border and abs(x-.5*n) > .018*n):
                j=y*n+x
                colors[j]=(*colors[j][:3],0)
    return zip(colors, normals, [(255, 181, 0, 255)] * (n * n))


@lru_cache(maxsize=6)
def generated(name,n):
    if name not in ("bark","broad","frond"):
        raise ValueError(name)
    archive_data = BytesIO()
    maps = dict(color="color.png", normal="normal.png", orm="orm.png")
    samples = bark(n) if name == "bark" else foliage(n,name)
    buffers = [bytearray() for _ in range(3)]
    for pixel in samples:
        for dst, src in zip(buffers,pixel):
            dst.extend(src)
    with ZipFile(archive_data, mode="w") as archive:
        for file,pixels in zip(maps.values(),buffers):
            archive.writestr(ZipInfo(file),png(n,pixels),compress_type=ZIP_DEFLATED)
    return maps,archive_data.getvalue()


def surface(root,name,n=None):
    """Return an immutable local source and settings for public asset.import."""
    if n is None:
        n=512 if name in ("bark","broad") else 384
    maps,data=generated(name,n)
    digest=hashlib.sha256(data).hexdigest()
    folder=Path(root)/"assets"/"vegetation"
    folder.mkdir(exist_ok=True,parents=True)
    path=folder/(name+"-"+digest[:16]+".zip")
    if path.exists():
        if path.read_bytes()!=data:
            raise ValueError("Material content drift " + path.name)
    else:
        with path.open("xb") as dest:
            dest.write(data)
    return dict(id="veg-" + name + "-" + digest[:10], path=path.relative_to(root).as_posix(),
                settings=dict(kind="surface", maps=maps, flags=int(name != "bark")),
                author="OuterEngine Vegetation procedural material", distribute=True,
                license="Original example maps")
