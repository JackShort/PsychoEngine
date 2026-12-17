"""Check scene lighting, foreground depth and moving surface contacts."""
from project import *
import shutil
def preview(p,tag,quality="standard"):
    c=p.client
    path=p.out/tag
    build=json.loads((path/"build.json").read_bytes())["build"]
    ref=[dict(id="source",document="glen")]
    watch=p.cook("inspect",dict(particles=1),ref)["report"]["query"]
    cameras=[
       ([1.4,1.41,7.34],[-.22,1.46,.4],43),
       ([-2.4,.42,5.54],[.08,1.76,.11],44),
       ([1.12,.39,3.48],[-.5,.97,.25],51),
       ([-.9,1.84,8.25],[.4,2.43,.02],45)
    ]
    frames=[dict(label="Bank "+str(i+1),tick=183,camera=dict(eye=eye,target=aim,fov=fov))
            for i,(eye,aim,fov) in enumerate(cameras)]
    try:
        sheet=c("render.sweep",build=build,profile=quality,series=[dict(samples=frames)],
            gpuRanges=[dict(plugin="vfx",resource="counters",offset=0,bytes=384)],
            extensionQueries=watch["extensionQueries"],resolution=[960,540],warmup=6,jitter=True,columns=2,requestKey=key())
        write(path/(quality+".json"),sheet)
        shutil.copyfile(sheet["previews"][0],path/(quality+".png"))
        reports=[]
        for tile in sheet["tiles"]:
            row=p.cook("profile",dict(observation={**tile,"build":build},requestedTick=183),ref)
            data=row["report"]["diagnostics"]
            reports.append(data)
            assert data["observed"]["emitters"]["drops"]["firstContacts"]>0
            assert data["counters"]["total"]["live"]>0
        write(path/(quality+"-profile.json"),reports)
        print("Rendered",sheet["previews"][0],build,flush=True)
    finally:c("render.close")
if __name__=="__main__":
    preview(Project(sys.argv[1],sys.argv[2]),*sys.argv[3:])
