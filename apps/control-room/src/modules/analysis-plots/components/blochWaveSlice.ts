import type { ComplexModeSlice2D } from "@/shared/domain/analysis/modeDiagnostics";

export type BlochPeriods = 1 | 3 | 6;
type Wavevector = readonly [number, number, number];

// Limit simultaneous complex and scalar playback buffers on larger grids.
const MAX_SAMPLES = 600_000;

export function blochDisplay(slice: ComplexModeSlice2D, k: Wavevector) {
  const x = k[0] * (slice.uMax - slice.uMin);
  const y = k[1] * (slice.vMax - slice.vMin);
  const options = ([1, 3, 6] as const).filter(n => n === 1 || n * n * slice.nu * slice.nv <= MAX_SAMPLES);
  const preferred: BlochPeriods = Math.max(Math.abs(x), Math.abs(y)) < 2 * Math.PI / 3 - 1e-10 ? 6 : 3;
  return {
    options,
    defaultPeriods: options.includes(preferred) ? preferred : options[options.length - 1],
    wavelengthUm: (2 * Math.PI * 1e6) / Math.hypot(k[0], k[1]),
    phaseXDeg: Math.round((-x * 180) / Math.PI),
    phaseYDeg: Math.round((-y * 180) / Math.PI),
  };
}

/** The saved vector already includes exp(-i k·r). Only translate by lattice vectors. */
export function repeatBlochSlice(
  slice: ComplexModeSlice2D,
  k: Wavevector,
  periods: BlochPeriods,
): ComplexModeSlice2D {
  if (periods === 1 || slice.plane !== "xy") return slice;
  const { nu: nx, nv: ny, vector: src } = slice;
  const nu = nx * periods;
  const nv = ny * periods;
  const width = slice.uMax - slice.uMin;
  const height = slice.vMax - slice.vMin;
  const origin = Math.floor(periods / 2);
  const uMin = slice.uMin - origin * width;
  const vMin = slice.vMin - origin * height;
  const occupancyMask = new Uint8Array(nu * nv);
  const zeros = () => new Float64Array(nu * nv);
  const vector = { reX: zeros(), imX: zeros(), reY: zeros(), imY: zeros(), reZ: zeros(), imZ: zeros() };
  const axes = [["reX", "imX"], ["reY", "imY"], ["reZ", "imZ"]] as const;
  for (let row = 0; row < periods; row++) {
    for (let col = 0; col < periods; col++) {
      const phase = -(k[0] * (col - origin) * width + k[1] * (row - origin) * height);
      const c = Math.cos(phase);
      const s = Math.sin(phase);
      const offset = row * ny * nu + col * nx;
      for (let y = 0; y < ny; y++) {
        const input = y * nx;
        const output = offset + y * nu;
        occupancyMask.set(slice.occupancyMask.subarray(input, input + nx), output);
        for (const [real, imag] of axes) {
          const re = src[real], im = src[imag], dstRe = vector[real], dstIm = vector[imag];
          for (let x = 0; x < nx; x++) {
            const a = re[input + x];
            const b = im[input + x];
            dstRe[output + x] = c * a - s * b;
            dstIm[output + x] = s * a + c * b;
          }
        }
      }
    }
  }
  return {
    ...slice, nu, nv, vector, occupancyMask, uMin, vMin,
    uMax: uMin + periods * width, vMax: vMin + periods * height,
  };
}
