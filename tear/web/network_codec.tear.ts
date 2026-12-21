// M-NETCODEC: stateful model-based test of web/network.mjs `decodeBinaryDelta`.
// Drives sequences of valid baselines, incremental position/component deltas, entity removals,
// and corrupted/truncated datagrams (simulating UDP/WebTransport packet corruption) to verify:
// - M-NETCODEC-1: A rejected/throwing datagram MUST NOT mutate or wipe `state.names` or `state.baselines`!
// - M-NETCODEC-2: Valid baselines/deltas/removals maintain exact entity state parity with the reference model.
import { assert, choice, expect, host, test, type Choice } from "@anomaly/tear/mbt";
import { mkdtempSync, copyFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// Stage real web/network.mjs beside a no-op ./player.js stub (mirroring tests/e2e/network-projected.mjs).
const stageDir = mkdtempSync(join(tmpdir(), "pe-tear-net-"));
const realNetworkPath = fileURLToPath(new URL("../../web/network.mjs", import.meta.url));
copyFileSync(realNetworkPath, join(stageDir, "network.mjs"));
writeFileSync(join(stageDir, "player.js"), "export default async function init(){}\nexport class Game {}\n");
const { decodeBinaryDelta } = await import(pathToFileURL(join(stageDir, "network.mjs")).href);
rmSync(stageDir, { recursive: true, force: true });

const MAGIC = 0xb1;
const VERSION = 1;
const FLAG_BASELINE = 1 << 0;
const BIT_POS = 1 << 0;
const BIT_COMPONENTS = 1 << 7;
const BIT_POS_DELTA = 1 << 8;

function writeUvarint(out: number[], v: number) {
  let u = v >>> 0;
  while (u >= 0x80) {
    out.push((u & 0x7f) | 0x80);
    u >>>= 7;
  }
  out.push(u);
}

function writeIvarint(out: number[], v: number) {
  const zz = ((v << 1) ^ (v >> 31)) >>> 0;
  writeUvarint(out, zz);
}

function writeStr(out: number[], s: string) {
  const bytes = new TextEncoder().encode(s);
  writeUvarint(out, bytes.length);
  for (const b of bytes) out.push(b);
}

interface EntModel {
  qpos: [number, number, number];
  components: Record<string, number>;
}

function encodeFrame({
  baseline,
  tick,
  names,
  entities,
  removed,
  truncateAt,
}: {
  baseline: boolean;
  tick: number;
  names: Array<[number, string]>;
  entities: Array<{
    netId: number;
    pos?: [number, number, number];
    posDelta?: [number, number, number];
    components?: Record<string, number>;
  }>;
  removed: number[];
  truncateAt?: number;
}): Uint8Array {
  const out: number[] = [MAGIC, VERSION, baseline ? FLAG_BASELINE : 0];
  writeUvarint(out, Math.max(0, tick - 1));
  writeUvarint(out, tick);
  writeUvarint(out, tick);
  writeUvarint(out, 0);
  writeUvarint(out, 1);
  out.push(0); // seat 0
  writeUvarint(out, 1); // generation
  out.push(0); // empty digest
  writeUvarint(out, names.length);
  for (const [id, name] of names) {
    writeUvarint(out, id);
    writeStr(out, name);
  }
  writeUvarint(out, entities.length);
  for (const e of entities) {
    let mask = 0;
    if (e.posDelta) mask |= BIT_POS | BIT_POS_DELTA;
    else if (e.pos) mask |= BIT_POS;
    if (e.components !== undefined) mask |= BIT_COMPONENTS;
    writeUvarint(out, e.netId);
    writeUvarint(out, mask);
    if (e.posDelta) {
      for (const c of e.posDelta) writeIvarint(out, c);
    } else if (e.pos) {
      for (const c of e.pos) writeIvarint(out, c);
    }
    if (e.components !== undefined) {
      writeStr(out, JSON.stringify(e.components));
    }
  }
  writeUvarint(out, removed.length);
  for (const r of removed) writeUvarint(out, r);
  const full = new Uint8Array(out);
  if (truncateAt !== undefined && truncateAt < full.length) {
    return full.subarray(0, truncateAt);
  }
  return full;
}

type Act =
  | { op: "baseline"; x1: number; hp1: number }
  | { op: "moveDelta"; netId: 1 | 2; dx: number }
  | { op: "clearComponents"; netId: 1 | 2 }
  | { op: "remove"; netId: 1 | 2 }
  | { op: "corruptBaseline" }
  | { op: "corruptDelta"; netId: 1 | 2 };

interface Reply {
  op: string;
  ok: boolean;
  baselineSize: number;
}

interface Snap {
  baselines: Record<string, { qpos: number[]; components: Record<string, number> }>;
  names: Record<string, string>;
}

interface State {
  tick: number;
  expected: Record<number, EntModel>;
  sawBaseline: boolean;
  sawDelta: boolean;
  sawCorruptBaseline: boolean;
  sawCorruptDelta: boolean;
}

class CodecHarness {
  state: { names: Map<number, string>; baselines: Map<number, { qpos: number[]; components: Record<string, number> }> };
  tick: number;
  plantBug: boolean;

  constructor(plantBug: boolean) {
    this.state = { names: new Map(), baselines: new Map() };
    this.tick = 0;
    this.plantBug = plantBug;
  }

  apply(a: Act): Reply {
    this.tick += 1;
    try {
      if (a.op === "baseline") {
        const frame = encodeFrame({
          baseline: true,
          tick: this.tick,
          names: [
            [1, "e1"],
            [2, "e2"],
          ],
          entities: [
            { netId: 1, pos: [a.x1, 0, 0], components: { hp: a.hp1 } },
            { netId: 2, pos: [1000, 0, 0], components: { hp: 50 } },
          ],
          removed: [],
        });
        decodeBinaryDelta(frame, this.state);
        if (this.plantBug) {
          this.state.baselines.delete(2);
        }
        return { op: a.op, ok: true, baselineSize: this.state.baselines.size };
      }
      if (a.op === "moveDelta") {
        const frame = encodeFrame({
          baseline: false,
          tick: this.tick,
          names: [],
          entities: [{ netId: a.netId, posDelta: [a.dx, 0, 0] }],
          removed: [],
        });
        decodeBinaryDelta(frame, this.state);
        return { op: a.op, ok: true, baselineSize: this.state.baselines.size };
      }
      if (a.op === "clearComponents") {
        const frame = encodeFrame({
          baseline: false,
          tick: this.tick,
          names: [],
          entities: [{ netId: a.netId, components: {} }],
          removed: [],
        });
        decodeBinaryDelta(frame, this.state);
        return { op: a.op, ok: true, baselineSize: this.state.baselines.size };
      }
      if (a.op === "remove") {
        const frame = encodeFrame({
          baseline: false,
          tick: this.tick,
          names: [],
          entities: [],
          removed: [a.netId],
        });
        decodeBinaryDelta(frame, this.state);
        return { op: a.op, ok: true, baselineSize: this.state.baselines.size };
      }
      if (a.op === "corruptBaseline") {
        // Truncate right after FLAG_BASELINE + entity header so decoding throws mid-frame!
        const full = encodeFrame({
          baseline: true,
          tick: this.tick,
          names: [[99, "corrupt_name"]],
          entities: [{ netId: 1, pos: [99999, 0, 0], components: { hp: 999 } }],
          removed: [],
        });
        const truncated = full.subarray(0, full.length - 4);
        decodeBinaryDelta(truncated, this.state);
        return { op: a.op, ok: true, baselineSize: this.state.baselines.size };
      }
      if (a.op === "corruptDelta") {
        // Frame updates entity 1 cleanly, then truncates inside entity 2 so frame fails!
        const full = encodeFrame({
          baseline: false,
          tick: this.tick,
          names: [],
          entities: [
            { netId: a.netId, pos: [77777, 0, 0], components: { hp: 777 } },
            { netId: 2, pos: [88888, 0, 0], components: { hp: 888 } },
          ],
          removed: [],
        });
        const truncated = full.subarray(0, full.length - 3);
        decodeBinaryDelta(truncated, this.state);
        return { op: a.op, ok: true, baselineSize: this.state.baselines.size };
      }
      return { op: "unknown", ok: false, baselineSize: this.state.baselines.size };
    } catch {
      return { op: a.op, ok: false, baselineSize: this.state.baselines.size };
    }
  }

  snap(): Snap {
    const baselines: Snap["baselines"] = {};
    for (const [id, v] of [...this.state.baselines.entries()].sort((a, b) => a[0] - b[0])) {
      baselines[String(id)] = {
        qpos: [...v.qpos],
        components: { ...v.components },
      };
    }
    const names: Record<string, string> = {};
    for (const [id, n] of [...this.state.names.entries()].sort((a, b) => a[0] - b[0])) {
      names[String(id)] = n;
    }
    return { baselines, names };
  }
}

const BUG = "drop-entity-2-on-baseline";

const codecHost = host<CodecHarness, Act, Reply, Snap>({
  open: (ctx) => new CodecHarness(ctx.bug === BUG),
  act: (app, a) => app.apply(a),
  observe: (app) => app.snap(),
});

export default test<Act, State, { nc: typeof codecHost }>({
  id: "web-network-codec",
  description: "0xB1 binary delta decoder atomicity on corrupt datagrams and baseline/delta parity",
  maxSteps: 14,
  bug: BUG,
  hosts: { nc: codecHost },
  cover: {
    baseline: 50,
    delta: 40,
    "corrupt-baseline": 20,
    "corrupt-delta": 20,
  },
  state: () => ({
    tick: 0,
    expected: {},
    sawBaseline: false,
    sawDelta: false,
    sawCorruptBaseline: false,
    sawCorruptDelta: false,
  }),
  choices(w): Choice<Act>[] {
    const has1 = Boolean(w.state.expected[1]);
    const list: Choice<Act>[] = [
      choice<Act>({ op: "baseline", x1: (w.step % 5) * 500, hp1: 10 + (w.step % 5) }, 3),
    ];
    if (has1) {
      list.push(choice<Act>({ op: "moveDelta", netId: 1, dx: 250 }, 3));
      list.push(choice<Act>({ op: "clearComponents", netId: 1 }, 2));
      list.push(choice<Act>({ op: "remove", netId: 1 }, 1));
      list.push(choice<Act>({ op: "corruptBaseline" }, 2));
      list.push(choice<Act>({ op: "corruptDelta", netId: 1 }, 2));
    }
    return list;
  },
  act(w, a) {
    w.hosts.nc.send(a);
  },
  reply(w, sent, reply) {
    const a = sent.action;
    const r = reply as Reply;
    if (a.op === "baseline" && r.ok) {
      w.state.sawBaseline = true;
      w.state.expected = {
        1: { qpos: [a.x1, 0, 0], components: { hp: a.hp1 } },
        2: { qpos: [1000, 0, 0], components: { hp: 50 } },
      };
    } else if (a.op === "moveDelta" && r.ok) {
      w.state.sawDelta = true;
      const cur = w.state.expected[a.netId];
      if (cur) cur.qpos = [(cur.qpos[0] + a.dx) | 0, cur.qpos[1], cur.qpos[2]];
    } else if (a.op === "clearComponents" && r.ok) {
      const cur = w.state.expected[a.netId];
      if (cur) cur.components = {};
    } else if (a.op === "remove" && r.ok) {
      delete w.state.expected[a.netId];
    } else if (a.op === "corruptBaseline") {
      assert(!r.ok, "M-NETCODEC-1@corrupt-baseline-rejected", "truncated baseline unexpectedly decoded");
      w.state.sawCorruptBaseline = true;
    } else if (a.op === "corruptDelta") {
      assert(!r.ok, "M-NETCODEC-1@corrupt-delta-rejected", "truncated delta unexpectedly decoded");
      w.state.sawCorruptDelta = true;
    }
  },
  check(w) {
    const snap = w.snapshots.nc;
    const expectedKeys = Object.keys(w.state.expected).sort();
    const gotKeys = Object.keys(snap.baselines).sort();
    // M-NETCODEC-1 & M-NETCODEC-2: baselines must exactly match valid committed frames —
    // corrupt/truncated datagrams must leave state untouched!
    expect(gotKeys, "M-NETCODEC-1@baselines-intact").toEqual(expectedKeys);
    for (const k of expectedKeys) {
      const exp = w.state.expected[Number(k)];
      const got = snap.baselines[k];
      expect(got.qpos, "M-NETCODEC-2@qpos-exact").toEqual(exp.qpos);
      expect(got.components, "M-NETCODEC-2@components-exact").toEqual(exp.components);
    }
    assert(
      snap.names["99"] === undefined,
      "M-NETCODEC-1@names-not-polluted-by-corrupt-frame",
      `corrupt frame polluted names table: ${JSON.stringify(snap.names)}`,
    );

    if (w.state.sawBaseline) w.collect("baseline");
    if (w.state.sawDelta) w.collect("delta");
    if (w.state.sawCorruptBaseline) w.collect("corrupt-baseline");
    if (w.state.sawCorruptDelta) w.collect("corrupt-delta");
  },
});
