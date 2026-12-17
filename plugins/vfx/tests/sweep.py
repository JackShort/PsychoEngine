"""Prove a private preview with no persistent controller or launch changes."""
from project import *

def run(p,profile="standard",capacity=384):
    c=p.client
    src=(PLUGIN/"examples/sweep.psy").read_text()
    current=c("plugin.documents")["rows"]
    settings=dict(profile=profile,changes=[dict(path="emitters/spray/capacity",value=capacity)])
    try:
        answer=c("script.run",source=src,input={"settings":settings},requestKey=key())
        result=write(p.out/f"private-{profile}-{capacity}.json",answer["result"])
    finally:
        c("render.close")
    assert c("session.attach")["revision"]==p.rev==result["revision"]
    assert c("plugin.documents")["rows"]==current
    assert result["candidate"]["committed"] is False
    tiles=result["tiles"]
    assert len(tiles)==18
    for row in tiles:
        check=row["checks"][0]
        assert check["frame"]==row["frame"] and check["tick"]==row["tick"]==check["words"][0]
        assert row["sha256"] and row["label"]
    assert tiles[0]["checks"][0]["words"][2]==10
    assert tiles[9]["checks"][0]["words"][2]==40
    assert tiles[-3]["checks"][0]["words"][20]==min(288,capacity)
    print("Private WebGPU check passed",result["profile"],result["previews"],flush=True)

if __name__=="__main__":
    p=Project(sys.argv[1],sys.argv[2])
    run(p,*sys.argv[3:4],capacity=int(sys.argv[4]) if len(sys.argv)>4 else 384)
