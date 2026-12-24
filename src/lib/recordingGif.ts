/**
 * Pure-TypeScript Animated GIF89a Encoder + Offscreen Asciicast Frame Renderer.
 * Zero external worker scripts required (works cleanly in Tauri production bundles).
 * Uses a deterministic 256-color palette (216-color 6x6x6 RGB cube + 40-step grayscale ramp)
 * and variable-width LZW compression to produce compact animated GIFs from recorded sessions.
 */

export interface GifFrame {
  rgba: Uint8ClampedArray;
  delayCs: number; // delay in 1/100th seconds (centiseconds)
}

function buildFixedPalette(): Uint8Array {
  const palette = new Uint8Array(256 * 3);
  let idx = 0;
  // 0..215: 6x6x6 RGB cube
  for (let r = 0; r < 6; r++) {
    for (let g = 0; g < 6; g++) {
      for (let b = 0; b < 6; b++) {
        palette[idx++] = Math.round((r * 255) / 5);
        palette[idx++] = Math.round((g * 255) / 5);
        palette[idx++] = Math.round((b * 255) / 5);
      }
    }
  }
  // 216..255: 40-step grayscale ramp (great for Conch Pure Ink-Black dark themes)
  for (let i = 0; i < 40; i++) {
    const v = Math.round((i * 255) / 39);
    palette[idx++] = v;
    palette[idx++] = v;
    palette[idx++] = v;
  }
  return palette;
}

function mapRgbaToPalette(rgba: Uint8ClampedArray): Uint8Array {
  const count = rgba.length >> 2;
  const out = new Uint8Array(count);
  for (let i = 0, p = 0; i < count; i++, p += 4) {
    const r = rgba[p];
    const g = rgba[p + 1];
    const b = rgba[p + 2];
    const maxDiff = Math.max(Math.abs(r - g), Math.abs(g - b), Math.abs(r - b));
    if (maxDiff <= 10) {
      // Map near-neutral ink-black/gray pixels to the high-precision 40-step grayscale ramp
      const lum = (r * 77 + g * 150 + b * 29) >> 8;
      out[i] = 216 + Math.min(39, Math.round((lum * 39) / 255));
    } else {
      const ri = Math.round((r * 5) / 255);
      const gi = Math.round((g * 5) / 255);
      const bi = Math.round((b * 5) / 255);
      out[i] = ri * 36 + gi * 6 + bi;
    }
  }
  return out;
}

function lzwEncode(indices: Uint8Array, minCodeSize = 8): Uint8Array {
  const clearCode = 1 << minCodeSize;
  const eoiCode = clearCode + 1;
  let codeSize = minCodeSize + 1;
  let nextCode = eoiCode + 1;

  // Trie-like flat map keyed by (prefix << 8) | suffix
  let dict = new Map<number, number>();
  const bytes: number[] = [];
  let bitBuf = 0;
  let bitCount = 0;

  const writeBits = (code: number, size: number) => {
    bitBuf |= code << bitCount;
    bitCount += size;
    while (bitCount >= 8) {
      bytes.push(bitBuf & 0xff);
      bitBuf >>= 8;
      bitCount -= 8;
    }
  };

  writeBits(clearCode, codeSize);
  let prefix = indices.length > 0 ? indices[0] : clearCode;

  for (let i = 1; i < indices.length; i++) {
    const k = indices[i];
    const key = (prefix << 8) | k;
    const hit = dict.get(key);
    if (hit !== undefined) {
      prefix = hit;
    } else {
      writeBits(prefix, codeSize);
      if (nextCode < 4096) {
        dict.set(key, nextCode++);
        if (nextCode > 1 << codeSize && codeSize < 12) {
          codeSize++;
        }
      } else {
        writeBits(clearCode, codeSize);
        dict = new Map<number, number>();
        codeSize = minCodeSize + 1;
        nextCode = eoiCode + 1;
      }
      prefix = k;
    }
  }
  if (indices.length > 0) {
    writeBits(prefix, codeSize);
  }
  writeBits(eoiCode, codeSize);
  if (bitCount > 0) {
    bytes.push(bitBuf & 0xff);
  }

  // Wrap in GIF sub-blocks (max 255 bytes each)
  const out: number[] = [minCodeSize];
  for (let i = 0; i < bytes.length; i += 255) {
    const end = Math.min(bytes.length, i + 255);
    out.push(end - i);
    for (let j = i; j < end; j++) out.push(bytes[j]);
  }
  out.push(0); // block terminator
  return new Uint8Array(out);
}

/** Encode RGBA frames into a valid looping GIF89a binary buffer. */
export function encodeAnimatedGif(width: number, height: number, frames: GifFrame[]): Uint8Array {
  const chunks: Uint8Array[] = [];
  const push = (...nums: number[]) => chunks.push(new Uint8Array(nums));
  const pushU16 = (v: number) => push(v & 0xff, (v >> 8) & 0xff);

  // Header: GIF89a
  chunks.push(new Uint8Array([0x47, 0x49, 0x46, 0x38, 0x39, 0x61]));
  // Logical Screen Descriptor
  pushU16(width);
  pushU16(height);
  push(0xf7, 0x00, 0x00); // GCT flag=1, color res=7, sort=0, size=7 (256 colors)
  // Global Color Table (768 bytes)
  chunks.push(buildFixedPalette());

  // NETSCAPE2.0 looping extension (infinite loop)
  chunks.push(
    new Uint8Array([
      0x21, 0xff, 0x0b, 0x4e, 0x45, 0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2e, 0x30, 0x03, 0x01, 0x00,
      0x00, 0x00,
    ]),
  );

  for (const frame of frames) {
    const delay = Math.max(2, Math.min(600, Math.round(frame.delayCs)));
    // Graphics Control Extension
    push(0x21, 0xf9, 0x04, 0x04, delay & 0xff, (delay >> 8) & 0xff, 0x00, 0x00);
    // Image Descriptor
    push(0x2c);
    pushU16(0);
    pushU16(0);
    pushU16(width);
    pushU16(height);
    push(0x00); // no local color table
    const indexed = mapRgbaToPalette(frame.rgba);
    chunks.push(lzwEncode(indexed, 8));
  }

  // GIF Trailer
  push(0x3b);

  const totalLen = chunks.reduce((sum, c) => sum + c.length, 0);
  const result = new Uint8Array(totalLen);
  let offset = 0;
  for (const c of chunks) {
    result.set(c, offset);
    offset += c.length;
  }
  return result;
}

/**
 * Render an asciicast v2 recording (`Cast`) into an animated GIF using an offscreen
 * HTML5 Canvas terminal renderer (zero external workers, guaranteed crisp monospace output).
 */
export async function renderCastToGif(
  cast: { width: number; height: number; events: [number, string, string][] },
  options: { fps?: number; maxDurationSecs?: number; onProgress?: (pct: number) => void } = {},
): Promise<Uint8Array> {
  const fps = Math.max(2, Math.min(15, options.fps ?? 6));
  const maxSecs = Math.max(5, Math.min(120, options.maxDurationSecs ?? 45));
  const cols = Math.max(40, Math.min(140, cast.width || 80));
  const rows = Math.max(12, Math.min(48, cast.height || 24));

  const cellW = 7;
  const cellH = 14;
  const padX = 12;
  const padY = 12;
  const width = cols * cellW + padX * 2;
  const height = rows * cellH + padY * 2 + 16; // +16px footer watermark bar

  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("Canvas 2D context unavailable");
  }

  const outputEvents = cast.events.filter((e) => e[1] === "o");
  const totalDur = Math.min(maxSecs, outputEvents.length > 0 ? outputEvents[outputEvents.length - 1][0] : 1);
  const step = 1 / fps;
  const totalSteps = Math.max(1, Math.min(300, Math.ceil(totalDur * fps) + 1));

  // Lightweight ANSI-aware virtual screen buffer for crisp frame rendering
  const screen: string[] = [""];
  const pushChunk = (raw: string) => {
    const clean = raw.replace(/\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "");
    for (let i = 0; i < clean.length; i++) {
      const ch = clean[i];
      if (ch === "\n") {
        screen.push("");
        if (screen.length > rows * 4) screen.shift();
      } else if (ch === "\r") {
        screen[screen.length - 1] = "";
      } else if (ch === "\b") {
        const cur = screen[screen.length - 1];
        screen[screen.length - 1] = cur.slice(0, -1);
      } else if (ch >= " " || ch === "\t") {
        screen[screen.length - 1] += ch === "\t" ? "    " : ch;
      }
    }
  };

  const frames: GifFrame[] = [];
  let evIdx = 0;
  for (let f = 0; f < totalSteps; f++) {
    const t = Math.min(totalDur, f * step);
    while (evIdx < outputEvents.length && outputEvents[evIdx][0] <= t + 0.001) {
      pushChunk(outputEvents[evIdx][2]);
      evIdx++;
    }
    ctx.fillStyle = "#0e0e10";
    ctx.fillRect(0, 0, width, height);
    ctx.font = "12px 'JetBrains Mono', Menlo, monospace";
    ctx.textBaseline = "top";
    ctx.fillStyle = "#e5e5e7";
    const visible = screen.slice(-rows);
    for (let r = 0; r < visible.length; r++) {
      ctx.fillText(visible[r].slice(0, cols), padX, padY + r * cellH);
    }
    ctx.fillStyle = "#232328";
    ctx.fillRect(0, height - 18, width, 1);
    ctx.fillStyle = "#71717a";
    ctx.font = "10px 'JetBrains Mono', Menlo, monospace";
    ctx.fillText(`Conch Terminal Recording · ${t.toFixed(1)}s`, padX, height - 14);

    const img = ctx.getImageData(0, 0, width, height);
    frames.push({
      rgba: img.data,
      delayCs: f === totalSteps - 1 ? 150 : Math.round(100 / fps),
    });
    options.onProgress?.(Math.round(((f + 1) / totalSteps) * 70));
    if (f % 8 === 0) {
      await new Promise((r) => setTimeout(r, 0));
    }
  }

  options.onProgress?.(85);
  const gif = encodeAnimatedGif(width, height, frames);
  options.onProgress?.(100);
  return gif;
}
