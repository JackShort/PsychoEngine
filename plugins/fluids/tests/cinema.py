"""Matched offline exposure centres at 24 and 60 fps on one exported take."""
from lab import *
import math,base64,argparse
class Project(guestbuild.Project):
    def __init__(self,folder,a):
        self.temp=folder
        self.binary=guestbuild.cli()
        self.env=dict(os.environ,ENGINE_STATE=str(folder/'state'))
        self.env.pop('ENGINE_SOCKET',None)
        self.session=a['session']
    def image(self,name,item):
        if isinstance(item,str):item=self.call('artifact.read',id=item,offset=0,bytes=12)
        data=bytearray()
        while len(data)<item['bytes']:
            result=self.call('artifact.read',id=item['id'],offset=len(data),bytes=262144)
            chunk=base64.b64decode(result['data'])
            if not chunk:raise IOError('Incomplete preview')
            data.extend(chunk)
        assert data.startswith(b'\x89PNG')and len(data)==item['bytes']
        (self.temp/(name+'.png')).write_bytes(data)
        return guestbuild.sha(data)

def compare(folder):
    a=read(folder/'author.json')
    take=read(folder/'recording.json')
    p=Project(folder,a)
    output={}
    # At a common 4/3 playback rate the 24 fps exposure at 1+6q and
    # the 60 fps exposure at 1+15q read the exact same take pose when
    # the second shot starts three ticks later. Both sample 5+20q.
    q=[2,5,6,9]
    ticks=[5+20*k for k in q]
    for fps in (24,60):
        frames=[1+(6 if fps==24 else 15)*k for k in q]
        shot=dict(id='orbit',range=[0,frames[-1]+1],speed=4/3,startTick=0 if fps==24 else 3,camera='game')
        source=dict(version=1,title='Turning tide',sensorMm=36,fps=[fps,1],aspect=[16,9],shutter=120,shots=[shot])
        opts=dict(build=a['build'],recording=take,sequence=source,frames=frames,width=832,height=468)
        rows=p.call('sequence.sample',**opts)
        centers=[r['views'][0]['camera']['takeTick']for r in rows['rows']]
        assert all(abs(x-y)<.0001 for x,y in zip(centers,ticks)),centers
        key='cinema'+str(fps)
        preview=p.call('film.preview',requestKey=key+"render",**opts,temporal=2,spatial=2,samplingSeed=41,
                 contactSheet=dict(columns=2,width=416,labels=['frame','timecode']))
        image=p.image(key,preview['artifact'])
        audit=p.call('film.replay',plan=preview['plan'],limit=0)
        assert audit['valid']and audit['compared']==take['ticks']+1
        assert audit['stateHash']==preview['stateHash']==rows['stateHash']
        output[str(fps)]=dict(camera=source,samplingSeed=41,frames=frames,centers=centers,temporal=2,spatial=2,sha256=image,
            plan=preview['plan'],replayed=audit['compared'],stateHash=audit['stateHash'])
        print(fps,preview['plan'],centers,audit['compared'],flush=True)
    assert output['24']['stateHash']==output['60']['stateHash']
    save(folder/'cinema.json',output)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('folder',type=Path)
    compare(parser.parse_args().folder.resolve())
