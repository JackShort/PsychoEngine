// M-RES: stateful model-based test of web/resolution.mjs (Resolution + QualityController + Cadence).
// Drives the real adaptive resolution & shading-relief controller across GPU timing batches,
// memory pressure, frame drops, cadence changes, and mode reconfiguration.
import { assert, choice, expect, host, test, type Choice } from "@anomaly/tear/mbt";
import { Resolution, Cadence, QUALITY_TIERS, shadowCacheBudget } from "../../web/resolution.mjs";

type Act =
  | { op: "gpuFrames"; count: number; ms: number; overMemory: boolean }
  | { op: "presentDrops"; count: number; intervalMs: number }
  | { op: "configure"; mode: "auto" | 0.75 | 1 }
  | { op: "reset" };

interface Reply {
  op: string;
  changed: unknown;
  tier: number;
  scale: number;
  timedSamples: number;
  windows: number;
}

interface Snap {
  mode: string | number;
  scale: number;
  floor: number;
  tier: number;
  maxTier: number;
  active: boolean;
  gpuBuffered: number;
  windows: number;
  slow: number;
  fast: number;
  reliefSlow: number;
  reliefFast: number;
}

interface State {
  consecutiveSlowFloorBatches: number;
  sawScaleDrop: boolean;
  sawScaleRise: boolean;
  sawReliefDemote: boolean;
  sawReliefPromote: boolean;
  sawMemoryAtFloor: boolean;
  demotedCount: number;
}

class ResolutionHarness {
  res: Resolution;
  cadence: Cadence;
  frame: number;
  plantBug: boolean;

  constructor(plantBug: boolean) {
    this.res = new Resolution("standard", "auto");
    this.cadence = new Cadence("standard", "auto");
    this.frame = 0;
    this.plantBug = plantBug;
  }

  apply(a: Act): Reply {
    if (a.op === "reset") {
      this.res.reset(this.frame);
      this.cadence.reset(this.frame);
      return this.reply(a.op, null);
    }
    if (a.op === "configure") {
      const ok = this.res.configure(a.mode, this.frame);
      if (!ok) throw new Error("configure rejected valid mode");
      return this.reply(a.op, { mode: a.mode });
    }
    if (a.op === "presentDrops") {
      for (let i = 0; i < a.count; i++) {
        this.frame += 1;
        this.res.present(this.frame, a.intervalMs, 1000 / 60);
      }
      return this.reply(a.op, null);
    }

    // gpuFrames: feed `count` individual frames (simulating real per-frame update() calls
    // where each frame delivers 1 GPU timing record in the 12-float stride array).
    let lastChange: unknown = null;
    const bytes = a.overMemory ? this.res.memoryBudget + 16 * 1048576 : 64 * 1048576;
    // Planted negative-control bug: force scale below floor when planted.
    for (let i = 0; i < a.count; i++) {
      this.frame += 1;
      const gpu = new Float64Array(12);
      gpu[0] = this.frame;
      gpu[1] = a.ms;
      const change = this.res.update(
        {
          frame: this.frame,
          bytes,
          gpu,
          renderer: "spatial",
          device: { timestampsAvailable: true },
          scalableTargetBytes: 32 * 1048576,
        },
        60,
      );
      if (change) {
        lastChange = change;
      }
      this.cadence.feedback({ frame: this.frame, gpu });
    }
    if (this.plantBug && this.res.scale <= this.res.floor + 1e-6) {
      this.res.scale = this.res.floor - 0.1;
    }
    return this.reply(a.op, lastChange);
  }

  reply(op: string, changed: unknown): Reply {
    return {
      op,
      changed,
      tier: this.res.relief.tier,
      scale: this.res.scale,
      timedSamples: this.res.gpu.length,
      windows: this.res.windows,
    };
  }

  snap(): Snap {
    return {
      mode: this.res.mode,
      scale: this.res.scale,
      floor: this.res.floor,
      tier: this.res.relief.tier,
      maxTier: this.res.relief.maxTier,
      active: this.res.relief.active,
      gpuBuffered: this.res.gpu.length,
      windows: this.res.windows,
      slow: this.res.slow,
      fast: this.res.fast,
      reliefSlow: this.res.relief.slow,
      reliefFast: this.res.relief.fast,
    };
  }
}

const BUG = "scale-below-floor";

const resolutionHost = host<ResolutionHarness, Act, Reply, Snap>({
  open: (ctx) => new ResolutionHarness(ctx.bug === BUG),
  act: (app, a) => app.apply(a),
  observe: (app) => app.snap(),
});

export default test<Act, State, { res: typeof resolutionHost }>({
  id: "web-resolution",
  description: "Adaptive resolution scaling, memory pressure at floor, and shading relief ladder",
  maxSteps: 16,
  bug: BUG,
  hosts: { res: resolutionHost },
  cover: {
    "scale-drop": 30,
    "relief-demote": 10,
    "memory-at-floor": 10,
  },
  state: () => ({
    consecutiveSlowFloorBatches: 0,
    sawScaleDrop: false,
    sawScaleRise: false,
    sawReliefDemote: false,
    sawReliefPromote: false,
    sawMemoryAtFloor: false,
    demotedCount: 0,
  }),
  choices(w): Choice<Act>[] {
    const snap = w.snapshots.res;
    const list: Choice<Act>[] = [
      // Heavy GPU load (30ms > 12*1.8=21.6ms demote budget), with and without memory pressure
      choice<Act>({ op: "gpuFrames", count: 30, ms: 30, overMemory: false }, 4),
      choice<Act>({ op: "gpuFrames", count: 30, ms: 30, overMemory: true }, 3),
      // Fast GPU load (4ms < promote budget)
      choice<Act>({ op: "gpuFrames", count: 30, ms: 4, overMemory: false }, 3),
      // Frame drops without GPU timestamps
      choice<Act>({ op: "presentDrops", count: 10, intervalMs: 32 }, 1),
      choice<Act>({ op: "reset" }, 1),
    ];
    if (snap && snap.mode !== "auto") {
      list.push(choice<Act>({ op: "configure", mode: "auto" }, 4));
    } else {
      list.push(choice<Act>({ op: "configure", mode: 0.75 }, 1));
    }
    return list;
  },
  act(w, a) {
    w.hosts.res.send(a);
  },
  reply(w, sent, reply) {
    const a = sent.action;
    const r = reply as Reply;
    const snap = w.snapshots.res;
    // Track scale & relief transitions.
    if (r.changed && typeof r.changed === "object") {
      const ch = r.changed as { kind?: string; from?: number; to?: number; fromTier?: number; toTier?: number };
      if (ch.kind === "scale" && typeof ch.from === "number" && typeof ch.to === "number") {
        if (ch.to < ch.from) w.state.sawScaleDrop = true;
        if (ch.to > ch.from) w.state.sawScaleRise = true;
      }
      if (ch.kind === "relief" && typeof ch.fromTier === "number" && typeof ch.toTier === "number") {
        if (ch.toTier > ch.fromTier) {
          w.state.sawReliefDemote = true;
          w.state.demotedCount += 1;
        }
        if (ch.toTier < ch.fromTier) {
          w.state.sawReliefPromote = true;
        }
      }
    }

    // M-RES-3: Sustained GPU overload (30ms > 21.6ms demoteBudget) at floor scale must eventually
    // demote the shading relief ladder even when memory pressure is simultaneously present.
    if (
      a.op === "gpuFrames" &&
      a.ms >= 28 &&
      snap.mode === "auto" &&
      r.scale <= snap.floor + 1e-6 &&
      r.tier < snap.maxTier
    ) {
      if (a.overMemory) w.state.sawMemoryAtFloor = true;
      if (r.changed && (r.changed as { kind?: string }).kind === "relief") {
        w.state.consecutiveSlowFloorBatches = 0;
      } else {
        w.state.consecutiveSlowFloorBatches += 1;
        // 30 frames per batch (> 24 sample window + 4 warmup frames), demoteWindows = 2:
        // After 3 consecutive 30-frame overload batches already at floor without demoting,
        // the relief controller is starved.
        assert(
          w.state.consecutiveSlowFloorBatches < 3,
          "M-RES-3@relief-starved-at-floor",
          `relief stayed at tier ${r.tier}/${snap.maxTier} after ${w.state.consecutiveSlowFloorBatches} consecutive 30-frame 30ms GPU overload batches at floor (overMemory=${a.overMemory}, buffered=${r.timedSamples}, windows=${r.windows})`,
        );
      }
    } else {
      w.state.consecutiveSlowFloorBatches = 0;
    }
  },
  check(w) {
    const snap = w.snapshots.res;
    // M-RES-1: Scale bounds in auto mode.
    if (snap.mode === "auto") {
      assert(
        snap.scale >= snap.floor - 1e-6 && snap.scale <= 1.0 + 1e-6,
        "M-RES-1@scale-in-bounds",
        `auto scale ${snap.scale} outside [${snap.floor}, 1.0]`,
      );
    }
    // M-RES-2: Relief tier bounds and shading consistency.
    assert(
      Number.isInteger(snap.tier) && snap.tier >= 0 && snap.tier <= snap.maxTier,
      "M-RES-2@tier-in-bounds",
      `tier ${snap.tier} out of [0, ${snap.maxTier}]`,
    );
    expect(snap.active, "M-RES-2@active-matches-tier").toEqual(snap.tier > 0);
    // If relief is active in auto mode, scale must be at floor (relief only runs at floor).
    if (snap.mode === "auto" && snap.active) {
      assert(
        snap.scale <= snap.floor + 1e-6,
        "M-RES-2@relief-only-at-floor",
        `relief active at tier ${snap.tier} while scale ${snap.scale} > floor ${snap.floor}`,
      );
    }
    // Verify shadowCacheBudget pure helper edge cases stay sound.
    expect(shadowCacheBudget("0"), "M-RES-4@budget-zero").toEqual(0);
    expect(shadowCacheBudget("auto"), "M-RES-4@budget-auto").toEqual("auto");
    expect(shadowCacheBudget(null), "M-RES-4@budget-null").toEqual(undefined);
    expect(QUALITY_TIERS.standard.length, "M-RES-4@tiers-nonempty").toEqual(5);

    if (w.state.sawScaleDrop) w.collect("scale-drop");
    if (w.state.sawScaleRise) w.collect("scale-rise");
    if (w.state.sawReliefDemote) w.collect("relief-demote");
    if (w.state.sawReliefPromote) w.collect("relief-promote");
    if (w.state.sawMemoryAtFloor) w.collect("memory-at-floor");
  },
});
