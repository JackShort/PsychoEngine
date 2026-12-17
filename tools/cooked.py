"""Read a single immutable cooked asset via the public models.mesh operation.

The reader takes the project client's call method. It never opens a project
directory, reads the cooker cache, or substitutes an unpinned newer revision.
"""
from dataclasses import dataclass, field
import json
from typing import Callable, Optional


class SnapshotError(ValueError):
    def __init__(self, issue, table, **details):
        self.diagnostic = dict(issue=issue, table=table, **details)
        super().__init__(f"models.mesh {table}: {issue} ({details})")


TABLES = ("pieces", "nodes", "joints", "vertices", "triangles", "targets", "morphs")
IDENTITY = ("version", "revision", "asset", "assetKey", "digest", "meshId", "rigId", "pin")


@dataclass
class Cooked:
    call: Callable
    id: str
    revision: Optional[str] = None
    page_size: int = 1024
    identity: dict = field(init=False, default_factory=dict)
    requests: int = field(init=False, default=0)
    streams: dict = field(init=False, default_factory=dict)
    summary: dict = field(init=False, default_factory=dict)

    def __post_init__(self):
        if not isinstance(self.id, str) or not self.id:
            raise ValueError("An asset id is required")
        if type(self.page_size) is not int or not 1 <= self.page_size <= 4096:
            raise ValueError("Page size must be between 1 and 4,096")

    def _accept(self, table, response):
        missing = [k for k in IDENTITY if k not in response]
        if missing or response["version"] != 1:
            raise SnapshotError("unsupported response", table, missing=missing)
        identity = {key: response[key] for key in IDENTITY}
        if identity["asset"] != self.id:
            raise SnapshotError("unexpected asset",table,requested=self.id,got=identity["asset"])
        if self.revision is not None and self.revision != identity["revision"]:
            raise SnapshotError("revision changed", table)
        if self.identity != {} and self.identity != identity:
            changes = [key for key in identity if identity[key] != self.identity[key]]
            raise SnapshotError("asset changed", table, fields=changes)
        if not identity["pin"] or not identity["revision"]:
            raise SnapshotError("missing pin", table)
        self.identity = identity
        self.revision = identity["revision"]
        self.summary = response["summary"]

    def pages(self, table, *, lod="fine", piece=None, max_rows=None):
        """Iterate verified pages. Stop before allocating data past the caller's budget."""
        if table not in TABLES or lod not in ("fine", "coarse"):
            raise ValueError("Unknown cooked table or detail level")
        if piece is not None and (type(piece) is not int or piece < 0):
            raise ValueError("A piece must be a nonnegative integer")
        args = dict(id=self.id, lod=lod, table=table, limit=self.page_size)
        if piece is not None:
            args["piece"] = piece
        start, total, cursors = 0, None, set()
        while True:
            if self.revision is not None:
                args["revision"] = self.revision
            if self.identity:
                args["pin"] = self.identity["pin"]
            self.requests += 1
            page = self.call("models.mesh", **args)
            self._accept(table, page)
            if total is None:
                total = page["total"]
                if type(total) is not int or total < 0:
                    raise SnapshotError("invalid size", table, total=total)
                if max_rows is not None and total > max_rows:
                    raise SnapshotError("budget", table, requested=total, allowed=max_rows)
                self.streams[(lod, piece, table)] = page.get("stream")
                summary = page["summary"]
            elif self.streams[(lod, piece, table)] != page.get("stream") or summary != page["summary"]:
                raise SnapshotError("stream changed",table,offset=start)
            if total != page["total"] or start != page["start"]:
                raise SnapshotError("discontinuous page", table, offset=start)
            rows = page.get("rows")
            if not isinstance(rows, list) or len(rows) > self.page_size:
                raise SnapshotError("invalid rows", table, offset=start)
            stop = start + len(rows)
            if stop > total or (stop < total) != page["truncated"]:
                raise SnapshotError("invalid truncation", table, offset=start)
            if stop < total:
                cursor = page.get("cursor")
                token = json.dumps(cursor, sort_keys=True)
                if cursor is None or token in cursors or start == stop:
                    raise SnapshotError("stalled cursor", table, offset=start)
                args["cursor"] = cursor
                cursors.add(token)
            yield rows
            if stop == total:
                return
            start = stop

    def rows(self, table, **options):
        return [row for page in self.pages(table, **options) for row in page]

    def receipt(self):
        if not self.identity:
            raise SnapshotError("no pages read", "none")
        return dict(**self.identity, requests=self.requests, summary=self.summary,
                    streams=[dict(lod=lod, piece=k, table=table, stream=stream)
                             for (lod, k, table), stream in self.streams.items()])
