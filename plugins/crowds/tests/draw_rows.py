"""Inspect committed draw occupancy without an editor, including a previously full audience."""
from common import project, request, run, results
from struct import iter_unpack
import json


def stream(n):
    return request(1, "stream", count=n, columns=min(n, 50), direction=[1,0,0], origin=[0,0,0])


def audience(t, count):
    return request(t, "audience", count=count, origin=[0,2,-10])


def test(p, n, sizes):
    commands = [stream(n)] if n else []
    commands.extend(audience(t + 1, count) for t, count in enumerate(sizes))
    tick = max(1, len(sizes))
    last = sizes[-1] if sizes else 0
    report = run(p, tick, commands)
    assert all(row["accepted"] for row in results(report))
    channels = report["channels"]
    current = channels.get("drawRows", {})
    used = current.get("used", 0)
    assert used == 4 * ((n + last + 3) // 4)
    if n + last:
        assert channels["district"]["used"] == (48 + n) * 16
        assert current["tick"] == tick
        # The public preview can expose only an initial part of a large buffer.
        preview = bytes(current["preview"])
        assert len(preview) <= used and len(preview) % 4 == 0
        assert all(value == i for i, (value,) in enumerate(iter_unpack("<I", preview)))
    elif any(sizes):
        assert current["used"] == channels["district"]["used"] == 0
    return dict(logical=n, audience=sizes, uploadedBytes=used, expectedInstances=used,
                expectedTail=used - n - last, fuel=report["fuel"])


def verify(p):
    return [test(p, n, sizes) for n, sizes in [
        (0, []), (0, [1]), (0, [3]), (0, [4]), (0, [5]),
        (0, [10000, 4, 1, 0]), (0, [10000, 0, 0, 11]),
        (1, []), (7, [5, 3]), (8, [10, 0]), (1000, []),
        (4999, [9998]), (5000, [10000])
    ]]


if __name__ == "__main__":
    with project() as p:
        print(json.dumps(verify(p), indent=2))
