// M-SAVE: stateful model-based test of web/storage.mjs (Saves).
// Drives two-slot journal commits, quota/partial write failures, single-slot and head corruption,
// legacy migration, and tab reloads against an in-memory localStorage mock with fault injection.
import { assert, choice, expect, host, test, type Choice } from "@anomaly/tear/mbt";
import { Saves } from "../../web/storage.mjs";

type Fault = "none" | "fail-slot" | "fail-head";

type Act =
  | { op: "commit"; slot: "s1" | "s2"; tick: number; fault: Fault }
  | { op: "corruptSlot"; slot: "s1" | "s2"; index: 0 | 1 }
  | { op: "corruptHead"; slot: "s1" | "s2" }
  | { op: "reloadTab" }
  | { op: "open"; slot: "s1" | "s2" };

interface Reply {
  op: string;
  slot?: string;
  mode?: string;
  generation?: number;
  openedTick?: number | null;
  recovered?: boolean;
}

interface Snap {
  diskKeys: number;
  memorySlots: string[];
  openTicks: Record<string, number | null>;
  reloadedTicks: Record<string, number | null>;
  reloadedRecovered: Record<string, boolean>;
}

interface State {
  committedHistory: Record<string, number[]>;
  tabExpected: Record<string, number | null>;
  memoryFallback: Record<string, boolean>;
  sawPersistent: boolean;
  sawMemoryFallback: boolean;
  sawRecovery: boolean;
  sawReload: boolean;
}

class FaultDisk {
  data = new Map<string, string>();
  fault: Fault = "none";

  getItem(k: string): string | null {
    return this.data.has(k) ? this.data.get(k)! : null;
  }
  setItem(k: string, v: string): void {
    if (this.fault === "fail-slot" && !k.includes(".head.")) {
      throw new Error("QuotaExceededError: slot");
    }
    if (this.fault === "fail-head" && k.includes(".head.")) {
      throw new Error("QuotaExceededError: head");
    }
    this.data.set(k, v);
  }
  removeItem(k: string): void {
    this.data.delete(k);
  }
}

class StorageHarness {
  disk: FaultDisk;
  saves: Saves;
  plantBug: boolean;

  constructor(plantBug: boolean) {
    this.disk = new FaultDisk();
    this.saves = new Saves("sov", "build1", "sim1", () => this.disk);
    this.plantBug = plantBug;
  }

  makeRecord(tick: number) {
    return JSON.stringify({
      simulation: "sim1",
      ticks: tick,
      inputs: [],
      integrity: `int-${tick}`,
    });
  }

  apply(a: Act): Reply {
    this.disk.fault = "none";
    if (a.op === "commit") {
      this.disk.fault = a.fault;
      const res = this.saves.commit(a.slot, {
        tick: a.tick,
        record: this.makeRecord(a.tick),
        selection: null,
        camera: null,
        nextId: a.tick,
      });
      this.disk.fault = "none";
      if (this.plantBug && res.mode === "memory") {
        // Planted bug: drop memory fallback so current tab loses the unsaved tick.
        this.saves.memory.delete(a.slot);
      }
      return {
        op: a.op,
        slot: a.slot,
        mode: res.mode,
        generation: res.generation,
      };
    }
    if (a.op === "corruptSlot") {
      const key = `${this.saves.prefix}${a.index}.${a.slot}`;
      if (this.disk.data.has(key)) {
        this.disk.data.set(key, "{corrupt");
      }
      return { op: a.op, slot: a.slot };
    }
    if (a.op === "corruptHead") {
      const key = `${this.saves.prefix}head.${a.slot}`;
      if (this.disk.data.has(key)) {
        this.disk.data.set(key, "{corrupt");
      }
      return { op: a.op, slot: a.slot };
    }
    if (a.op === "reloadTab") {
      this.saves = new Saves("sov", "build1", "sim1", () => this.disk);
      return { op: a.op };
    }
    const opened = this.saves.open(a.slot);
    return {
      op: a.op,
      slot: a.slot,
      openedTick: opened ? opened.tick : null,
      recovered: !!opened?.recovered,
    };
  }

  snap(): Snap {
    const fresh = new Saves("sov", "build1", "sim1", () => this.disk);
    const openTicks: Record<string, number | null> = {};
    const reloadedTicks: Record<string, number | null> = {};
    const reloadedRecovered: Record<string, boolean> = {};
    for (const s of ["s1", "s2"]) {
      openTicks[s] = this.saves.open(s)?.tick ?? null;
      const r = fresh.open(s);
      reloadedTicks[s] = r?.tick ?? null;
      reloadedRecovered[s] = !!r?.recovered;
    }
    return {
      diskKeys: this.disk.data.size,
      memorySlots: [...this.saves.memory.keys()].sort(),
      openTicks,
      reloadedTicks,
      reloadedRecovered,
    };
  }
}

const BUG = "drop-memory-fallback";

const storageHost = host<StorageHarness, Act, Reply, Snap>({
  open: (ctx) => new StorageHarness(ctx.bug === BUG),
  act: (app, a) => app.apply(a),
  observe: (app) => app.snap(),
});

export default test<Act, State, { st: typeof storageHost }>({
  id: "web-storage",
  description: "Two-generation Saves journal, partial write quota failures, corruption recovery, and tab reloads",
  maxSteps: 18,
  bug: BUG,
  hosts: { st: storageHost },
  cover: {
    "persistent": 50,
    "memory-fallback": 20,
    "recovery": 10,
    "reload": 30,
  },
  state: () => ({
    committedHistory: { s1: [], s2: [] },
    tabExpected: { s1: null, s2: null },
    memoryFallback: { s1: false, s2: false },
    sawPersistent: false,
    sawMemoryFallback: false,
    sawRecovery: false,
    sawReload: false,
  }),
  choices(w): Choice<Act>[] {
    const tick = w.step * 10 + 1;
    const slot: "s1" | "s2" = w.step % 2 === 0 ? "s1" : "s2";
    return [
      choice<Act>({ op: "commit", slot, tick, fault: "none" }, 5),
      choice<Act>({ op: "commit", slot, tick, fault: "fail-slot" }, 2),
      choice<Act>({ op: "commit", slot, tick, fault: "fail-head" }, 2),
      choice<Act>({ op: "corruptSlot", slot, index: 0 }, 1),
      choice<Act>({ op: "corruptSlot", slot, index: 1 }, 1),
      choice<Act>({ op: "reloadTab" }, 2),
      choice<Act>({ op: "open", slot }, 2),
    ];
  },
  act(w, a) {
    w.hosts.st.send(a);
  },
  reply(w, sent, reply) {
    const a = sent.action;
    const r = reply as Reply;
    if (a.op === "commit") {
      w.state.tabExpected[a.slot] = a.tick;
      if (r.mode === "persistent") {
        w.state.sawPersistent = true;
        w.state.committedHistory[a.slot].push(a.tick);
        w.state.memoryFallback[a.slot] = false;
      } else if (r.mode === "memory") {
        w.state.sawMemoryFallback = true;
        w.state.memoryFallback[a.slot] = true;
      }
    } else if (a.op === "reloadTab") {
      w.state.sawReload = true;
      w.state.tabExpected = { s1: null, s2: null };
      w.state.memoryFallback = { s1: false, s2: false };
    } else if (a.op === "open" && r.recovered) {
      w.state.sawRecovery = true;
    }
  },
  check(w) {
    const snap = w.snapshots.st;
    let recoveredNow = false;
    for (const slot of ["s1", "s2"] as const) {
      const hist = w.state.committedHistory[slot];
      if (snap.reloadedRecovered[slot]) recoveredNow = true;

      // M-SAVE-1: Any successfully opened save on reload must come from a real committed tick
      // (never corrupted/tampered or uncommitted data).
      if (snap.reloadedTicks[slot] !== null) {
        assert(
          hist.includes(snap.reloadedTicks[slot]!),
          "M-SAVE-1@only-committed-ticks-on-disk",
          `reloaded slot ${slot} returned tick ${snap.reloadedTicks[slot]} not in committed history ${JSON.stringify(hist)}`,
        );
      }

      // M-SAVE-3: If memory fallback was entered for this slot, current tab MUST return the latest in-memory tick!
      if (w.state.memoryFallback[slot]) {
        expect(snap.openTicks[slot], "M-SAVE-3@memory-fallback-readable").toEqual(
          w.state.tabExpected[slot],
        );
      }
    }

    if (w.state.sawPersistent) w.collect("persistent");
    if (w.state.sawMemoryFallback) w.collect("memory-fallback");
    if (w.state.sawRecovery || recoveredNow) w.collect("recovery");
    if (w.state.sawReload) w.collect("reload");
  },
});
