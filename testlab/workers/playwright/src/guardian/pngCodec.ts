import { deflateSync, inflateSync } from "node:zlib";

export interface DecodedPngImage {
  readonly width: number;
  readonly height: number;
  readonly data: Uint8Array;
}

const PNG_SIGNATURE = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) !== 0 ? (c >>> 1) ^ 0xedb88320 : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

export function computePngCrc32(typeBytes: Uint8Array, dataBytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (let i = 0; i < typeBytes.length; i += 1) {
    crc = (crc >>> 8) ^ CRC32_TABLE[(crc ^ typeBytes[i]!) & 0xff]!;
  }
  for (let i = 0; i < dataBytes.length; i += 1) {
    crc = (crc >>> 8) ^ CRC32_TABLE[(crc ^ dataBytes[i]!) & 0xff]!;
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function readUInt32BE(bytes: Uint8Array, offset: number): number {
  return (
    ((bytes[offset]! << 24) |
      (bytes[offset + 1]! << 16) |
      (bytes[offset + 2]! << 8) |
      bytes[offset + 3]!) >>>
    0
  );
}

function readUInt16BE(bytes: Uint8Array, offset: number): number {
  return ((bytes[offset]! << 8) | bytes[offset + 1]!) >>> 0;
}

function paethPredictor(a: number, b: number, c: number): number {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  if (pa <= pb && pa <= pc) return a;
  if (pb <= pc) return b;
  return c;
}

function samplesPerPixelForColorType(colorType: number): number {
  switch (colorType) {
    case 0: // Grayscale
      return 1;
    case 2: // RGB
      return 3;
    case 3: // Indexed palette
      return 1;
    case 4: // Grayscale + Alpha
      return 2;
    case 6: // RGBA
      return 4;
    default:
      throw new Error(`Unsupported PNG colorType: ${colorType}`);
  }
}

function scaleBitSampleTo8Bit(value: number, bitDepth: number): number {
  switch (bitDepth) {
    case 1:
      return value ? 255 : 0;
    case 2:
      return value * 85;
    case 4:
      return value * 17;
    case 8:
      return value & 0xff;
    case 16:
      return (value >>> 8) & 0xff;
    default:
      throw new Error(`Unsupported PNG bitDepth: ${bitDepth}`);
  }
}

function extractRowSamples(
  scanline: Uint8Array,
  sampleCount: number,
  bitDepth: number,
): Uint16Array {
  const out = new Uint16Array(sampleCount);
  if (bitDepth === 8) {
    for (let i = 0; i < sampleCount; i += 1) {
      out[i] = scanline[i]!;
    }
    return out;
  }
  if (bitDepth === 16) {
    for (let i = 0; i < sampleCount; i += 1) {
      out[i] = readUInt16BE(scanline, i * 2);
    }
    return out;
  }
  if (bitDepth === 1 || bitDepth === 2 || bitDepth === 4) {
    const samplesPerByte = 8 / bitDepth;
    const mask = (1 << bitDepth) - 1;
    for (let i = 0; i < sampleCount; i += 1) {
      const byteIdx = Math.floor(i / samplesPerByte);
      const shift = 8 - bitDepth * ((i % samplesPerByte) + 1);
      out[i] = (scanline[byteIdx]! >>> shift) & mask;
    }
    return out;
  }
  throw new Error(`Unsupported PNG bitDepth: ${bitDepth}`);
}

const ADAM7_PASSES: ReadonlyArray<{
  readonly x0: number;
  readonly dx: number;
  readonly y0: number;
  readonly dy: number;
}> = [
  { x0: 0, dx: 8, y0: 0, dy: 8 },
  { x0: 4, dx: 8, y0: 0, dy: 8 },
  { x0: 0, dx: 4, y0: 4, dy: 8 },
  { x0: 2, dx: 4, y0: 0, dy: 4 },
  { x0: 0, dx: 2, y0: 2, dy: 4 },
  { x0: 1, dx: 2, y0: 0, dy: 2 },
  { x0: 0, dx: 1, y0: 1, dy: 2 },
];

/**
 * Pure-Node RGBA PNG decoder using `node:zlib` (`Ruling P3-R4`).
 * Supports 1/2/4/8/16-bit Grayscale, RGB, Indexed Palette (`PLTE`+`tRNS`), Grayscale+Alpha, RGBA,
 * all 5 PNG scanline filters (None, Sub, Up, Average, Paeth), and non-interlaced + Adam7 PNGs.
 */
export function decodePngRgba(buffer: Uint8Array | Buffer): DecodedPngImage {
  const bytes =
    buffer instanceof Uint8Array
      ? buffer
      : new Uint8Array(buffer);

  if (bytes.length < 33) {
    throw new Error("Invalid PNG buffer: too short.");
  }
  for (let i = 0; i < PNG_SIGNATURE.length; i += 1) {
    if (bytes[i] !== PNG_SIGNATURE[i]) {
      throw new Error("Invalid PNG buffer: signature mismatch.");
    }
  }

  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = 0;
  let interlaceMethod = 0;
  let seenIhdr = false;
  let seenIend = false;
  let palette: Uint8Array | null = null;
  let trns: Uint8Array | null = null;
  const idatChunks: Buffer[] = [];

  let offset = 8;
  while (offset + 8 <= bytes.length) {
    const chunkLen = readUInt32BE(bytes, offset);
    const typeBytes = bytes.subarray(offset + 4, offset + 8);
    const type = String.fromCharCode(
      typeBytes[0]!,
      typeBytes[1]!,
      typeBytes[2]!,
      typeBytes[3]!,
    );
    const dataStart = offset + 8;
    const dataEnd = dataStart + chunkLen;
    if (dataEnd + 4 > bytes.length) {
      throw new Error(`Invalid PNG buffer: truncated chunk '${type}'.`);
    }
    const chunkData = bytes.subarray(dataStart, dataEnd);
    const expectedCrc = readUInt32BE(bytes, dataEnd);
    const actualCrc = computePngCrc32(typeBytes, chunkData);
    if (actualCrc !== expectedCrc) {
      throw new Error(`Invalid PNG buffer: CRC32 mismatch in chunk '${type}'.`);
    }

    if (type === "IHDR") {
      if (chunkLen < 13) {
        throw new Error("Invalid PNG IHDR length.");
      }
      width = readUInt32BE(chunkData, 0);
      height = readUInt32BE(chunkData, 4);
      bitDepth = chunkData[8]!;
      colorType = chunkData[9]!;
      const compressionMethod = chunkData[10]!;
      const filterMethod = chunkData[11]!;
      interlaceMethod = chunkData[12]!;
      if (width <= 0 || height <= 0) {
        throw new Error(`Invalid PNG dimensions ${width}x${height}.`);
      }
      if (compressionMethod !== 0 || filterMethod !== 0) {
        throw new Error(
          `Unsupported PNG compression (${compressionMethod}) or filter (${filterMethod}).`,
        );
      }
      if (interlaceMethod !== 0 && interlaceMethod !== 1) {
        throw new Error(`Unsupported PNG interlaceMethod (${interlaceMethod}).`);
      }
      seenIhdr = true;
    } else if (type === "PLTE") {
      palette = chunkData;
    } else if (type === "tRNS") {
      trns = chunkData;
    } else if (type === "IDAT") {
      idatChunks.push(Buffer.from(chunkData.buffer, chunkData.byteOffset, chunkData.byteLength));
    } else if (type === "IEND") {
      seenIend = true;
      break;
    }

    offset = dataEnd + 4;
  }

  if (!seenIhdr || !seenIend || idatChunks.length === 0) {
    throw new Error("Invalid PNG buffer: missing IHDR, IDAT, or IEND.");
  }

  if (colorType === 3 && (!palette || palette.length < 3)) {
    throw new Error("Invalid indexed PNG: missing PLTE chunk.");
  }

  const decompressed = inflateSync(Buffer.concat(idatChunks));
  const spp = samplesPerPixelForColorType(colorType);
  const bpp = Math.max(1, Math.ceil((spp * bitDepth) / 8));
  const rgba = new Uint8Array(width * height * 4);

  const trnsGray = colorType === 0 && trns && trns.length >= 2 ? readUInt16BE(trns, 0) : -1;
  const trnsRgb =
    colorType === 2 && trns && trns.length >= 6
      ? [readUInt16BE(trns, 0), readUInt16BE(trns, 2), readUInt16BE(trns, 4)]
      : null;

  const passes =
    interlaceMethod === 0
      ? [{ x0: 0, dx: 1, y0: 0, dy: 1 }]
      : ADAM7_PASSES;

  let rawCursor = 0;

  for (const pass of passes) {
    if (pass.x0 >= width || pass.y0 >= height) {
      continue;
    }
    const passWidth = Math.ceil((width - pass.x0) / pass.dx);
    const passHeight = Math.ceil((height - pass.y0) / pass.dy);
    const rowBytes = Math.ceil((passWidth * spp * bitDepth) / 8);
    let prevRow = new Uint8Array(rowBytes);

    for (let py = 0; py < passHeight; py += 1) {
      if (rawCursor + 1 + rowBytes > decompressed.length) {
        throw new Error("Invalid PNG IDAT stream: unexpected end of decompressed scanlines.");
      }
      const filterType = decompressed[rawCursor]!;
      rawCursor += 1;
      const recon = new Uint8Array(rowBytes);

      for (let i = 0; i < rowBytes; i += 1) {
        const rawByte = decompressed[rawCursor + i]!;
        const left = i >= bpp ? recon[i - bpp]! : 0;
        const up = prevRow[i]!;
        const upLeft = i >= bpp ? prevRow[i - bpp]! : 0;

        switch (filterType) {
          case 0: // None
            recon[i] = rawByte;
            break;
          case 1: // Sub
            recon[i] = (rawByte + left) & 0xff;
            break;
          case 2: // Up
            recon[i] = (rawByte + up) & 0xff;
            break;
          case 3: // Average
            recon[i] = (rawByte + ((left + up) >>> 1)) & 0xff;
            break;
          case 4: // Paeth
            recon[i] = (rawByte + paethPredictor(left, up, upLeft)) & 0xff;
            break;
          default:
            throw new Error(`Invalid PNG scanline filter type: ${filterType}`);
        }
      }

      rawCursor += rowBytes;
      prevRow = recon;

      const samples = extractRowSamples(recon, passWidth * spp, bitDepth);
      const dstY = pass.y0 + py * pass.dy;

      for (let px = 0; px < passWidth; px += 1) {
        const dstX = pass.x0 + px * pass.dx;
        const dstIdx = (dstY * width + dstX) * 4;

        if (colorType === 6) {
          const base = px * 4;
          rgba[dstIdx] = scaleBitSampleTo8Bit(samples[base]!, bitDepth);
          rgba[dstIdx + 1] = scaleBitSampleTo8Bit(samples[base + 1]!, bitDepth);
          rgba[dstIdx + 2] = scaleBitSampleTo8Bit(samples[base + 2]!, bitDepth);
          rgba[dstIdx + 3] = scaleBitSampleTo8Bit(samples[base + 3]!, bitDepth);
        } else if (colorType === 2) {
          const base = px * 3;
          const sr = samples[base]!;
          const sg = samples[base + 1]!;
          const sb = samples[base + 2]!;
          rgba[dstIdx] = scaleBitSampleTo8Bit(sr, bitDepth);
          rgba[dstIdx + 1] = scaleBitSampleTo8Bit(sg, bitDepth);
          rgba[dstIdx + 2] = scaleBitSampleTo8Bit(sb, bitDepth);
          rgba[dstIdx + 3] =
            trnsRgb && sr === trnsRgb[0] && sg === trnsRgb[1] && sb === trnsRgb[2] ? 0 : 255;
        } else if (colorType === 0) {
          const sg = samples[px]!;
          const g8 = scaleBitSampleTo8Bit(sg, bitDepth);
          rgba[dstIdx] = g8;
          rgba[dstIdx + 1] = g8;
          rgba[dstIdx + 2] = g8;
          rgba[dstIdx + 3] = trnsGray >= 0 && sg === trnsGray ? 0 : 255;
        } else if (colorType === 4) {
          const base = px * 2;
          const g8 = scaleBitSampleTo8Bit(samples[base]!, bitDepth);
          rgba[dstIdx] = g8;
          rgba[dstIdx + 1] = g8;
          rgba[dstIdx + 2] = g8;
          rgba[dstIdx + 3] = scaleBitSampleTo8Bit(samples[base + 1]!, bitDepth);
        } else if (colorType === 3) {
          const palIndex = samples[px]!;
          const palOffset = palIndex * 3;
          if (!palette || palOffset + 2 >= palette.length) {
            rgba[dstIdx] = 0;
            rgba[dstIdx + 1] = 0;
            rgba[dstIdx + 2] = 0;
            rgba[dstIdx + 3] = 0;
          } else {
            rgba[dstIdx] = palette[palOffset]!;
            rgba[dstIdx + 1] = palette[palOffset + 1]!;
            rgba[dstIdx + 2] = palette[palOffset + 2]!;
            rgba[dstIdx + 3] = trns && palIndex < trns.length ? trns[palIndex]! : 255;
          }
        }
      }
    }
  }

  return { width, height, data: rgba };
}

function writeChunk(type: string, payload: Uint8Array): Buffer {
  const typeBytes = Buffer.from(type, "ascii");
  const out = Buffer.allocUnsafe(12 + payload.length);
  out.writeUInt32BE(payload.length, 0);
  typeBytes.copy(out, 4);
  Buffer.from(payload.buffer, payload.byteOffset, payload.byteLength).copy(out, 8);
  const crc = computePngCrc32(typeBytes, payload);
  out.writeUInt32BE(crc, 8 + payload.length);
  return out;
}

/**
 * Pure-Node 8-bit RGBA PNG encoder using `node:zlib` (`Ruling P3-R4`).
 */
export function encodePngRgba(image: DecodedPngImage): Buffer {
  const { width, height, data } = image;
  if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0) {
    throw new Error(`Invalid PNG encode dimensions: ${width}x${height}`);
  }
  const expectedLength = width * height * 4;
  if (data.length !== expectedLength) {
    throw new Error(
      `Invalid RGBA buffer length: expected ${expectedLength}, received ${data.length}`,
    );
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // 8-bit
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0; // deflate
  ihdr[11] = 0; // standard filter set
  ihdr[12] = 0; // non-interlaced

  const stride = width * 4;
  const rawScanlines = Buffer.allocUnsafe(height * (1 + stride));
  for (let y = 0; y < height; y += 1) {
    const dstOffset = y * (1 + stride);
    rawScanlines[dstOffset] = 0; // Filter type 0 (None)
    rawScanlines.set(data.subarray(y * stride, (y + 1) * stride), dstOffset + 1);
  }

  const compressed = deflateSync(rawScanlines);

  return Buffer.concat([
    Buffer.from(PNG_SIGNATURE),
    writeChunk("IHDR", ihdr),
    writeChunk("IDAT", compressed),
    writeChunk("IEND", new Uint8Array(0)),
  ]);
}

export function cropPngRgba(
  image: DecodedPngImage,
  clip: { readonly x: number; readonly y: number; readonly width: number; readonly height: number },
): DecodedPngImage {
  const x0 = Math.max(0, Math.min(image.width, Math.floor(clip.x)));
  const y0 = Math.max(0, Math.min(image.height, Math.floor(clip.y)));
  const x1 = Math.max(x0, Math.min(image.width, Math.ceil(clip.x + clip.width)));
  const y1 = Math.max(y0, Math.min(image.height, Math.ceil(clip.y + clip.height)));
  const cropW = Math.max(1, x1 - x0);
  const cropH = Math.max(1, y1 - y0);
  const safeX0 = Math.min(x0, Math.max(0, image.width - cropW));
  const safeY0 = Math.min(y0, Math.max(0, image.height - cropH));

  const out = new Uint8Array(cropW * cropH * 4);
  for (let row = 0; row < cropH; row += 1) {
    const srcStart = ((safeY0 + row) * image.width + safeX0) * 4;
    const srcEnd = srcStart + cropW * 4;
    out.set(image.data.subarray(srcStart, srcEnd), row * cropW * 4);
  }
  return { width: cropW, height: cropH, data: out };
}
