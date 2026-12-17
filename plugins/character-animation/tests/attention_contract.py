"""Bounded schedule contracts on the public simulation probe."""
from api import *
def audit(p):
    def member(i):
        name=f'g{i:03}'
        slot=dict(style='g000',cadence=1+i%12,capture=bool(i%4==0))
        return actor(name,[10.+i,0.,0.],AttentionMember=slot)
    people=[member(i)for i in range(256)]
    people[0]['components'].update(AttentionStyle={},AttentionPlan=dict(radius=.5,fade=2,interval=4))
    samples=(0,1,13,127,200,255)
    calls=[method(5,'gazeState',actor=people[i]['id'])for i in samples]
    result1=run(p,people,5,calls)
    result2=run(p,people,5,calls)
    assert result1['entities']==result2['entities'] and result1['methods']==result2['methods']
    plan=result(result1,'g000','AttentionPlan')
    assert plan['population']==256 and plan['eligible']==plan['watchers']==0 and plan['epoch']==2
    assert not any(plan['active'])
    for i,item in zip(samples,result1['methods']):
        row=item['result']
        assert row['found'] and row['shared'] and row['style']=='g000'
        assert row['cadence']==1+i%12 and row['capture']==(i%4==0)
        assert row['sourceTick']==row['observedTick']==row['sampleTick']==0
    invalid=[
        ([member(0)],79),
        ([people[0],actor('mixed',[20,0,0],Attention={})],79),
        ([actor('bad',AttentionMember={},AttentionPlan={})],81),
        ([actor('bad',AttentionMember=dict(style='bad'),AttentionPlan={})],81)]
    for entities,code in invalid:
        p.call('plugin.run',id=build.NAME,case=dict(entities=entities,ticks=1),reject='status '+str(code))
        assert p.call('session.attach')['revision']==p.rev
    receipt=dict(roster=plan['population'],rankings=plan['epoch'],queries=len(samples),repeated=True,rejected=[c for _,c in invalid])
    save(p,'shared-checks',receipt)
    print(receipt)
    return receipt
if __name__=='__main__':audit(session())
