"""Generate evidence from the installed package. Resume a partial run by passing the same folder."""
from lab import *
from showcase import ROUTES
from inspect_fields import viewer
import argparse,subprocess
from score import full

def verify(folder,scenes,stage):
    def python(name,*args):
        subprocess.run([sys.executable,'-B',HERE/(name+'.py'),*args],check=True)
    def renderer(name,dest,**env):
        subprocess.run([SDK/'scripts/with-env','node',HERE/(name+'.mjs'),dest],env=dict(os.environ,**env),check=True,timeout=720)
    folder.mkdir(parents=True,exist_ok=True)
    stamp=folder/'version.json'
    current=release()
    if stamp.exists()and read(stamp)!=current:
        raise SystemExit('Evidence belongs to another solver. Choose a fresh output directory.')
    save(stamp,current)
    if stage in ('native','all'):
        if not (folder/'checks.json').exists():python('check',folder/'checks.json')
        if not (folder/'handoff.json').exists():python('handoff',folder/'handoff.json')
        for key in scenes:
            dest=folder/key
            if not (dest/'parity.json').exists():
                python('showcase',dest,key)
            cached=dest/'state/transfer-cache/player.bin'
            if cached.is_file():os.environ['FLUID_PLAYER_CACHE']=str(cached)
            if not (dest/'playback.json').exists():python('cache',dest)
            viewer(dest)
        if not (folder/'removed/author.json').exists():python('remove',folder/'removed')
    if stage in ('browser','all'):
        for key in scenes:
            dest=folder/key
            if not(dest/'compact/frames.json').exists():python('showcase',dest,key,'--browser','--existing')
            if not(dest/'player/proof.json').exists():renderer('player',dest,REPORT=str(dest),FRAMES=str(dest/'player'))
            if key=='fountain'and not (dest/'recovery.json').exists():renderer('recover',dest)
            if key=='vortex':
                if not(dest/'volume.json').exists():renderer('flipbook',dest)
                if not(dest/'cinema.json').exists():python('cinema',dest)
        if not(folder/'removed/after.json').exists():python('remove',folder/'removed','--existing','--browser')
        if set(scenes)==set(ROUTES):full(folder)

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('folder',type=Path)
    p.add_argument('--scene',action='append',choices=sorted(ROUTES))
    p.add_argument('--stage',choices=['native','browser','all'],default='all')
    args=p.parse_args()
    verify(args.folder.resolve(),args.scene or list(ROUTES),args.stage)
