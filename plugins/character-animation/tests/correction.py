"""Exercise a documented local replica perturbation and authoritative repair."""
from api import *

def check(p,name='voyage',key='pilot',limit=36):
    stage=json.loads((p.temp/(name+'.json')).read_text())
    case='correction-'+str(time.time_ns())
    client='projection'
    room=p.call('network.open',build=stage['build'],snapshotTicks=2,lagTicks=30,requestKey=case)
    network=room['network']
    def command(operation,**args):
        return p.call('network.'+operation,network=network,requestKey=case+'/'+operation,**args)
    try:
        command('join',client=client,seat=0,handshake=room['handshake'])
        command('inject',client=client,tick=18,entity=key,field='translation.x',add=.125)
        fixed=command('advance',ticks=limit,settle=True)
        audit=p.call('network.compare',network=network)
        primary=p.call('network.recording',network=network)
        peer=p.call('network.recording',network=network,client=client)
        assert fixed['converged'] and audit['mismatches']==1 and audit['first']['tick']==18
        assert primary['recording']['integrity']==peer['recording']['integrity']
        assert primary['eventHash']==peer['eventHash']
        data=dict(first=audit['first'],converged=fixed['converged'],tick=fixed['confirmedTick'],
                  eventHash=peer['eventHash'],integrity=peer['recording']['integrity'],
                  serverDigest=fixed['server']['digest'])
        print('corrected',data)
        save(p,'correction-'+name,data)
        return data
    finally:command('close')

if __name__=='__main__':check(reopen())

