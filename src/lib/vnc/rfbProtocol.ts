/**
 * Pure TypeScript RFB 3.3 / 3.7 / 3.8 protocol helpers for Conch's built-in VNC Viewer:
 * - FIPS 46-3 DES VNC challenge authentication
 * - X11 Keysym mapper (modifiers, NumPad, CapsLock, arrows, function keys, Unicode)
 * - Streaming ByteQueue with single-contiguous-buffer consolidation
 * - ISO-8859-1 (Latin-1) clipboard encode/decode per RFC 6143 §7.5.6
 * - RFB framebuffer rectangle decoders: Raw (0), CopyRect (1), RRE (2), Hextile (5),
 *   DesktopSize (-223), and Cursor (-239)
 */

import type { VncOptions } from "../ultimateParityIpc";
import {
  decodeTightRect,
  decodeZlibRect,
  decodeZrleRect,
  PersistentZlibDecoder,
  type RectDecodeResult,
} from "./rfbCompression";

// ── FIPS 46-3 DES for RFB VNC Authentication ────────────────────────────────

const IP = [
  58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6, 64, 56, 48, 40,
  32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61, 53, 45, 37, 29, 21, 13, 5,
  63, 55, 47, 39, 31, 23, 15, 7,
];
const FP = [
  40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30, 37, 5, 45, 13,
  53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27, 34, 2, 42, 10, 50, 18, 58, 26,
  33, 1, 41, 9, 49, 17, 57, 25,
];
const E = [
  32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9, 8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17, 16, 17, 18, 19, 20, 21,
  20, 21, 22, 23, 24, 25, 24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1,
];
const P = [
  16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19, 13, 30, 6, 22,
  11, 4, 25,
];
const PC1 = [
  57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60, 52, 44, 36,
  63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29, 21, 13, 5, 28, 20, 12, 4,
];
const PC2 = [
  14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52, 31, 37, 47,
  55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];
const SHIFTS = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
const SBOX: number[][] = [
  [
    14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11, 9, 5, 3,
    8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9, 1, 7, 5, 11, 3, 14, 10, 0, 6,
    13,
  ],
  [
    15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 14, 12, 0, 1, 10, 6, 9, 11,
    5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15, 4, 2, 11, 6, 7, 12, 0, 5,
    14, 9,
  ],
  [
    10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12, 11, 15,
    1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6, 9, 8, 7, 4, 15, 14, 3, 11, 5, 2,
    12,
  ],
  [
    7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1, 10, 14,
    9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10, 1, 13, 8, 9, 4, 5, 11, 12, 7, 2,
    14,
  ],
  [
    2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10, 3, 9, 8,
    6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14, 2, 13, 6, 15, 0, 9, 10, 4,
    5, 3,
  ],
  [
    12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0, 11, 3,
    8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5, 15, 10, 11, 14, 1, 7, 6, 0, 8,
    13,
  ],
  [
    4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2, 15, 8,
    6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4, 10, 7, 9, 5, 0, 15, 14, 2, 3,
    12,
  ],
  [
    13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0, 14, 9,
    2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10, 8, 13, 15, 12, 9, 0, 3, 5, 6,
    11,
  ],
];

function getBit(arr: Uint8Array, pos1: number): number {
  const idx = pos1 - 1;
  return (arr[idx >> 3] >> (7 - (idx & 7))) & 1;
}

function permute(src: Uint8Array, table: number[]): Uint8Array {
  const out = new Uint8Array(table.length >> 3);
  for (let i = 0; i < table.length; i++) {
    if (getBit(src, table[i])) out[i >> 3] |= 1 << (7 - (i & 7));
  }
  return out;
}

function reverseBitsByte(b: number): number {
  let r = 0;
  for (let i = 0; i < 8; i++) {
    r = (r << 1) | ((b >> i) & 1);
  }
  return r;
}

function desEncryptBlock(block8: Uint8Array, key8: Uint8Array): Uint8Array {
  const pc1 = permute(key8, PC1);
  let c = ((pc1[0] << 20) | (pc1[1] << 12) | (pc1[2] << 4) | (pc1[3] >> 4)) >>> 0;
  let d = (((pc1[3] & 0x0f) << 24) | (pc1[4] << 16) | (pc1[5] << 8) | pc1[6]) >>> 0;
  const subkeys: Uint8Array[] = [];
  for (let r = 0; r < 16; r++) {
    const s = SHIFTS[r];
    c = ((c << s) | (c >>> (28 - s))) & 0x0fffffff;
    d = ((d << s) | (d >>> (28 - s))) & 0x0fffffff;
    const cd = new Uint8Array(7);
    cd[0] = (c >>> 20) & 0xff;
    cd[1] = (c >>> 12) & 0xff;
    cd[2] = (c >>> 4) & 0xff;
    cd[3] = ((c & 0x0f) << 4) | ((d >>> 24) & 0x0f);
    cd[4] = (d >>> 16) & 0xff;
    cd[5] = (d >>> 8) & 0xff;
    cd[6] = d & 0xff;
    subkeys.push(permute(cd, PC2));
  }

  const ip = permute(block8, IP);
  let L = ip.slice(0, 4);
  let R = ip.slice(4, 8);
  for (let r = 0; r < 16; r++) {
    const exp = permute(R, E);
    for (let i = 0; i < 6; i++) exp[i] ^= subkeys[r][i];
    const sOut = new Uint8Array(4);
    for (let b = 0; b < 8; b++) {
      let bits6 = 0;
      for (let k = 0; k < 6; k++) bits6 = (bits6 << 1) | getBit(exp, b * 6 + k + 1);
      const row = ((bits6 & 0x20) >> 4) | (bits6 & 1);
      const col = (bits6 >> 1) & 0x0f;
      const val = SBOX[b][row * 16 + col];
      if ((b & 1) === 0) sOut[b >> 1] = val << 4;
      else sOut[b >> 1] |= val;
    }
    const f = permute(sOut, P);
    const nextR = new Uint8Array(4);
    for (let i = 0; i < 4; i++) nextR[i] = L[i] ^ f[i];
    L = R;
    R = nextR;
  }
  const combined = new Uint8Array(8);
  combined.set(R, 0);
  combined.set(L, 4);
  return permute(combined, FP);
}

export function rfbDesEncryptChallenge(challenge16: Uint8Array, password: string): Uint8Array {
  const key = new Uint8Array(8);
  const enc = new TextEncoder().encode(password);
  for (let i = 0; i < Math.min(8, enc.length); i++) {
    key[i] = reverseBitsByte(enc[i]);
  }
  const out = new Uint8Array(16);
  out.set(desEncryptBlock(challenge16.slice(0, 8), key), 0);
  out.set(desEncryptBlock(challenge16.slice(8, 16), key), 8);
  return out;
}

// ── X11 Keysym Mapper ───────────────────────────────────────────────────────

export function keyEventToX11Keysym(e: KeyboardEvent): number | null {
  if (e.location === KeyboardEvent.DOM_KEY_LOCATION_RIGHT) {
    if (e.key === "Shift") return 0xffe2;
    if (e.key === "Control") return 0xffe4;
    if (e.key === "Meta") return 0xffe8;
    if (e.key === "Alt") return 0xffea;
  }
  if (e.location === KeyboardEvent.DOM_KEY_LOCATION_NUMPAD) {
    const numpad: Record<string, number> = {
      Enter: 0xff8d,
      "*": 0xffaa,
      "+": 0xffab,
      "-": 0xffad,
      ".": 0xffae,
      "/": 0xffaf,
      "0": 0xffb0,
      "1": 0xffb1,
      "2": 0xffb2,
      "3": 0xffb3,
      "4": 0xffb4,
      "5": 0xffb5,
      "6": 0xffb6,
      "7": 0xffb7,
      "8": 0xffb8,
      "9": 0xffb9,
    };
    if (numpad[e.key] !== undefined) return numpad[e.key];
  }
  const specials: Record<string, number> = {
    Backspace: 0xff08,
    Tab: 0xff09,
    Enter: 0xff0d,
    Pause: 0xff13,
    ScrollLock: 0xff14,
    Escape: 0xff1b,
    PrintScreen: 0xff61,
    Insert: 0xff63,
    Delete: 0xffff,
    Home: 0xff50,
    End: 0xff57,
    PageUp: 0xff55,
    PageDown: 0xff56,
    ArrowLeft: 0xff51,
    ArrowUp: 0xff52,
    ArrowRight: 0xff53,
    ArrowDown: 0xff54,
    NumLock: 0xff7f,
    CapsLock: 0xffe5,
    Shift: 0xffe1,
    Control: 0xffe3,
    Meta: 0xffe7,
    Alt: 0xffe9,
    F1: 0xffbe,
    F2: 0xffbf,
    F3: 0xffc0,
    F4: 0xffc1,
    F5: 0xffc2,
    F6: 0xffc3,
    F7: 0xffc4,
    F8: 0xffc5,
    F9: 0xffc6,
    F10: 0xffc7,
    F11: 0xffc8,
    F12: 0xffc9,
  };
  if (specials[e.key] !== undefined) return specials[e.key];
  if (e.key.length === 1) {
    const code = e.key.charCodeAt(0);
    return code >= 0x20 && code <= 0x7e ? code : 0x01000000 + code;
  }
  return null;
}

// ── ISO-8859-1 Clipboard Helpers (RFC 6143 §7.5.6) ──────────────────────────

export function encodeLatin1(text: string): Uint8Array {
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    out[i] = code <= 0xff ? code : 0x3f; // '?' for out-of-range
  }
  return out;
}

export function decodeLatin1(bytes: Uint8Array): string {
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += 0x8000) {
    parts.push(String.fromCharCode(...bytes.subarray(i, i + 0x8000)));
  }
  return parts.join("");
}

// ── VNC Options Parser ──────────────────────────────────────────────────────

export function parseVncOptions(raw?: string | null): Required<VncOptions> {
  const defaults: Required<VncOptions> = {
    viewOnly: false,
    scalingMode: "fit",
    quality: 7,
    shared: true,
  };
  if (!raw?.trim()) return defaults;
  try {
    const parsed = JSON.parse(raw) as Partial<VncOptions>;
    return {
      viewOnly: Boolean(parsed.viewOnly),
      scalingMode: parsed.scalingMode === "actual" ? "actual" : "fit",
      quality: typeof parsed.quality === "number" ? Math.max(1, Math.min(9, Math.round(parsed.quality))) : 7,
      shared: parsed.shared !== false,
    };
  } catch {
    return defaults;
  }
}

// ── Amortized O(1) Ring-Style ByteQueue ─────────────────────────────────────

export class ByteQueue {
  private buf = new Uint8Array(65536);
  private head = 0;
  private tail = 0;

  get length(): number {
    return this.tail - this.head;
  }

  push(data: Uint8Array): void {
    if (data.length === 0) return;
    const needed = this.length + data.length;
    if (this.tail + data.length > this.buf.length) {
      if (needed <= this.buf.length && this.head > 0) {
        this.buf.copyWithin(0, this.head, this.tail);
        this.tail -= this.head;
        this.head = 0;
      } else {
        let nextCap = this.buf.length;
        while (nextCap < needed) nextCap *= 2;
        const next = new Uint8Array(nextCap);
        next.set(this.buf.subarray(this.head, this.tail), 0);
        this.buf = next;
        this.tail -= this.head;
        this.head = 0;
      }
    }
    this.buf.set(data, this.tail);
    this.tail += data.length;
  }

  /** Zero-copy view of currently buffered bytes. Valid until next push/consume. */
  view(): Uint8Array {
    return this.buf.subarray(this.head, this.tail);
  }

  consume(n: number): Uint8Array | null {
    if (this.length < n) return null;
    const out = this.buf.slice(this.head, this.head + n);
    this.head += n;
    if (this.head === this.tail) {
      this.head = 0;
      this.tail = 0;
    }
    return out;
  }

  discard(n: number): void {
    const take = Math.min(n, this.length);
    this.head += take;
    if (this.head === this.tail) {
      this.head = 0;
      this.tail = 0;
    }
  }
}

// ── RFB FramebufferUpdate Decoder (Tight, ZRLE, Zlib, Hextile, CopyRect, RRE, Raw, DesktopSize, Cursor) ──

export type FbDecodeResult =
  | { status: "need_more" }
  | { status: "ok"; consumed: number; newSize?: { w: number; h: number } }
  | { status: "error"; message: string };

export const RFB_ENCODING_NAMES: Record<number, string> = {
  0: "Raw",
  1: "CopyRect",
  2: "RRE",
  5: "Hextile",
  6: "Zlib",
  7: "Tight",
  16: "ZRLE",
};

/**
 * Stateful per-connection RFB `FramebufferUpdate` decoder that owns persistent
 * Zlib / ZRLE / Tight (4 streams) decompressors and consumes rectangles atomically
 * one-by-one from `ByteQueue` so fragmented TCP frames never double-inflate a stream.
 */
export class RfbSessionDecoder {
  private readonly zlib = new PersistentZlibDecoder();
  private readonly zrle = new PersistentZlibDecoder();
  private readonly tightStreams: [
    PersistentZlibDecoder,
    PersistentZlibDecoder,
    PersistentZlibDecoder,
    PersistentZlibDecoder,
  ] = [
    new PersistentZlibDecoder(),
    new PersistentZlibDecoder(),
    new PersistentZlibDecoder(),
    new PersistentZlibDecoder(),
  ];
  private pendingRects = 0;
  public activeEncoding = "";

  get inFrame(): boolean {
    return this.pendingRects > 0;
  }

  /**
   * Process one or more rectangles of a `FramebufferUpdate` message from `queue`.
   * Returns `"frame_complete"` when every rectangle in the update has been decoded,
   * `"need_more"` when waiting on additional network bytes (completed rects already consumed),
   * or `"error"` on protocol corruption.
   */
  processFromQueue(
    queue: ByteQueue,
    ctx: CanvasRenderingContext2D | null,
    canvas: HTMLCanvasElement | null,
  ):
    | { status: "need_more"; newSize?: { w: number; h: number } }
    | { status: "frame_complete"; newSize?: { w: number; h: number } }
    | { status: "error"; message: string } {
    let newSize: { w: number; h: number } | undefined;

    if (this.pendingRects === 0) {
      const view = queue.view();
      if (view.length < 4) return { status: "need_more" };
      const dv = new DataView(view.buffer, view.byteOffset, 4);
      this.pendingRects = dv.getUint16(2);
      queue.discard(4);
      if (this.pendingRects === 0) {
        return { status: "frame_complete" };
      }
    }

    while (this.pendingRects > 0) {
      const buf = queue.view();
      if (buf.length < 12) return { status: "need_more", newSize };
      const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
      const rx = dv.getUint16(0);
      const ry = dv.getUint16(2);
      const rw = dv.getUint16(4);
      const rh = dv.getUint16(6);
      const enc = dv.getInt32(8);

      if (enc === -224) {
        // LastRect pseudo-encoding (TightVNC): terminates current FramebufferUpdate immediately
        queue.discard(12);
        this.pendingRects = 0;
        return { status: "frame_complete", newSize };
      }

      if (RFB_ENCODING_NAMES[enc]) {
        this.activeEncoding = RFB_ENCODING_NAMES[enc];
      }

      const res = this.decodeSingleRect(buf, 12, rx, ry, rw, rh, enc, ctx, canvas);
      if (res.status === "need_more") return { status: "need_more", newSize };
      if (res.status === "error") return res;
      if (res.newSize) newSize = res.newSize;
      queue.discard(res.nextPos);
      this.pendingRects--;
    }

    return { status: "frame_complete", newSize };
  }

  decodeSingleRect(
    buf: Uint8Array,
    pos: number,
    rx: number,
    ry: number,
    rw: number,
    rh: number,
    enc: number,
    ctx: CanvasRenderingContext2D | null,
    canvas: HTMLCanvasElement | null,
  ): RectDecodeResult & { newSize?: { w: number; h: number } } {
    const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);

    if (enc === 0) {
      const bytes = rw * rh * 4;
      if (pos + bytes > buf.length) return { status: "need_more" };
      if (ctx && rw > 0 && rh > 0) {
        const img = ctx.createImageData(rw, rh);
        const dst = img.data;
        for (let p = 0; p < bytes; p += 4) {
          dst[p] = buf[pos + p + 2];
          dst[p + 1] = buf[pos + p + 1];
          dst[p + 2] = buf[pos + p];
          dst[p + 3] = 255;
        }
        ctx.putImageData(img, rx, ry);
      }
      return { status: "ok", nextPos: pos + bytes };
    }
    if (enc === 1) {
      if (pos + 4 > buf.length) return { status: "need_more" };
      const sx = dv.getUint16(pos);
      const sy = dv.getUint16(pos + 2);
      if (ctx && rw > 0 && rh > 0) {
        const copied = ctx.getImageData(sx, sy, rw, rh);
        ctx.putImageData(copied, rx, ry);
      }
      return { status: "ok", nextPos: pos + 4 };
    }
    if (enc === 2) {
      if (pos + 8 > buf.length) return { status: "need_more" };
      const numSub = dv.getUint32(pos);
      const bgB = buf[pos + 4];
      const bgG = buf[pos + 5];
      const bgR = buf[pos + 6];
      pos += 8;
      const needed = numSub * 12;
      if (pos + needed > buf.length) return { status: "need_more" };
      if (ctx && rw > 0 && rh > 0) {
        ctx.fillStyle = `rgb(${bgR},${bgG},${bgB})`;
        ctx.fillRect(rx, ry, rw, rh);
        for (let s = 0; s < numSub; s++) {
          const sb = buf[pos];
          const sg = buf[pos + 1];
          const sr = buf[pos + 2];
          const sx = dv.getUint16(pos + 4);
          const sy = dv.getUint16(pos + 6);
          const sw = dv.getUint16(pos + 8);
          const sh = dv.getUint16(pos + 10);
          ctx.fillStyle = `rgb(${sr},${sg},${sb})`;
          ctx.fillRect(rx + sx, ry + sy, sw, sh);
          pos += 12;
        }
      } else {
        pos += needed;
      }
      return { status: "ok", nextPos: pos };
    }
    if (enc === 5) {
      let bgCss = "rgb(0,0,0)";
      let fgCss = "rgb(255,255,255)";
      for (let ty = 0; ty < rh; ty += 16) {
        const th = Math.min(16, rh - ty);
        for (let tx = 0; tx < rw; tx += 16) {
          const tw = Math.min(16, rw - tx);
          if (pos + 1 > buf.length) return { status: "need_more" };
          const sub = buf[pos++];
          if (sub & 1) {
            const rawBytes = tw * th * 4;
            if (pos + rawBytes > buf.length) return { status: "need_more" };
            if (ctx) {
              const img = ctx.createImageData(tw, th);
              const dst = img.data;
              for (let p = 0; p < rawBytes; p += 4) {
                dst[p] = buf[pos + p + 2];
                dst[p + 1] = buf[pos + p + 1];
                dst[p + 2] = buf[pos + p];
                dst[p + 3] = 255;
              }
              ctx.putImageData(img, rx + tx, ry + ty);
            }
            pos += rawBytes;
          } else {
            if (sub & 2) {
              if (pos + 4 > buf.length) return { status: "need_more" };
              bgCss = `rgb(${buf[pos + 2]},${buf[pos + 1]},${buf[pos]})`;
              pos += 4;
            }
            if (ctx) {
              ctx.fillStyle = bgCss;
              ctx.fillRect(rx + tx, ry + ty, tw, th);
            }
            if (sub & 4) {
              if (pos + 4 > buf.length) return { status: "need_more" };
              fgCss = `rgb(${buf[pos + 2]},${buf[pos + 1]},${buf[pos]})`;
              pos += 4;
            }
            if (sub & 8) {
              if (pos + 1 > buf.length) return { status: "need_more" };
              const nSub = buf[pos++];
              const colored = Boolean(sub & 16);
              const entrySize = colored ? 6 : 2;
              if (pos + nSub * entrySize > buf.length) return { status: "need_more" };
              for (let k = 0; k < nSub; k++) {
                let fill = fgCss;
                if (colored) {
                  fill = `rgb(${buf[pos + 2]},${buf[pos + 1]},${buf[pos]})`;
                  pos += 4;
                }
                const xy = buf[pos++];
                const wh = buf[pos++];
                if (ctx) {
                  ctx.fillStyle = fill;
                  ctx.fillRect(rx + tx + (xy >> 4), ry + ty + (xy & 0x0f), (wh >> 4) + 1, (wh & 0x0f) + 1);
                }
              }
            }
          }
        }
      }
      return { status: "ok", nextPos: pos };
    }
    if (enc === 6) {
      return decodeZlibRect(buf, pos, rx, ry, rw, rh, this.zlib, ctx);
    }
    if (enc === 7) {
      return decodeTightRect(buf, pos, rx, ry, rw, rh, this.tightStreams, ctx);
    }
    if (enc === 16) {
      return decodeZrleRect(buf, pos, rx, ry, rw, rh, this.zrle, ctx);
    }
    if (enc === -223) {
      const newSize = { w: rw, h: rh };
      if (canvas && rw > 0 && rh > 0) {
        canvas.width = rw;
        canvas.height = rh;
      }
      return { status: "ok", nextPos: pos, newSize };
    }
    if (enc === -239) {
      const pixelBytes = rw * rh * 4;
      const maskBytes = Math.floor((rw + 7) / 8) * rh;
      if (pos + pixelBytes + maskBytes > buf.length) return { status: "need_more" };
      return { status: "ok", nextPos: pos + pixelBytes + maskBytes };
    }
    return { status: "error", message: `Unsupported RFB encoding ${enc}` };
  }
}

/**
 * Convenience stateless helper for decoding a complete self-contained `FramebufferUpdate` buffer.
 */
export function decodeFramebufferUpdate(
  buf: Uint8Array,
  ctx: CanvasRenderingContext2D | null,
  canvas: HTMLCanvasElement | null,
): FbDecodeResult {
  const q = new ByteQueue();
  q.push(buf);
  const decoder = new RfbSessionDecoder();
  const res = decoder.processFromQueue(q, ctx, canvas);
  if (res.status === "need_more") return { status: "need_more" };
  if (res.status === "error") return res;
  return { status: "ok", consumed: buf.length - q.length, newSize: res.newSize };
}
