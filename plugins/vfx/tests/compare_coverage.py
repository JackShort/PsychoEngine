"""Compare matched color and coverage at fixed cameras, profile and tick."""
from pathlib import Path
import json,hashlib,shutil,argparse

def report(before,after,output):
    data={}
    for profile in ('standard','compact'):
        rows=[]
        name=profile+'-sprite-waterfall'
        b,a=[json.loads((f/(name+'.json')).read_bytes()) for f in (before,after)]
        assert b['effect']==a['effect'] and b['profile']==a['profile']
        assert len(b['tiles'])==len(a['tiles'])==8
        for i,(x,y) in enumerate(zip(b['tiles'],a['tiles'])):
            assert x['label']==y['label'] and x['tick']==y['tick'] and x['sha256']==y['sha256']
            o,p=x['coverage'],y['coverage']
            assert o['size']==p['size'] and o['positiveWeight']==p['positiveWeight']==p['depthPassed']
            for folder,row in [(before,x),(after,y)]:
                for kind,item in [('color',row),('hits',row['coverage'])]:
                    f=folder/f'{name}-{i}-{kind}.png'
                    assert hashlib.sha256(f.read_bytes()).hexdigest()==item['sha256']
            rows.append(dict(label=x['label'],tick=x['tick'],color=x['sha256'],
                old=o['depthPassed'],new=p['depthPassed']))
            if profile=='standard' and i==6:
                for src,fn in [(before,'before'),(after,'after')]:
                    shutil.copyfile(src/(name+'-6-hits.png'),output/(fn+'.png'))
                shutil.copyfile(after/(name+'-6-color.png'),output/'falls.png')
        totals=[sum(c[k]['fragments'] for c in rows) for k in ('old','new')]
        assert totals[1]<totals[0]
        print(profile,totals)
        data[profile]=dict(before=b['build'],after=a['build'],effect=b['effect'],images=rows,totals=totals)
    (output/'waterfall.json').write_text(json.dumps(data,indent=2)+'\n')

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for k in ('before','after','output'):p.add_argument(k,type=Path)
    a=p.parse_args()
    a.output.mkdir(exist_ok=True,parents=True)
    report(a.before,a.after,a.output)
