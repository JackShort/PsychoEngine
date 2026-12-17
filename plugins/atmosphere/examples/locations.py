"""Two procedural stages built with public scene.patch operations.

All shapes are original. Weather controls live in project data and Psychoscript.
"""
from math import sin, cos, tau, pi, hypot, atan2, sqrt
from random import Random

SEATS = {
    "harbour": ([17, 10, 31], [-5, 7, -7], 48),
    "mountain": ([-3, 11, 20], [3, 10, -12], 58),
}

TIMBER, BRASS, IRON, LIGHT = "#553425", "#af793a", "#293035", "#ffb359"


def rot(axis, radians):
    q = [0, 0, 0, cos(.5 * radians)]
    q[axis] = sin(.5 * radians)
    return q


def xyz(p):
    return [round(x, 4) for x in p]


class Location:
    def __init__(self, place):
        self.rng = Random(749 if place == "harbour" else 1301)
        self.ops = []
        self.parts = []
        self.place = place

    def flush(self, tag):
        for i in range(0, len(self.parts), 120):
            group = dict(kind="group", parts=self.parts[i:i + 120])
            self.ops.append(dict(op="create", id=tag + str(i // 120), at=[0, -6 if self.place == "mountain" else 0, 0],
                                 components={"Visual": group}))
        self.parts = []

    def light(self, name, pos, power, radius=5, color=LIGHT):
        if self.place == "mountain":
            pos = [pos[0], pos[1] - self.ground(pos[0], pos[2]), pos[2]]
        self.ops.append(dict(op="create", id=name, at=pos, components={
            "Light": dict(color=color, lumens=power, radius=radius)}))

    def part(self, pos, size, color, kind="box", yaw=0, **props):
        v = dict(kind=kind, size=xyz(size), translation=xyz(pos), color=color, roughness=.76)
        if yaw:
            v["rotation"] = rot(1, yaw)
        if kind in ("cylinder", "cone", "sphere", "torus"):
            v["segments"] = 14
        v.update(props)
        self.parts.append(v)

    def beam(self, p, q, thickness, color, cord=False, **kw):
        x, y, z = [b - a for a, b in zip(p, q)]
        length = hypot(x, y, z)
        den = sqrt(max(0, 2 * length * (length + y)))
        qrot = [z / den, 0, -x / den, (length + y) / den] if den > .0001 else [1, 0, 0, 0]
        self.part([(a + b) * .5 for a, b in zip(p, q)], [thickness, length, thickness],
                  color, "cylinder" if cord else "box", rotation=qrot, **kw)

    def glow(self, p, radius, height):
        x, y, z = p
        for h in [-1, 1]:
            self.part([x, y + .54 * h * height, z], [radius * 1.22, .09, radius * 1.22], IRON)
        self.part(p, [radius, height, radius], LIGHT, emission=4.8)
        for dx in [-.47, .47]:
            for dz in [-.47, .47]:
                self.part([x + radius * dx, y, z + radius * dz], [.028, height, .028], IRON)

    def mesh(self, positions, color, **props):
        self.parts.append(dict(kind="mesh", positions=positions, color=color,
                               roughness=.87, **props))

    def boulders(self, tag, centers, n=7, snow=False):
        # Each ring has a different centre to vary the distant profiles.
        r = self.rng
        palettes = (["#404950", "#586168", "#4a5460", "#ced8db"] if snow else
                    ["#424448", "#525355", "#656056", "#7d796b"])
        faces = [[] for _ in palettes]
        for x, y, z, w, h, d in centers:
            offset, slope, drift = r.random(), r.uniform(-.22, .22), r.uniform(-.37, .36)
            rings = []
            for j, strength in enumerate([1, .81, .44]):
                ring = []
                for i in range(n):
                    a = i * tau / n + offset + j * .14
                    rad = strength * r.uniform(.77, 1.18)
                    ring.append(xyz([x + w * (cos(a) * rad + j * slope),
                                     y + h * (.37 * j + r.uniform(-.18, .17)),
                                     z + d * (sin(a) * rad + j * drift)]))
                rings.append(ring)
            top = xyz([x + 2.3 * w * slope, y + h, z + 2.3 * d * drift])
            for i in range(n):
                prev = (i + 1) % n
                for j in range(2):
                    a, b = rings[j][i], rings[j][prev]
                    c, d0 = rings[j + 1][i], rings[j + 1][prev]
                    faces[r.randrange(0, 3)].extend([a, c, b])
                    faces[r.randrange(1, 4) if j == 1 and snow else r.randrange(0, 3)].extend([b, c, d0])
                faces[3 if snow or r.random() > .38 else 2].extend(
                    [rings[2][i], top, rings[2][prev]])
        for c, points in zip(palettes, faces):
            if points:
                self.mesh(points, c)
        self.flush(tag)

    def peaks(self):
        r = self.rng
        for level, z in enumerate([-187, -136, -89]):
            row = []
            for j in range(21):
                x = -285 + 28 * j
                y = r.uniform(19, 62) * (1 - .29 * level) + 16 * abs(sin(j * .61))
                if self.place == "mountain":
                    y += 17 + 35 * abs(sin(j * 1.27))
                    if -36 < x < 70:
                        y *= [.85, .61, .46][level]
                else:
                    y *= .71 - .123 * level
                row.append([x, -8, z + r.uniform(-10, 10), r.uniform(24, 48), y, r.uniform(16, 33)])
            self.boulders("horizon" + str(level) + "-", row, n=10,
                          snow=level == 0 or self.place == "mountain")

    def harbour(self):
        r = self.rng
        rocks = []
        for i in range(57):
            a = i * tau / 57
            d = 3 + 5 * r.random()
            size = r.uniform(.7, 3.6)
            rocks.append([-15 + cos(a) * d, -.88, -5 + sin(a) * d * .78,
                          size, r.uniform(1.25, 3.08), size * .74])
        self.boulders("breakwater", rocks)
        part = self.part
        # Tapered masonry tower. The crown is lit by a beacon housing.
        def tower(y,d,h,color,**kw):
            part([-15,y,-5],[d,h,d],color,'cylinder',**kw)
        tower(.65,9.,3.4,'#706860')
        tower(2.5,5.6,.4,'#877e72')
        for i in range(14):
            tower(3.19+.96*i,4.74-i*.115,.97,'#a24732' if 7<=i<10 else '#efe3c2')
        tower(16.65,3.9,.28,'#5a5550')
        tower(16.99,4.52,.41,'#373437')
        tower(17.36,3.22,.43,'#efe3c2')
        tower(18.28,2.63,1.43,'#ffcf75',emission=4.8)
        tower(19.1,3.4,.24,'#222528')
        tower(19.37,2.99,.35,'#7d3828')
        tower(19.64,2.54,.20,'#71382a')
        tower(19.83,1.96,.22,'#593023')
        tower(20.,1.34,.18,'#392920')
        tower(20.76,.15,1.48,'#332820')
        for i in range(12):
            a=tau*i/12
            part([-15+1.36*cos(a),18.28,-5+1.36*sin(a)],[.10,1.65,.10],'#272533','cylinder')
            part([-15+2.07*cos(a),17.68,-5+2.07*sin(a)],[.065,1.02,.065],'#312f32','cylinder')
            part([-15+2.*cos(a),18.12,-5+2.*sin(a)],[.078,.077,1.09],'#312f32',yaw=-a)
        for i in range(4):
            part([-14.88,4.9+3.25*i,-2.7-.18*i],[.55,.85,.11],'#283749')
        self.light("beacon", [-14, 18.3, -3.35], 340, 7.5, "#ffcd73")
        self.flush("beaconTower")
        for i in range(9):
            x, z = 20 + 4.5 * i, -7.5 - 6.3 * i
            part([x, .18, z], [.88, .93, .88], "#ba3b29", "cylinder")
            part([x, .91, z], [.48, .63, .48], "#f08732", "cylinder")
            part([x, 1.31, z], [.24, .17, .24], LIGHT, "cylinder", emission=2)
        woods = ["#85512e", "#794b31", "#8e5c37", "#985f3e", "#98643d"]
        for i in range(60):
            part([-5.8 + .4 * i, 1.89, 0], [.396, .22, 8], r.choice(woods))
        for z in [-3.7, 3.7]:
            part([6, 1.55, z], [24, .53, .33], TIMBER)
            for i in range(7):
                x = i * 3.92 - 5.78
                part([x, .68, z], [.44, 3.59, .44], TIMBER, "cylinder")
                for yy in [1.36, 2.37]:
                    part([x, yy, z], [.47, .14, .47], IRON, "cylinder")
                for yy in [2.08, 2.14, 2.20]:
                    part([x, yy, z], [.47, .054, .47], "#ab8a5e", "cylinder")
                if i != 6:
                    self.beam([x, .3, z], [x + 1.84, 1.65, z], .23, TIMBER)
                    self.beam([x + 3.92, .3, z], [x + 2.08, 1.65, z], .23, TIMBER)
                    if z < 0 or i in [0, 2]:
                        for dx, a, b in [(0, 2.38, 2.21), (1.96, 2.21, 2.38)]:
                            self.beam([x + dx, a, z], [x + dx + 1.96, b, z], .05, "#b58f53", True)
        for i, x in enumerate([-5.78, 6.0, 17.76]):
            part([x, 2.94, 3.7], [.19, 1.6, .19], TIMBER)
            self.glow([x, 3.78, 3.7], .38, .58)
            self.light("pier" + str(i), [x, 3.76, 3.1], 135)
        # Exposed quay. Open shape along the sight line to the rain gauge.
        for x, z in [(-4.8, -2.6), (-3.54, -2.62), (5.74, 2.67), (14, -2.56)]:
            part([x, 2.56, z], [1.15, 1.12, 1.1], r.choice(woods))
            for side in [-.45, .45]:
                part([x + side, 2.56, z], [.084, 1.15, 1.17], IRON)
                part([x, 2.56 + side, z], [1.16, .089, 1.15], TIMBER)
            self.beam([x - .45, 2.11, z + .58], [x + .45, 3.01, z + .58], .1, TIMBER)
        self.flush("wharf")
        self.shelter(2)
        self.cutter()

    def shelter(self, y):
        part = self.part
        alpine = self.place == "mountain"
        stain = "#7c3925" if alpine else "#653726"
        roof = "#405258" if alpine else "#a13b2a"
        # The underside of this open shed sits exactly at the shelter boundary.
        part([12, y + 5.07, 0], [10, .14, 8], stain)
        for x in [7.36, 12, 16.64]:
            for side in [-1, 1]:
                z = side * 3.68
                part([x, y + 2.48, z], [.32, 5.04, .32], stain)
                part([x, y + .61, z], [.46, 1.22, .46], IRON)
                part([x, y + 1.31, z], [.48, .13, .48], BRASS)
                self.beam([x, y + 3.65, z], [x, y + 4.93, z - side * 1.45], .21, stain)
                self.beam([x, y + 5.14, z], [x, y + 7.12, 0], .24, stain)
        for s in [-1, 1]:
            part([12, y + 4.8, 3.74 * s], [10.1, .44, .38], stain)
            part([12, y + 6.16, s * 2.02], [10.27, .23, 4.61], roof,
                 rotation=rot(0, s * .47), roughness=.4, metallic=.3)
            for i in range(18):
                x = 7 + i * 10 / 17
                self.beam([x, y + 7.29, 0], [x, y + 5.19, 4.1 * s], .075, IRON)
            if alpine:
                part([12, y + 6.34, s * 2.04], [10.32, .28, 4.66],
                     "#e2e8e9", rotation=rot(0, s * .47))
        part([12, y + 7.24, 0], [10.42, .24, .34], IRON)
        for i, x in enumerate([9.6, 14.4]):
            self.glow([x, y + 4.21, 2.44], .46, .91)
            self.light("shelter" + str(i), [x, y + 3.74, 2.44], 320, 7)
        self.flush("shelterRoof")

    def cutter(self):
        # Small working boat opposite the harbour mouth.
        part = self.part
        carmine, white = "#b13722", "#f6dfb4"
        x, z = -9.63, 7.7
        part([x, .59, z], [7.6, 1.42, 2.28], carmine, bevel=.43)
        part([x, 1.24, z], [7.38, .23, 2.39], IRON, bevel=.08)
        part([x, 1.41, z], [7.39, .15, 2.22], white)
        part([x - 1, 1.99, z], [2.9, 1.06, 1.99], white)
        part([x - 1, 2.71, z], [3.13, .15, 2.18], "#57727b")
        for i in range(3):
            part([x - 1.9 + .89 * i, 2.12, z + 1.014], [.68, .54, .047], "#283749")
            part([x - 1.9 + .89 * i, 2.12, z + 1.045], [.55, .41, .013], LIGHT, emission=.83)
        part([x + .96, 4.08, z], [.16, 5.53, .16], white, "cylinder")
        part([x + .92, 5.61, z], [1.73, .079, .09], IRON)
        for side in [-1, 1]:
            self.beam([x + .96, 6.04, z], [x + 3.32 * side, 1.51, z], .038, IRON, True)
            for i in [-3, 0, 3]:
                part([x + i, .76, z + 1.13 * side], [.71, .71, .71], IRON, "torus",
                     rotation=rot(0, pi * .5), tube=.17)
        part([x + .96, 6.77, z], [.23, .26, .23], LIGHT, "sphere", emission=1.6)
        self.flush("vessel")

    @staticmethod
    def ground(x, z):
        # Both gauges stand on the flat crown of the road.
        verge = max(0, abs(x - 3.6 * sin(.044 * z)) - (19 if x > 0 else 9))
        relief = max(0, abs(z) - 15)
        bumps = 1.1 * sin(.34 * x) + cos(.23 * z) + .81 * cos(.35 * x + .24 * z)
        return (6 + (.20 + .13 * cos(.1 * z)) * verge + .11 * relief
                + .31 * max(0, verge - 21) + min(1, .084 * (verge + relief)) * bumps)

    def trees(self, centers, tag):
        # A tapered stack of irregular overlapping branch fans with snow caps.
        # Share materials and join each colour into a single mesh.
        r = self.rng
        needles = [[] for _ in range(4)]
        for x, y, z, h in centers:
            self.part([x, y + .22 * h, z], [.024 * h, .59 * h, .024 * h], TIMBER,
                      "cylinder", segments=6)
            for k in range(6):
                t = k / 6
                radius = h * (.21 - t * .143)
                a = 2.4 * k + x
                peak = xyz([x, y + (.5 + t * .62) * h, z])
                ring = []
                for j in range(14):
                    rad = r.uniform(.79, 1.19) * radius * (1 if j % 2 else .66)
                    angle = a + tau * j / 14
                    yy = y + h * (.23 + .76 * t) - rad * .62
                    ring.append(xyz([x + rad * cos(angle), yy, z + rad * sin(angle)]))
                for j in range(14):
                    p, q = ring[j], ring[(j + 1) % 14]
                    needles[(j + k) % 2].extend([peak, q, p])
                    if j % 2 and k >= 1:
                        def cap(v):
                            return xyz([peak[0] + .83 * (v[0] - peak[0]),
                                        peak[1] + .83 * (v[1] - peak[1]) + .024 * h,
                                        peak[2] + .83 * (v[2] - peak[2])])
                        needles[2 + (k >= 4)].extend(
                            [[x, peak[1] + .027 * h, z], cap(q), cap(p)])
        for points, color in zip(needles, ["#1e3936", "#355144", "#91b1b0", "#c5d4dc"]):
            self.mesh(points, color)
        self.flush(tag)

    def mountain(self):
        r = self.rng
        for row in range(5):
            trees = []
            for i in range(21):
                x = r.uniform(-53, -12) if i % 2 else r.uniform(22, 51)
                z = r.uniform(-72, 12)
                trees.append((x, self.ground(x, z) - .5, z, r.uniform(6, 16)))
            self.trees(trees, "pine" + str(row) + "-")
        self.trees([(10, 7, -30, 15), (-8.8, 6, -15, 12), (-8, 6, -30, 9.5),
                    (7, 6, -12, 9), (-12, 6, 6, 14), (18, 6, 9, 11)], "passFirs")
        stones = []
        for _ in range(72):
            z = r.uniform(-73, 11)
            x = r.choice([-1, 1]) * r.uniform(8, 29)
            if x > 0 and abs(z) < 8:
                continue
            h = r.uniform(.55, 4.3)
            stones.append([x, self.ground(x, z) - h * .42, z, h * 1.3, h, 1.27 * h])
        self.boulders("drifts", stones, snow=True)
        self.shelter(6)
        # Weathered fence and lamps recede into the pass.
        for side in [-1, 1]:
            prev = []
            for i in range(21):
                z = 12 - i * 3.8
                x = side * 5.48 + 1.52 * sin(z * .12)
                y = self.ground(x, z)
                if side == 1 and -6 <= z <= 6:
                    prev = []
                    continue
                post = [x, y + .64, z]
                self.part(post, [.29, 1.74, .29], TIMBER)
                self.part([x, y + 1.49, z], [.36, .16, .36], "#e1e9e8")
                if prev:
                    for off in [-.18, .45]:
                        self.beam([x, y + .64 + off, z], [prev[0], prev[1] + off, prev[2]],
                                  .136, "#6d4125")
                prev = post
                if i in [1, 5, 10, 16] and side < 0:
                    self.part([x, y + 1.93, z], [.22, 2.15, .22], TIMBER)
                    self.glow([x, y + 3.22, z], .51, .7)
                    self.light("waypoint" + str(i), [x + .34, y + 3, z], 225)
        self.flush("crownFence")
        # An alpine waystation at the bend.
        for index, (x, z) in enumerate([(-7, -25), (8, -41)]):
            y = self.ground(x, z)
            self.part([x, y + 1.7, z], [6.9, 5.7, 5.9], "#8c432e")
            for side in [-1, 1]:
                self.part([x, y + 5.01, z + side * 1.72], [7.91, .48, 4.1], "#d8e2e7",
                          rotation=rot(0, side * .48))
            for i in range(3):
                for j in range(2):
                    p = [x + (i - 1) * 2.13, y + .93 + 1.86 * j, z + 2.99]
                    self.part(p, [1.07, 1.38, .16], IRON)
                    self.part([p[0], p[1], p[2] + .1], [.92, 1.2, .1], LIGHT, emission=1.7)
            self.part([x + 1.85, y + 5.4, z], [.84, 3.26, .84], "#5b403a")
            self.part([x + 1.85, y + 7.01, z], [1.07, .2, 1.07], IRON)
            self.part([x, y + 4.14, z + 3.02], [7.15, .25, .14], TIMBER)
            self.light("waystation" + str(index), [x, y + 3.2, z + 3.38], 340)
        self.flush("waystationWindow")

    def settings(self):
        alpine = self.place == "mountain"
        atmosphere = dict(sight=True,
            optics=dict(aerosolDepth=.17 if alpine else .105, moonLux=.25, nightGain=17000),
            volumes=[dict(id="distant", kind="mist", center=[-4, 13 if alpine else 3, -70],
                radii=[126, 15 if alpine else 11, 34], density=.026 if alpine else .012,
                seed=62, scale=9, erosion=.52, velocity=[.23, 0, -.06])])
        env = dict(sun=[-.45, .61, .36] if alpine else [-.87, .43, .05],
                   sunStrength=3 if alpine else 3.76, wind=.41, vegetation=0,
                   fog=.76 if alpine else .53, clouds=.24 if alpine else .16,
                   exposure=.82 if alpine else .98, atmosphere=atmosphere)
        if alpine:
            heights = [min(8000, round(self.ground(x, z) * 100))
                       for z in range(-120, 121, 2) for x in range(-120, 121, 2)]
            terrain = dict(form="flat", water="dry", turf="#c8d9e0",
                beach="#d1dadb", trail="#82694d",
                field=dict(origin=[-120, -120], rows=121, columns=121, spacing=2, cm=heights),
                paths=[dict(width=7.3, points=[[1, 77], [-4, 50], [3, 29], [0, 8],
                    [0, -8], [-1, -23], [3, -34], [2, -53], [-7, -88]])])
        else:
            terrain = dict(form="void", water="dry", waterColor="#205666",
                hydrology=dict(bodies=[dict(id="sound", kind="ocean", height=0, waves=[
                    dict(direction=[1, .35], amplitude=.091, wavelength=5.2, speed=1.35),
                    dict(direction=[.125, -1], amplitude=.033, wavelength=2.4, speed=1.04),
                    dict(direction=[-.41, .7], amplitude=.024, wavelength=1.03, speed=.95)])]))
        return env, terrain


def scene(script, place="harbour", *, audio=None):
    stage = Location(place)
    env, terrain = stage.settings()
    stage.peaks()
    if place == "harbour":
        stage.harbour()
    else:
        stage.mountain()
    title = "Breakwater" if place == "harbour" else "Pine Pass"
    controls = dict(move=False, look=False, actions=[
        dict(id="camera", key="KeyC", label="Change view", button=0),
        dict(id="fly", key="KeyF", label="Cloud flight", button=1),
        dict(id="shade", key="KeyL", label="Reduce flash", button=2)])
    play = dict(sdk={"version": 1}, controls=controls, ui=dict(title=title, start="Watch the sky",
        eyebrow="Weather log   /   " + ("North coast" if place == "harbour" else "Alpine road"),
        accent="#efbc75", style="precision",
        tips="C changes the view. F flies through the clouds. L reduces lightning flashes."),
        state=dict(view=0, flight=0, dimmed=False, storm={}))
    if audio:
        play["audio"] = dict(graphs=dict(thunder=audio))
    eye, target, fov = SEATS[place]
    return [
        dict(op="game.set", field="name", value=title),
        dict(op="game.set", field="rules", value="game"),
        dict(op="game.set", field="environment", value=env),
        dict(op="game.set", field="play", value=play),
        dict(op="terrain.configure", value=terrain),
        dict(op="script.set", id="game", source=script),
        dict(op="set", entity="camera", component="Transform", field="translation", value=eye),
        dict(op="set", entity="camera", component="Camera", field="target", value=target),
        dict(op="set", entity="camera", component="Camera", field="fov", value=fov),
        dict(op="route.set", id="watch", route=dict(ticks=1207, seat=0,
            commands=[], expect={"state/view": 0})),
    ] + stage.ops
