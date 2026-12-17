"""Exercise a full ordered strip pool, independent instances and a discontinuity."""
from adaptive import observe
from project import Project
import sys


def trial(p):
    ticks=(7,10,14,15,16,35,36,37,42,43,52,60,135,136)
    history=observe(p,"knots",ticks)
    state={r["tick"]:r for r in history}
    for row in history:
        print(row,flush=True)
        assert row["requested"]==row["dropped"]+row["admitted"]
        assert row["live"]<=2048 and row["recycled"]==0
    assert state[7]["live"]==state[10]["live"]==384
    assert state[14]["live"]==state[15]["live"]
    assert state[16]["live"]==state[15]["live"]+64
    assert state[37]["live"]==1984 and state[42]["live"]==2048
    assert state[42]["dropped"]==256 and state[43]["live"]==1056
    assert state[52]["live"]>state[43]["live"]
    assert state[135]["live"]==0


if __name__=="__main__":
    trial(Project(*sys.argv[1:3]))
