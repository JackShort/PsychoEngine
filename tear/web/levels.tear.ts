// M-LEVELS: concurrent model-based test of web/levels.mjs (LevelStream + CellFeed).
// Drives real LevelStream across concurrent tick(), navigate(), prefetch/evict, fetch failures,
// prepare failures, batched step(), and cancellation, checking WASM handle lifetimes and
// stale-commit safety.
import { assert, choice, expect, host, test, type Choice } from "@anomaly/tear/mbt";
import { LevelStream } from "../../web/levels.mjs";

type Act =
  | { op: "requestTransition"; to: "a" | "b" | "c"; delay: number }
  | { op: "setWarm"; warm: "a" | "b" | "c" | null }
  | { op: "tick"; failFetch: boolean; failPrepare: boolean; cancel: boolean }
  | { op: "stepBatch"; steps: number }
  | { op: "navigate"; to: "a" | "b" | "c"; failFetch: boolean; failPrepare: boolean }
  | { op: "discard" };

interface Reply {
  op: string;
  ok: boolean;
  result?: string;
  error?: string;
}

interface Snap {
  gameLevel: string;
  rendererLevel: string;
  tick: number;
  livePreparedHandles: number;
  doubleFrees: number;
  staleCommits: number;
  liveGameCopies: number;
  hasJob: boolean;
  hasWarm: boolean;
  sawReused: boolean;
  sawRetry: boolean;
}

interface State {
  sawTransition: boolean;
  sawNavigate: boolean;
  sawPrefetchPromote: boolean;
  sawRetry: boolean;
  sawBatch: boolean;
}

class FakeGame {
  id: string;
  serial: number;
  _tick: number;
  pending: { to: string; at: number } | null;
  warm: string | null;
  last: { status: string; reason: string } | null;
  freed: boolean;
  tracker: HandleTracker;

  constructor(
    tracker: HandleTracker,
    id = "a",
    serial = 1,
    tick = 0,
    pending: { to: string; at: number } | null = null,
    warm: string | null = null,
  ) {
    this.tracker = tracker;
    this.id = id;
    this.serial = serial;
    this._tick = tick;
    this.pending = pending ? { ...pending } : null;
    this.warm = warm;
    this.last = null;
    this.freed = false;
  }

  ended() {
    return false;
  }
  tick() {
    return this._tick;
  }
  prepareLevel() {}
  levelFlags() {
    return this.pending || this.warm ? 1 : 0;
  }
  levelStatus() {
    return JSON.stringify({
      id: this.id,
      serial: this.serial,
      pending: this.pending,
      cell: this.warm ? { warm: this.warm } : null,
      last: this.last,
      cancelling: false,
    });
  }
  advance_profiled(n: number, cancel = false) {
    for (let i = 0; i < n; i++) {
      this._tick += 1;
      if (this.pending && this.pending.at === this._tick) {
        if (cancel) {
          this.last = { status: "cancelled", reason: "user" };
          this.pending = null;
        } else {
          this.id = this.pending.to;
          this.serial += 1;
          this.pending = null;
          this.last = { status: "loaded", reason: "" };
        }
      }
    }
  }
  advanceLevelsProfiled(batch: number) {
    let n = 0;
    while (n < batch) {
      if (this.pending || this.warm) break;
      this._tick += 1;
      n += 1;
    }
    return n;
  }
  navigationCopy() {
    this.tracker.liveGameCopies += 1;
    return new FakeGame(this.tracker, this.id, this.serial, this._tick, null, this.warm);
  }
  free() {
    if (this.freed) {
      this.tracker.doubleFrees += 1;
    } else {
      this.freed = true;
      this.tracker.liveGameCopies -= 1;
    }
  }
}

interface HandleTracker {
  livePrepared: Set<number>;
  committedHandles: Set<number>;
  doubleFrees: number;
  staleCommits: number;
  liveGameCopies: number;
  nextHandle: number;
  rendererLevel: string;
}

class LevelsHarness {
  stream: LevelStream;
  game: FakeGame;
  tracker: HandleTracker;
  clock: number;
  failFetch: boolean;
  failPrepare: boolean;
  plantBug: boolean;
  navigating: boolean;
  events: Array<{ phase: string; reused?: boolean }>;

  constructor(plantBug: boolean) {
    this.clock = 1000;
    this.failFetch = false;
    this.failPrepare = false;
    this.plantBug = plantBug;
    this.navigating = false;
    this.events = [];
    this.tracker = {
      livePrepared: new Set(),
      committedHandles: new Set(),
      doubleFrees: 0,
      staleCommits: 0,
      liveGameCopies: 1,
      nextHandle: 1,
      rendererLevel: "a",
    };
    this.game = new FakeGame(this.tracker);

    const files: Record<string, { bytes: number }> = {
      "scenery.json": { bytes: 1024 },
      "scenery/foundation.mesh": { bytes: 1024 },
      "levels/0000000000000000000b/scenery.json": { bytes: 1024 },
      "levels/0000000000000000000b/scenery/foundation.mesh": { bytes: 1024 },
      "levels/0000000000000000000c/scenery.json": { bytes: 1024 },
      "levels/0000000000000000000c/scenery/foundation.mesh": { bytes: 1024 },
    };
    const index = {
      version: 1,
      initial: "a",
      cancelInput: "cancel",
      scenes: {
        a: "",
        b: "levels/0000000000000000000b/",
        c: "levels/0000000000000000000c/",
      },
      cells: {
        maxBytes: 1024 * 1024,
        packages: {
          b: {
            foundation: [
              "levels/0000000000000000000b/scenery.json",
              "levels/0000000000000000000b/scenery/foundation.mesh",
            ],
            foundationBytes: 2048,
          },
          c: {
            foundation: [
              "levels/0000000000000000000c/scenery.json",
              "levels/0000000000000000000c/scenery/foundation.mesh",
            ],
            foundationBytes: 2048,
          },
        },
      },
    };

    const enc = new TextEncoder();
    this.stream = new LevelStream(index, files, {
      asset: async (key: string, _opt: boolean, signal?: AbortSignal) => {
        // Yield a microtask so concurrent rounds actually overlap!
        await Promise.resolve();
        if (signal?.aborted) throw new Error("aborted");
        if (this.failFetch) throw new Error("injected fetch failure");
        if (key.endsWith("scenery.json")) return enc.encode(JSON.stringify({ key }));
        return new Uint8Array([1, 2, 3, 4]);
      },
      send: (kind: string, data: { phase?: string; reused?: boolean }) => {
        if (kind === "level" && data?.phase) {
          this.events.push({ phase: data.phase, reused: data.reused });
        }
      },
      publish: () => {},
      now: () => {
        this.clock += 500;
        return this.clock;
      },
      timeoutMs: 10000,
    });
  }

  renderer() {
    const tracker = this.tracker;
    const self = this;
    return {
      async prepareLevel(_game: FakeGame, id: string) {
        // Yield a microtask so concurrent discard/navigate can interleave during prepare!
        await Promise.resolve();
        if (self.failPrepare) throw new Error("injected prepare failure");
        const handleId = tracker.nextHandle++;
        tracker.livePrepared.add(handleId);
        let freed = false;
        return {
          handleId,
          id,
          free() {
            if (freed) {
              tracker.doubleFrees += 1;
              return;
            }
            freed = true;
            tracker.livePrepared.delete(handleId);
          },
        };
      },
      commitLevel(_game: FakeGame, resource: { handleId: number; id: string }) {
        if (!tracker.livePrepared.has(resource.handleId)) {
          tracker.staleCommits += 1;
        }
        tracker.livePrepared.delete(resource.handleId);
        tracker.committedHandles.add(resource.handleId);
        tracker.rendererLevel = resource.id;
      },
    };
  }

  async execute(a: Act): Promise<Reply> {
    try {
      if (a.op === "requestTransition") {
        // Real game scripts only schedule a transition when none is pending yet.
        if (!this.game.pending && a.to !== this.game.id) {
          this.game.pending = { to: a.to, at: this.game._tick + a.delay };
        }
        return { op: a.op, ok: true };
      }
      if (a.op === "setWarm") {
        this.game.warm = a.warm;
        this.stream.observe(this.game, JSON.parse(this.game.levelStatus()));
        // Allow speculative fetch microtasks to run.
        await Promise.resolve();
        await Promise.resolve();
        return { op: a.op, ok: true };
      }
      if (a.op === "discard") {
        this.stream.discard();
        if (this.plantBug) {
          // Planted bug: leak a prepared handle on discard.
          this.tracker.livePrepared.add(this.tracker.nextHandle++);
        }
        return { op: a.op, ok: true };
      }
      if (a.op === "stepBatch") {
        const res = await this.stream.step(
          this.game,
          this.renderer(),
          a.steps,
          {},
          null,
          () => {},
        );
        return { op: a.op, ok: true, result: `advanced:${res.advanced}` };
      }
      if (a.op === "tick") {
        this.failFetch = a.failFetch;
        this.failPrepare = a.failPrepare;
        const input = a.cancel ? { cancel: 1 } : {};
        const res = await this.stream.tick(this.game, this.renderer(), input, () => {
          this.game.advance_profiled(1, a.cancel);
        });
        return { op: a.op, ok: true, result: res };
      }
      if (a.op === "navigate") {
        // Mirror web/runtime.mjs: ownership of `this.game` cannot be moved into two simultaneous
        // navigate() calls. Guard against overlapping navigate() on the same moved handle.
        if (this.navigating) return { op: a.op, ok: false, error: "navigate-busy" };
        this.navigating = true;
        this.failFetch = a.failFetch;
        this.failPrepare = a.failPrepare;
        try {
          const next = await this.stream.navigate(
            this.game,
            this.renderer(),
            (copy: FakeGame) => {
              copy.id = a.to;
              copy.serial += 1;
              copy.pending = null;
            },
          );
          this.game = next;
          return { op: a.op, ok: true, result: a.to };
        } finally {
          this.navigating = false;
        }
      }
      return { op: "unknown", ok: false };
    } catch (e) {
      return { op: a.op, ok: false, error: String((e as Error)?.message || e) };
    }
  }

  snap(): Snap {
    // At quiet, if there's an active prepared handle owned by this.stream.job, that's valid
    // only while a job exists; wait—tick() always commits or discards job.prepared before returning!
    return {
      gameLevel: this.game.id,
      rendererLevel: this.tracker.rendererLevel,
      tick: this.game._tick,
      livePreparedHandles: this.tracker.livePrepared.size,
      doubleFrees: this.tracker.doubleFrees,
      staleCommits: this.tracker.staleCommits,
      liveGameCopies: this.tracker.liveGameCopies,
      hasJob: this.stream.job !== null,
      hasWarm: this.stream.warm !== null,
      sawReused: this.events.some((e) => e.reused),
      sawRetry: this.events.some((e) => e.phase === "retrying"),
    };
  }
}

const BUG = "leak-prepared-on-discard";

const levelsHost = host<LevelsHarness, Act, Reply, Snap>({
  open: (ctx) => new LevelsHarness(ctx.bug === BUG),
  act: (app, a) => app.execute(a),
  observe: (app) => app.snap(),
});

export default test<Act, State, { lv: typeof levelsHost }>({
  id: "web-levels",
  description: "Concurrent LevelStream tick/navigate/discard/prefetch handle lifetimes and boundary parity",
  maxSteps: 18,
  concurrency: 2,
  bug: BUG,
  hosts: { lv: levelsHost },
  cover: {
    "transition-loaded": 25,
    "navigate-ok": 20,
    "prefetch-promoted": 5,
    "batch-step": 20,
  },
  state: () => ({
    sawTransition: false,
    sawNavigate: false,
    sawPrefetchPromote: false,
    sawRetry: false,
    sawBatch: false,
  }),
  choices(w): Choice<Act>[] {
    const levels: ("a" | "b" | "c")[] = ["a", "b", "c"];
    const target = levels[w.step % 3];
    const warm = levels[(w.step + 1) % 3];
    return [
      choice<Act>({ op: "requestTransition", to: target, delay: 1 }, 3),
      choice<Act>({ op: "requestTransition", to: target, delay: 2 }, 2),
      choice<Act>({ op: "setWarm", warm }, 2),
      choice<Act>({ op: "setWarm", warm: null }, 1),
      choice<Act>({ op: "tick", failFetch: false, failPrepare: false, cancel: false }, 5),
      choice<Act>({ op: "tick", failFetch: true, failPrepare: false, cancel: false }, 1),
      choice<Act>({ op: "tick", failFetch: false, failPrepare: true, cancel: false }, 1),
      choice<Act>({ op: "tick", failFetch: false, failPrepare: false, cancel: true }, 1),
      choice<Act>({ op: "stepBatch", steps: 3 }, 2),
      choice<Act>({ op: "navigate", to: target, failFetch: false, failPrepare: false }, 2),
      choice<Act>({ op: "navigate", to: target, failFetch: false, failPrepare: true }, 1),
      choice<Act>({ op: "discard" }, 2),
    ];
  },
  act(w, a) {
    w.hosts.lv.send(a);
  },
  reply(w, _sent, reply) {
    const r = reply as Reply;
    if (r.op === "tick" && r.result === "loaded") w.state.sawTransition = true;
    if (r.op === "navigate" && r.ok) w.state.sawNavigate = true;
    if (r.op === "stepBatch" && r.ok) w.state.sawBatch = true;
  },
  check(w) {
    const snap = w.snapshots.lv;

    // M-LEVELS-1: Zero leaked or double-freed prepared level handles or game copies at quiet!
    expect(snap.livePreparedHandles, "M-LEVELS-1@no-leaked-prepared-handles").toEqual(0);
    expect(snap.doubleFrees, "M-LEVELS-1@no-double-frees").toEqual(0);
    expect(snap.liveGameCopies, "M-LEVELS-1@exactly-one-live-game").toEqual(1);

    // M-LEVELS-2: Never commit a stale or already-freed prepared handle!
    expect(snap.staleCommits, "M-LEVELS-2@no-stale-commits").toEqual(0);

    // M-LEVELS-3: Renderer active level matches game active level!
    expect(snap.rendererLevel, "M-LEVELS-3@renderer-matches-game-level").toEqual(snap.gameLevel);

    if (w.state.sawTransition) w.collect("transition-loaded");
    if (w.state.sawNavigate) w.collect("navigate-ok");
    if (snap.sawReused) w.collect("prefetch-promoted");
    if (w.state.sawBatch) w.collect("batch-step");
  },
});
