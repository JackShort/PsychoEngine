"""Static GPU inputs for isolated and combined renderer checks."""
import hashlib
import math
import random
import struct


def book():
    # Two padded, straight-alpha tiles with visibly different colors.
    rgba = bytearray()
    for y in range(16):
        for x in range(32):
            inside = abs(x % 16 - 7.5) + abs(y - 7.5) <= 6
            rgba.extend(((248, 32, 3) if x < 16 else (4, 164, 232)) + (255 if inside else 0,))
    return dict(columns=2, rows=1, tileWidth=16, tileHeight=16, padding=2, frames=2,
                fps=0, colorSpace="srgb", interpolate=True, loop=False,
                sourceDigest=hashlib.sha256(rgba).hexdigest(), rgba=bytes(rgba))


def portal():
    names = ["portal", "sprites", "meshes", "ribbons", "lights", "decal",
             "distortion", "palette", "diagnose", "blank"]
    rooms = {name: (i-4) * 7 for i, name in enumerate(names)}
    groups = []
    def push(room, emitter, mask, pos, tint, width, stretch=1., velocity=(0.,0.,0.),
             phase=.41, instance=0, angle=0.):
        x,y,z = pos
        row = [rooms[room]+x, y, z, phase, *velocity, 1., *tint, width, stretch]
        flags = mask | (emitter << 16) | (instance << 24)
        birth = (1 << 23) | (int(abs(x + y*5 + z*7 + emitter*3)*17e4) & 0x007fffff)
        groups.append((emitter,room,row,flags,birth,angle))
    for room in rooms:
        rng = random.Random(332)
        def mode(name):
            return room in ("portal", name)
        if mode("ribbons"):
            for j in range(97):
                for instance in (0, 1):
                    t = j / 96
                    a = t * math.tau + instance * 1.35
                    r = (1.04 if instance else 1.15) + .033 * math.sin(5*a + instance)
                    loc = (r * math.cos(a), 1.41 + r * math.sin(a), .05 * math.cos(7*a))
                    tint = ((.02, .81, 1.47, .88) if instance else (.75, .18, 1.64, .78))
                    width = .087 * (1.12 + .31 * math.sin(4 * a))
                    mask = 4 | 64 | 128 | (2048 if j == 61 and instance == 1 else 0)
                    push(room, 0, mask, loc, tint, width, instance=instance+(2 if room=="ribbons" else 0))
        if mode("sprites"):
            for j in range(171):
                a = math.tau * rng.random()
                r = rng.uniform(.79,1.24) if j < 102 else rng.uniform(.09,1.45)
                pos = (r*math.cos(a),1.41+r*math.sin(a),.04+rng.random()*.12)
                tint = (.12,.49,1.42,.28) if j < 102 else (.61,.96,1.,.83)
                vel = (-math.sin(a),math.cos(a),0.)
                width = rng.uniform(.07,.29) if j < 102 else rng.uniform(.009,.033)
                push(room,1,1|64|128|256,pos,tint,width,1.7,vel)
        if mode("meshes"):
            rng = random.Random(337)
            for j in range(34):
                a = math.tau * j / 34.
                radial = rng.uniform(.78,1.37)
                pos = (radial*math.cos(a),1.41+radial*math.sin(a),rng.uniform(.02,.19))
                tint = (.05,.7,1.6,1.) if j%3 else (1.15,.24,.87,1.)
                velocity = (-math.sin(a),math.cos(a),0.)
                push(room,2,2|128|256,pos,tint,rng.uniform(.057,.204),1.27,velocity,angle=j*1.24)
        if mode("lights"):
            for j in range(19):
                a = math.tau * j / 19.
                pos = (math.cos(a)*1.09,1.41+1.09*math.sin(a),-.53)
                tint = (.02,.48,1.41,.78) if j%3 else (.79,.04,1.1,.7)
                push(room,3,16,pos,tint,1.28)
        if mode("decal"):
            push(room,4,8|256|128,(0.,1.41,-.763),(.049,.21,.46,.8),2.12,velocity=(0.,0.,1.))
        if mode("distortion"):
            push(room,5,32,(0.,1.41,-.16),(1.,1.,1.,1.),2.82)
        if room == "palette":
            for j in range(10):
                t = (j + .5) / 10
                push(room,6,1|128|0x5000,(4.5*(t-.5),2.42,0.),(1.,1.,1.,1.),.4,phase=t)
            for j,style in enumerate((2,3,4)):
                tint = [(1.,.65,.22,.85),(.38,.77,.14,1.),(.58,.69,.8,1.)][j]
                push(room,7+j,1|128|(style<<12),((j-1)*1.6,1.19,0.),tint,1.4,1.41)
        if room == "diagnose":
            push(room,10,1|128,(0.,1.41,0.),(1.,.18,.23,0.),.86)
            push(room,10,1|128,(0.,1.41,0.),(1.,.18,.23,1.),0.)
            push(room,10,1|128,(0.,1.41,0.),(1.,.18,.23,1.),.0006)
            push(room,11,1|128|(1<<28),(-.51,1.41,0.),(.75,.08,.22,.9),.24,
                 velocity=(-12.,0.,0.))
            push(room,11,1|128,(.51,1.41,0.),(.18,.92,.72,.9),.24,velocity=(12.,0.,0.))
    rows, extra, flags = bytearray(), bytearray(), []
    for emitter,room,row,mask,birth,angle in sorted(groups,key=lambda r:r[0]):
        rows.extend(struct.pack("<14fII",*row,mask,birth))
        prev = [row[i] - row[i+4]/60. for i in range(3)]
        extra.extend(struct.pack("<4f",*prev,angle))
        flags.append(mask)
    return rows,extra,dict(rooms=rooms,flags=flags)
