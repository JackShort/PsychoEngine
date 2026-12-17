"""Compare both acoustic estimators on generated landmark sets and edge cases."""
from pathlib import Path
import argparse,json
from collections import Counter
from api import ROOT
from author.speech import VERSION,TRIAL,analyze
from author.articulation import articulation

def summarize(group):
    result={}
    for name in (VERSION,TRIAL):
        scores=[item['processors'][name] for item in group.values()]
        details=[row for score in scores for row in score['landmarks']]
        closures=[row for row in details if row['kind']=='closure']
        total=lambda field:sum(score['categories'][field]['count'] for score in scores)
        isolated=sum(score['isolated'] for score in scores)
        movement=max(row['peakStep'] for score in scores for row in score['motion'].values())
        timing=[r for score in scores for r in score['transitions'] if r['isolated']]
        intervals=[r['riseSeconds']+r['fallSeconds'] for r in timing]
        def category(kind,field):return sum(score['categories'][kind][field] for score in scores)
        result[name]=dict(trials=len(scores),closures=len(closures),strong=sum(c['strong'] for c in closures),
            isolated=isolated,vowels=total('vowel'),vowelLeak=category('vowel','overLeak'),
            otherStrong=category('other','strong'),pauseStrong=category('pause','strong'),pauses=total('pause'),
            peakStep=movement,missedByLabel=dict(Counter(row['label'] for row in closures if not row['strong'])),
            meanOverHalfSeconds=sum(intervals)/len(intervals) if intervals else None)
    return result

def edge_cases():
    blank=[[0.]*8]*60
    for frequency in (10,24,30,60,120):
        assert all(not any(mouth) and not any(gesture) for mouth,gesture,_,_ in analyze(blank,frequency,processor=TRIAL))
    neutral=[[0.]*4]*20
    bad=[(neutral,60,[]),(neutral,60,[{'time':1.,'kind':'pause'}]),
         (neutral,60,[{'time':0.,'kind':'vowel'},{'time':0.,'kind':'closure'}]),
         (neutral,0,[{'time':0.,'kind':'vowel'}]),([[.2,.1,.1,float('nan')]]*2,60,[{'time':0.,'kind':'other'}])]
    for case in bad:
        try:articulation(*case)
        except ValueError:continue
        raise AssertionError('Malformed stream was accepted')

def check(dev,held):
    edge_cases()
    inputs=[json.loads(path.read_text()) for path in [dev/'transitions.json',held/'heldout.json']]
    hashes=[d['audioSha256'] for cohort in inputs for d in cohort.values()]
    assert len(hashes)==len(set(hashes))==5
    results={label:summarize(cohort) for label,cohort in zip(('development','heldOut'),inputs)}
    for label,d in results.items():
        base,trial=d[VERSION],d[TRIAL]
        assert trial['closures']==(24 if label=='heldOut' else 33)
        assert trial['isolated']>base['isolated']
        assert not trial['vowelLeak'] and not trial['pauseStrong'] and not trial['otherStrong']
        assert trial['peakStep']<.4 and trial['peakStep']<base['peakStep']
    return results

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('development',type=Path)
    parser.add_argument('heldOut',type=Path)
    args=parser.parse_args()
    print(json.dumps(check(args.development,args.heldOut),indent=2))
