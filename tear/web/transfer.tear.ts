// M-TRANSFER: stateful model-based test of web/transfer.mjs (fallback RFC 7932 Brotli unpack).
// Drives valid Brotli streams across qualities (0..11), modes, payload classes (text/low-entropy/binary/mixed),
// plus truncation, wrong-size, trailing-garbage, bit-flip, and arbitrary-garbage rejection checks.
import zlib from "node:zlib";
import { assert, choice, expect, host, test, type Choice } from "@anomaly/tear/mbt";
import { unpack } from "../../tests/runtime/transfer-player.mjs";

type Act =
  | { op: "roundtrip"; kind: number; len: number; seed: number; quality: number; mode: number }
  | { op: "corruptLast"; mode: "truncate" | "wrong-size-up" | "wrong-size-down" | "trailing" | "bitflip"; posFrac: number; mask: number }
  | { op: "garbage"; len: number; size: number; seed: number };

interface Reply {
  op: string;
  ok: boolean;
  mismatch?: number;
  decodedLen?: number;
  expectedLen?: number;
  errMsg?: string;
  kind?: number;
  quality?: number;
  corruptMode?: string;
}

interface Snap {
  hasLast: boolean;
  roundtrips: number;
  rejected: number;
}

interface State {
  hasLast: boolean;
  sawText: boolean;
  sawBinary: boolean;
  sawHighQ: boolean;
  sawRejected: boolean;
  sawWrongSize: boolean;
}

function makePayload(kind: number, len: number, seed: number): Uint8Array {
  const out = new Uint8Array(len);
  let x = (seed >>> 0) || 1;
  const next = () => {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    return x >>> 0;
  };
  if (kind === 0) {
    // Structured numeric/binary records (avoids English static-dictionary words since Node zlib
    // always enables the RFC 7932 static dictionary, whereas PsychoEngine disables it via pack_wire.rs).
    for (let i = 0; i < len; i++) {
      out[i] = ((i % 7) + ((i >> 8) & 3)) * 19 + (seed & 7);
    }
  } else if (kind === 1) {
    const b = seed & 0xff;
    out.fill(b);
    if (len > 4) out[len >> 1] = (b + 1) & 0xff;
  } else if (kind === 2) {
    for (let i = 0; i < len; i++) out[i] = next() & 0xff;
  } else {
    // Long-distance repeated binary windows (exercises history ring + postfix/direct distance codes).
    const period = Math.min(len, 257 + (seed % 512));
    for (let i = 0; i < len; i++) {
      out[i] = i < period ? (240 + (next() & 15)) : out[i - period];
    }
  }
  return out;
}

function compressBrotli(raw: Uint8Array, quality: number, postfix: number): Uint8Array {
  const p = postfix & 3;
  const buf = zlib.brotliCompressSync(raw, {
    params: {
      [zlib.constants.BROTLI_PARAM_LGWIN]: 22,
      [zlib.constants.BROTLI_PARAM_QUALITY]: quality,
      [zlib.constants.BROTLI_PARAM_NPOSTFIX]: p,
      [zlib.constants.BROTLI_PARAM_NDIRECT]: (3 << p),
    },
  });
  return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
}

class TransferHarness {
  lastRaw: Uint8Array | null = null;
  lastEncoded: Uint8Array | null = null;
  roundtrips = 0;
  rejected = 0;
  plantBug: boolean;

  constructor(plantBug: boolean) {
    this.plantBug = plantBug;
  }

  apply(a: Act): Reply {
    if (a.op === "roundtrip") {
      const raw = makePayload(a.kind, a.len, a.seed);
      const encoded = compressBrotli(raw, a.quality, a.mode);
      let decoded: Uint8Array;
      try {
        decoded = unpack(encoded, raw.length);
      } catch (e: unknown) {
        return {
          op: a.op,
          ok: false,
          errMsg: e instanceof Error ? e.message : String(e),
          expectedLen: raw.length,
          kind: a.kind,
          quality: a.quality,
        };
      }
      if (this.plantBug && decoded.length > 0) {
        decoded[0] ^= 0xff;
      }
      let mismatch = -1;
      if (decoded.length === raw.length) {
        for (let i = 0; i < raw.length; i++) {
          if (decoded[i] !== raw[i]) {
            mismatch = i;
            break;
          }
        }
      }
      this.lastRaw = raw;
      this.lastEncoded = encoded;
      this.roundtrips++;
      return {
        op: a.op,
        ok: decoded.length === raw.length && mismatch === -1,
        mismatch,
        decodedLen: decoded.length,
        expectedLen: raw.length,
        kind: a.kind,
        quality: a.quality,
      };
    }

    if (a.op === "corruptLast") {
      if (!this.lastEncoded || !this.lastRaw) {
        return { op: a.op, ok: true, corruptMode: a.mode };
      }
      let mutated: Uint8Array;
      let targetSize = this.lastRaw.length;
      if (a.mode === "truncate" && this.lastEncoded.length > 1) {
        const cut = Math.max(1, Math.floor((this.lastEncoded.length - 1) * (a.posFrac / 100)));
        mutated = this.lastEncoded.slice(0, cut);
      } else if (a.mode === "wrong-size-up") {
        mutated = this.lastEncoded.slice();
        targetSize = this.lastRaw.length + 1;
      } else if (a.mode === "wrong-size-down") {
        mutated = this.lastEncoded.slice();
        targetSize = Math.max(0, this.lastRaw.length - 1);
      } else if (a.mode === "trailing") {
        mutated = new Uint8Array(this.lastEncoded.length + 1);
        mutated.set(this.lastEncoded);
        mutated[this.lastEncoded.length] = a.mask;
      } else {
        mutated = this.lastEncoded.slice();
        const idx = Math.floor((mutated.length - 1) * (a.posFrac / 100));
        mutated[idx] ^= a.mask;
      }
      try {
        const out = unpack(mutated, targetSize);
        return {
          op: a.op,
          ok: a.mode === "bitflip" && out.length === targetSize,
          decodedLen: out.length,
          expectedLen: targetSize,
          corruptMode: a.mode,
        };
      } catch (e: unknown) {
        this.rejected++;
        const msg = e instanceof Error ? e.message : String(e);
        return {
          op: a.op,
          ok: msg === "Unsupported game transfer",
          errMsg: msg,
          corruptMode: a.mode,
        };
      }
    }

    // garbage
    const bytes = makePayload(2, a.len, a.seed);
    try {
      const out = unpack(bytes, a.size);
      return {
        op: a.op,
        ok: a.size > 0 && out.length === a.size,
        decodedLen: out.length,
        expectedLen: a.size,
      };
    } catch (e: unknown) {
      this.rejected++;
      const msg = e instanceof Error ? e.message : String(e);
      return {
        op: a.op,
        ok: msg === "Unsupported game transfer",
        errMsg: msg,
      };
    }
  }

  snap(): Snap {
    return {
      hasLast: this.lastEncoded !== null,
      roundtrips: this.roundtrips,
      rejected: this.rejected,
    };
  }
}

const BUG = "corrupt-first-decoded-byte";

const transferHost = host<TransferHarness, Act, Reply, Snap>({
  open: (ctx) => new TransferHarness(ctx.bug === BUG),
  act: (app, a) => app.apply(a),
  observe: (app) => app.snap(),
});

export default test<Act, State, { tr: typeof transferHost }>({
  id: "web-transfer",
  description: "RFC 7932 Brotli fallback decoder round-trip fidelity and corrupt/truncated stream rejection",
  maxSteps: 14,
  bug: BUG,
  hosts: { tr: transferHost },
  cover: {
    "roundtrip-text": 30,
    "roundtrip-binary": 20,
    "roundtrip-high-q": 20,
    "corrupt-rejected": 30,
    "wrong-size-rejected": 15,
  },
  state: () => ({
    hasLast: false,
    sawText: false,
    sawBinary: false,
    sawHighQ: false,
    sawRejected: false,
    sawWrongSize: false,
  }),
  choices(w): Choice<Act>[] {
    const s = w.step + 1;
    const lengths = [1, 7, 64, 513, 4096, 16384];
    const len = lengths[s % lengths.length];
    const list: Choice<Act>[] = [
      choice<Act>({ op: "roundtrip", kind: 0, len, seed: s * 31 + 3, quality: 2, mode: s % 4 }, 3),
      choice<Act>({ op: "roundtrip", kind: 0, len, seed: s * 37 + 5, quality: 11, mode: (s + 1) % 4 }, 2),
      choice<Act>({ op: "roundtrip", kind: 1, len, seed: s * 41 + 7, quality: 6, mode: (s + 2) % 4 }, 2),
      choice<Act>({ op: "roundtrip", kind: 2, len, seed: s * 43 + 11, quality: 8, mode: (s + 3) % 4 }, 3),
      choice<Act>({ op: "roundtrip", kind: 3, len: Math.max(len, 1024), seed: s * 47 + 13, quality: 10, mode: s % 4 }, 2),
      choice<Act>({ op: "garbage", len: (s * 13) % 64, size: s % 5 === 0 ? 0 : 64, seed: s * 53 + 17 }, 2),
    ];
    if (w.state.hasLast) {
      list.push(
        choice<Act>({ op: "corruptLast", mode: "truncate", posFrac: (s * 29) % 100, mask: 1 }, 2),
        choice<Act>({ op: "corruptLast", mode: "wrong-size-up", posFrac: 0, mask: 1 }, 1),
        choice<Act>({ op: "corruptLast", mode: "wrong-size-down", posFrac: 0, mask: 1 }, 1),
        choice<Act>({ op: "corruptLast", mode: "trailing", posFrac: 0, mask: (s * 19) & 0xff || 1 }, 1),
        choice<Act>({ op: "corruptLast", mode: "bitflip", posFrac: (s * 37) % 100, mask: ((s * 7) & 0xff) || 1 }, 2),
      );
    }
    return list;
  },
  act(w, a) {
    w.hosts.tr.send(a);
  },
  reply(w, sent, reply) {
    const a = sent.action;
    const r = reply as Reply;
    if (a.op === "roundtrip") {
      assert(
        r.ok,
        "M-TRANSFER-1@brotli-roundtrip",
        `unpack failed on valid Brotli stream (kind=${a.kind}, len=${a.len}, q=${a.quality}, mode=${a.mode}): err=${r.errMsg ?? "none"} mismatch=${r.mismatch} decodedLen=${r.decodedLen} expectedLen=${r.expectedLen}`,
      );
      w.state.hasLast = true;
      if (a.kind === 0) w.state.sawText = true;
      if (a.kind === 2) w.state.sawBinary = true;
      if (a.quality >= 8) w.state.sawHighQ = true;
    } else if (a.op === "corruptLast") {
      assert(
        r.ok,
        "M-TRANSFER-2@corrupt-stream-rejected",
        `corrupt stream (${a.mode}) was not cleanly rejected: err=${r.errMsg ?? "none"} decodedLen=${r.decodedLen} expectedLen=${r.expectedLen}`,
      );
      if (r.errMsg) w.state.sawRejected = true;
      if (a.mode === "wrong-size-up" || a.mode === "wrong-size-down") {
        w.state.sawWrongSize = true;
      }
    } else {
      assert(
        r.ok,
        "M-TRANSFER-2@garbage-clean-error",
        `arbitrary garbage failed with unexpected error: ${r.errMsg ?? "none"}`,
      );
      if (r.errMsg) w.state.sawRejected = true;
    }
  },
  check(w) {
    const snap = w.snapshots.tr;
    expect(snap.hasLast, "M-TRANSFER-1@state-matches").toEqual(w.state.hasLast);
    if (w.state.sawText) w.collect("roundtrip-text");
    if (w.state.sawBinary) w.collect("roundtrip-binary");
    if (w.state.sawHighQ) w.collect("roundtrip-high-q");
    if (w.state.sawRejected) w.collect("corrupt-rejected");
    if (w.state.sawWrongSize) w.collect("wrong-size-rejected");
  },
});
