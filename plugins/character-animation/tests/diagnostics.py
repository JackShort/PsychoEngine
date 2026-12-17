"""Deliberate, isolated defects against both static and moving controls."""
from api import *
from author.animation import validate,contacts
from ensemble import endpoint
from copy import deepcopy
from math import sin,cos,tau

def control(moving):
    frames=[]
    for t in range(61):
        a=t/60*tau
        p=[.4*sin(a) if moving else 0,0.,.24*(1-cos(a)) if moving else 0]
        r=.46*sin(a) if moving else 0
        deck=dict(translation=p,rotation=[0,sin(r*.5),0,cos(r*.5)])
        points={joint:endpoint(deck,value) for joint,value in {
                 'hip':[0,1+.03*sin(a),0],'wrist':[.4,1.62,.13*cos(a)],'foot':[.17,0,.15]}.items()}
        frames.append(dict(tick=t,root=p,desired=list(p),rotation=deck['rotation'],points=points,
                           contacts={'foot':'deck'},supports=dict(deck=deck)))
    return frames

def cases():
    for key in ('clean','moving','loop-seam','joint-spike','planted-slide','root-drift',
                'incomplete-coverage','marker','penetration'):
        frames=control(key!='clean')
        markers={'hit':12}
        if key=='loop-seam':frames[-1]['points']['wrist'][0]+=.041
        if key=='joint-spike':frames[19]['points']['wrist'][1]+=.36
        if key=='planted-slide':
            for frame in frames[28:33]:frame['points']['foot'][2]+=.042
        if key=='root-drift':
            for frame in frames[42:48]:frame['desired'][0]+=.044
        if key=='incomplete-coverage':
            for frame in frames[25:29]:del frame['points']['wrist']
        if key=='marker':markers['hit']=20
        if key=='penetration':
            for frame in frames[31:37]:frame['points']['foot'][1]-=.017
        yield key,frames,markers

def qualify(p):
    reports={}
    for label,frames,markers in cases():
        report=validate('captain',label,frames,loop=True,required=['hip','wrist','foot'],
                      expected={'hit':12},markers=markers)
        failures=[f['check'] for f in report['defects']]
        assert failures==([] if label in ('clean','moving') else [label]),(label,report)
        reports[label]=report
    save(p,'diagnostics',reports)
    print('diagnostics',len(reports)-2,'defects and two controls')
    return reports
if __name__=='__main__':qualify(session())

