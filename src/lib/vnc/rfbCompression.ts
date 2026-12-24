/**
 * High-compression RFB framebuffer rectangle decoders powered by persistent zlib streams:
 * - Zlib (encoding 6)
 * - ZRLE (encoding 16, RFC 6143 §7.7.6: 64×64 tiles, CPIXEL, Raw / Solid / Packed Palette / Plain RLE / Palette RLE)
 * - Tight (encoding 7: 4 resettable zlib streams, Fill, JPEG, Basic Copy / Palette / Gradient filters)
 */
import { Inflate, Z_SYNC_FLUSH } from "pako";

export class PersistentZlibDecoder {
  private inflator = new Inflate();
  private outChunks: Uint8Array[] = [];

  constructor() {
    this.bind();
  }

  private bind() {
    this.inflator.onData = (chunk: Uint8Array) => {
      this.outChunks.push(chunk.slice());
    };
  }

  reset(): void {
    this.inflator = new Inflate();
    this.outChunks = [];
    this.bind();
  }

  inflateSync(compressed: Uint8Array): Uint8Array {
    this.outChunks = [];
    const ok = this.inflator.push(compressed, Z_SYNC_FLUSH);
    if (!ok || this.inflator.err) {
      throw new Error(this.inflator.msg || `zlib inflate error (${this.inflator.err})`);
    }
    if (this.outChunks.length === 0) return new Uint8Array(0);
    if (this.outChunks.length === 1) return this.outChunks[0];
    let total = 0;
    for (const c of this.outChunks) total += c.length;
    const merged = new Uint8Array(total);
    let offset = 0;
    for (const c of this.outChunks) {
      merged.set(c, offset);
      offset += c.length;
    }
    return merged;
  }
}

export type RectDecodeResult =
  | { status: "need_more" }
  | { status: "ok"; nextPos: number }
  | { status: "error"; message: string };

/** TightVNC compact length (1 to 3 bytes, 7 bits per byte, MSB = continuation). */
export function readCompactLength(buf: Uint8Array, pos: number): { length: number; nextPos: number } | null {
  if (pos >= buf.length) return null;
  let b = buf[pos++];
  let len = b & 0x7f;
  if (b & 0x80) {
    if (pos >= buf.length) return null;
    b = buf[pos++];
    len |= (b & 0x7f) << 7;
    if (b & 0x80) {
      if (pos >= buf.length) return null;
      b = buf[pos++];
      len |= b << 14;
    }
  }
  return { length: len, nextPos: pos };
}

/** Paint little-endian 32bpp BGRX pixel buffer onto Canvas2D. */
function paintBgrxRect(
  ctx: CanvasRenderingContext2D | null,
  pixels: Uint8Array,
  rx: number,
  ry: number,
  rw: number,
  rh: number,
): void {
  if (!ctx || rw <= 0 || rh <= 0) return;
  const img = ctx.createImageData(rw, rh);
  const dst = img.data;
  const count = Math.min(rw * rh * 4, pixels.length & ~3);
  for (let p = 0; p < count; p += 4) {
    dst[p] = pixels[p + 2];
    dst[p + 1] = pixels[p + 1];
    dst[p + 2] = pixels[p];
    dst[p + 3] = 255;
  }
  ctx.putImageData(img, rx, ry);
}

/** Decode Zlib (encoding 6): u32 compressed length + zlib-compressed BGRX pixels. */
export function decodeZlibRect(
  buf: Uint8Array,
  pos: number,
  rx: number,
  ry: number,
  rw: number,
  rh: number,
  zlib: PersistentZlibDecoder,
  ctx: CanvasRenderingContext2D | null,
): RectDecodeResult {
  if (pos + 4 > buf.length) return { status: "need_more" };
  const dv = new DataView(buf.buffer, buf.byteOffset + pos, 4);
  const compLen = dv.getUint32(0);
  if (pos + 4 + compLen > buf.length) return { status: "need_more" };
  try {
    const raw = zlib.inflateSync(buf.subarray(pos + 4, pos + 4 + compLen));
    paintBgrxRect(ctx, raw, rx, ry, rw, rh);
    return { status: "ok", nextPos: pos + 4 + compLen };
  } catch (err) {
    return { status: "error", message: `RFB Zlib decode failed: ${String(err)}` };
  }
}

/**
 * Decode ZRLE (encoding 16, RFC 6143 §7.7.6) for 32bpp depth-24 little-endian BGRX (3-byte CPIXEL [B,G,R]).
 */
export function decodeZrleRect(
  buf: Uint8Array,
  pos: number,
  rx: number,
  ry: number,
  rw: number,
  rh: number,
  zrle: PersistentZlibDecoder,
  ctx: CanvasRenderingContext2D | null,
): RectDecodeResult {
  if (pos + 4 > buf.length) return { status: "need_more" };
  const dv = new DataView(buf.buffer, buf.byteOffset + pos, 4);
  const compLen = dv.getUint32(0);
  if (pos + 4 + compLen > buf.length) return { status: "need_more" };

  let data: Uint8Array;
  try {
    data = zrle.inflateSync(buf.subarray(pos + 4, pos + 4 + compLen));
  } catch (err) {
    return { status: "error", message: `RFB ZRLE inflate failed: ${String(err)}` };
  }

  let off = 0;
  for (let ty = 0; ty < rh; ty += 64) {
    const th = Math.min(64, rh - ty);
    for (let tx = 0; tx < rw; tx += 64) {
      const tw = Math.min(64, rw - tx);
      if (off >= data.length) {
        return { status: "error", message: "RFB ZRLE stream truncated inside tile header" };
      }
      const sub = data[off++];
      const pixelCount = tw * th;

      if (sub === 0) {
        // Raw CPIXEL tile (3 bytes per pixel: B, G, R)
        const need = pixelCount * 3;
        if (off + need > data.length) {
          return { status: "error", message: "RFB ZRLE raw tile truncated" };
        }
        if (ctx) {
          const img = ctx.createImageData(tw, th);
          const dst = img.data;
          for (let i = 0; i < pixelCount; i++) {
            const si = off + i * 3;
            const di = i * 4;
            dst[di] = data[si + 2];
            dst[di + 1] = data[si + 1];
            dst[di + 2] = data[si];
            dst[di + 3] = 255;
          }
          ctx.putImageData(img, rx + tx, ry + ty);
        }
        off += need;
      } else if (sub === 1) {
        // Solid fill tile (1 CPIXEL)
        if (off + 3 > data.length) {
          return { status: "error", message: "RFB ZRLE solid tile truncated" };
        }
        const b = data[off++];
        const g = data[off++];
        const r = data[off++];
        if (ctx) {
          ctx.fillStyle = `rgb(${r},${g},${b})`;
          ctx.fillRect(rx + tx, ry + ty, tw, th);
        }
      } else if (sub >= 2 && sub <= 16) {
        // Packed palette tile
        const palSize = sub;
        if (off + palSize * 3 > data.length) {
          return { status: "error", message: "RFB ZRLE palette truncated" };
        }
        const pal = data.subarray(off, off + palSize * 3);
        off += palSize * 3;
        const bpp = palSize === 2 ? 1 : palSize <= 4 ? 2 : 4;
        const mask = (1 << bpp) - 1;
        const img = ctx ? ctx.createImageData(tw, th) : null;
        const dst = img?.data;
        for (let row = 0; row < th; row++) {
          let bitBuf = 0;
          let bitsLeft = 0;
          for (let col = 0; col < tw; col++) {
            if (bitsLeft === 0) {
              if (off >= data.length) {
                return { status: "error", message: "RFB ZRLE packed pixels truncated" };
              }
              bitBuf = data[off++];
              bitsLeft = 8;
            }
            bitsLeft -= bpp;
            const idx = (bitBuf >> bitsLeft) & mask;
            if (dst && idx < palSize) {
              const di = (row * tw + col) * 4;
              const pi = idx * 3;
              dst[di] = pal[pi + 2];
              dst[di + 1] = pal[pi + 1];
              dst[di + 2] = pal[pi];
              dst[di + 3] = 255;
            }
          }
        }
        if (ctx && img) ctx.putImageData(img, rx + tx, ry + ty);
      } else if (sub === 128) {
        // Plain RLE
        const img = ctx ? ctx.createImageData(tw, th) : null;
        const dst = img?.data;
        let written = 0;
        while (written < pixelCount) {
          if (off + 4 > data.length) {
            return { status: "error", message: "RFB ZRLE plain RLE truncated" };
          }
          const b = data[off++];
          const g = data[off++];
          const r = data[off++];
          let runLen = 1;
          let byte = 255;
          while (byte === 255) {
            if (off >= data.length) {
              return { status: "error", message: "RFB ZRLE run length truncated" };
            }
            byte = data[off++];
            runLen += byte;
          }
          const end = Math.min(pixelCount, written + runLen);
          if (dst) {
            for (let i = written; i < end; i++) {
              const di = i * 4;
              dst[di] = r;
              dst[di + 1] = g;
              dst[di + 2] = b;
              dst[di + 3] = 255;
            }
          }
          written = end;
        }
        if (ctx && img) ctx.putImageData(img, rx + tx, ry + ty);
      } else if (sub >= 130) {
        // Palette RLE
        const palSize = sub - 128;
        if (off + palSize * 3 > data.length) {
          return { status: "error", message: "RFB ZRLE palette RLE table truncated" };
        }
        const pal = data.subarray(off, off + palSize * 3);
        off += palSize * 3;
        const img = ctx ? ctx.createImageData(tw, th) : null;
        const dst = img?.data;
        let written = 0;
        while (written < pixelCount) {
          if (off >= data.length) {
            return { status: "error", message: "RFB ZRLE palette RLE data truncated" };
          }
          const code = data[off++];
          const idx = code & 0x7f;
          let runLen = 1;
          if (code & 0x80) {
            let byte = 255;
            while (byte === 255) {
              if (off >= data.length) {
                return { status: "error", message: "RFB ZRLE palette RLE length truncated" };
              }
              byte = data[off++];
              runLen += byte;
            }
          }
          const end = Math.min(pixelCount, written + runLen);
          if (dst && idx < palSize) {
            const pi = idx * 3;
            const r = pal[pi + 2];
            const g = pal[pi + 1];
            const b = pal[pi];
            for (let i = written; i < end; i++) {
              const di = i * 4;
              dst[di] = r;
              dst[di + 1] = g;
              dst[di + 2] = b;
              dst[di + 3] = 255;
            }
          }
          written = end;
        }
        if (ctx && img) ctx.putImageData(img, rx + tx, ry + ty);
      } else {
        return { status: "error", message: `Unsupported RFB ZRLE subencoding ${sub}` };
      }
    }
  }
  return { status: "ok", nextPos: pos + 4 + compLen };
}

function paintRgb24Rect(
  ctx: CanvasRenderingContext2D | null,
  rgb: Uint8Array,
  rx: number,
  ry: number,
  rw: number,
  rh: number,
): void {
  if (!ctx || rw <= 0 || rh <= 0) return;
  const img = ctx.createImageData(rw, rh);
  const dst = img.data;
  const pixels = Math.min(rw * rh, Math.floor(rgb.length / 3));
  for (let i = 0; i < pixels; i++) {
    const si = i * 3;
    const di = i * 4;
    dst[di] = rgb[si];
    dst[di + 1] = rgb[si + 1];
    dst[di + 2] = rgb[si + 2];
    dst[di + 3] = 255;
  }
  ctx.putImageData(img, rx, ry);
}

/**
 * Decode Tight (encoding 7, TightVNC/TigerVNC standard) for 32bpp depth-24 true-color
 * (3-byte TPIXEL [R, G, B]).
 */
export function decodeTightRect(
  buf: Uint8Array,
  pos: number,
  rx: number,
  ry: number,
  rw: number,
  rh: number,
  streams: [PersistentZlibDecoder, PersistentZlibDecoder, PersistentZlibDecoder, PersistentZlibDecoder],
  ctx: CanvasRenderingContext2D | null,
): RectDecodeResult {
  if (pos >= buf.length) return { status: "need_more" };
  const compCtl = buf[pos++];
  const compType = compCtl >> 4;

  // Determine exact byte length BEFORE mutating zlib stream state so `need_more` is 100% atomic!
  if (compType === 0x08) {
    // FillCompression: 3-byte TPIXEL [R, G, B]
    if (pos + 3 > buf.length) return { status: "need_more" };
    for (let i = 0; i < 4; i++) {
      if (compCtl & (1 << i)) streams[i].reset();
    }
    const r = buf[pos++];
    const g = buf[pos++];
    const b = buf[pos++];
    if (ctx && rw > 0 && rh > 0) {
      ctx.fillStyle = `rgb(${r},${g},${b})`;
      ctx.fillRect(rx, ry, rw, rh);
    }
    return { status: "ok", nextPos: pos };
  }

  if (compType === 0x09) {
    // JpegCompression: compact length + JPEG image
    const cl = readCompactLength(buf, pos);
    if (!cl) return { status: "need_more" };
    if (cl.nextPos + cl.length > buf.length) return { status: "need_more" };
    for (let i = 0; i < 4; i++) {
      if (compCtl & (1 << i)) streams[i].reset();
    }
    const jpegBytes = buf.slice(cl.nextPos, cl.nextPos + cl.length);
    if (ctx && rw > 0 && rh > 0 && typeof Blob !== "undefined") {
      const blob = new Blob([jpegBytes], { type: "image/jpeg" });
      if (typeof createImageBitmap === "function") {
        void createImageBitmap(blob)
          .then((bmp) => {
            ctx.drawImage(bmp, rx, ry, rw, rh);
            bmp.close();
          })
          .catch(() => {});
      }
    }
    return { status: "ok", nextPos: cl.nextPos + cl.length };
  }

  if (compType > 0x07) {
    return { status: "error", message: `Unsupported Tight compression control 0x${compCtl.toString(16)}` };
  }

  // BasicCompression (0x00..0x07)
  const streamId = (compCtl >> 4) & 0x03;
  const readFilter = (compCtl & 0x40) !== 0;
  let filterId = 0;
  if (readFilter) {
    if (pos >= buf.length) return { status: "need_more" };
    filterId = buf[pos++];
  }

  let palette: Uint8Array | null = null;
  let paletteColors = 0;
  let uncompressedSize = 0;

  if (filterId === 0 || filterId === 2) {
    // CopyFilter or GradientFilter: 3 bytes per TPIXEL
    uncompressedSize = rw * rh * 3;
  } else if (filterId === 1) {
    // PaletteFilter
    if (pos >= buf.length) return { status: "need_more" };
    paletteColors = buf[pos++] + 1;
    const palBytes = paletteColors * 3;
    if (pos + palBytes > buf.length) return { status: "need_more" };
    palette = buf.subarray(pos, pos + palBytes);
    pos += palBytes;
    uncompressedSize = paletteColors === 2 ? Math.ceil(rw / 8) * rh : rw * rh;
  } else {
    return { status: "error", message: `Unsupported Tight filter ${filterId}` };
  }

  let payloadSlice: Uint8Array;
  let isCompressed = false;
  let nextPos = pos;

  if (uncompressedSize < 12) {
    if (pos + uncompressedSize > buf.length) return { status: "need_more" };
    payloadSlice = buf.subarray(pos, pos + uncompressedSize);
    nextPos = pos + uncompressedSize;
  } else {
    const cl = readCompactLength(buf, pos);
    if (!cl) return { status: "need_more" };
    if (cl.nextPos + cl.length > buf.length) return { status: "need_more" };
    payloadSlice = buf.subarray(cl.nextPos, cl.nextPos + cl.length);
    nextPos = cl.nextPos + cl.length;
    isCompressed = true;
  }

  // All bytes are present — safe to apply resets and inflate atomically!
  for (let i = 0; i < 4; i++) {
    if (compCtl & (1 << i)) streams[i].reset();
  }

  let decoded: Uint8Array;
  if (isCompressed) {
    try {
      decoded = streams[streamId].inflateSync(payloadSlice);
    } catch (err) {
      return { status: "error", message: `RFB Tight zlib stream #${streamId} failed: ${String(err)}` };
    }
  } else {
    decoded = payloadSlice;
  }

  if (filterId === 0) {
    paintRgb24Rect(ctx, decoded, rx, ry, rw, rh);
  } else if (filterId === 1 && palette) {
    if (ctx && rw > 0 && rh > 0) {
      const img = ctx.createImageData(rw, rh);
      const dst = img.data;
      if (paletteColors === 2) {
        const rowBytes = Math.ceil(rw / 8);
        for (let y = 0; y < rh; y++) {
          for (let x = 0; x < rw; x++) {
            const bit = (decoded[y * rowBytes + (x >> 3)] >> (7 - (x & 7))) & 1;
            const pi = bit * 3;
            const di = (y * rw + x) * 4;
            dst[di] = palette[pi];
            dst[di + 1] = palette[pi + 1];
            dst[di + 2] = palette[pi + 2];
            dst[di + 3] = 255;
          }
        }
      } else {
        const total = Math.min(rw * rh, decoded.length);
        for (let i = 0; i < total; i++) {
          const idx = decoded[i];
          const pi = idx < paletteColors ? idx * 3 : 0;
          const di = i * 4;
          dst[di] = palette[pi];
          dst[di + 1] = palette[pi + 1];
          dst[di + 2] = palette[pi + 2];
          dst[di + 3] = 255;
        }
      }
      ctx.putImageData(img, rx, ry);
    }
  } else if (filterId === 2) {
    // Gradient filter reconstruction
    if (ctx && rw > 0 && rh > 0) {
      const rgb = new Uint8Array(rw * rh * 3);
      for (let y = 0; y < rh; y++) {
        for (let x = 0; x < rw; x++) {
          const base = (y * rw + x) * 3;
          for (let c = 0; c < 3; c++) {
            const left = x > 0 ? rgb[base - 3 + c] : 0;
            const top = y > 0 ? rgb[base - rw * 3 + c] : 0;
            const topLeft = x > 0 && y > 0 ? rgb[base - rw * 3 - 3 + c] : 0;
            const pred = Math.max(0, Math.min(255, left + top - topLeft));
            rgb[base + c] = (pred + (decoded[base + c] ?? 0)) & 0xff;
          }
        }
      }
      paintRgb24Rect(ctx, rgb, rx, ry, rw, rh);
    }
  }

  return { status: "ok", nextPos };
}
