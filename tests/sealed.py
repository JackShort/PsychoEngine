"""Exercise the native tools against the actual published bytecode of a saved film."""
import argparse, json, sys, uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

def check(c,plan):
    key=lambda: str(uuid.uuid4())
    rec=plan['recording']
    build=plan['build']
    args=dict(build=build,recording=rec)
    live=c('run.start',**args,requestKey=key())
    assert live['simulation']==rec['simulation'] and live['tick']==rec['ticks']
    rid=live['run']
    try:
        assert c('run.inspect',run=rid)['digest']==live['digest']==rec['digest']
        assert c('run.recording',run=rid)['recording']==rec
        if rec['ticks']>0:
            rewind=c('run.seek',run=rid,expectedTick=rec['ticks'],tick=0,requestKey=key())
            result=c('run.step',run=rid,expectedTick=rewind['tick'],ticks=rec['ticks'],requestKey=key())
            assert result['digest']==rec['digest']
        route=c('route.play',route=dict(recording=rec),build=build,requestKey=key())
        proof=c('artifact.read',id=route['evidence'])
        assert proof['data']['recording']==rec
        assert route['verdict']=='pass'
        print(json.dumps(dict(build=build,simulation=live['simulation'],ticks=live['tick'],digest=live['digest'],route=route['verdict'])))
    finally:
        c('run.stop',run=rid,expectedTick=c('run.inspect',run=rid)['tick'],requestKey=key())

if __name__=='__main__':
    p=argparse.ArgumentParser()
    p.add_argument('--session',required=True)
    p.add_argument('--plan',type=Path,required=True)
    p.add_argument('--engine',type=Path,default=root/'target/release/engine')
    args=p.parse_args()
    c=Client(args.engine)
    c.session=args.session
    check(c,json.loads(args.plan.read_text()))
