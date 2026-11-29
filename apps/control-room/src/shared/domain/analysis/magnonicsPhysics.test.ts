import { describe, expect, it } from "vitest";

import {
  buildDispersionGrid2D,
  computeNonReciprocityShift,
  createDispersionGrid2DFromData,
  DEFAULT_GAMMA_GHZ_PER_T,
  DEFAULT_PERMALLOY_PARAMS,
  detectCaustics,
  evalDispersionGradAndVg,
  evalIfcCurvature,
  evalKalinikosSlavinFreqGHz,
  extractDispersionPath1D,
  extractIsoFrequencyContours,
  getDispersionRegimeConfig,
  MU0,
  resolveGammaGHzPerT,
  type MagnonicsMaterialParams,
} from "./magnonicsPhysics";

describe("magnonicsPhysics", () => {
  it("resolves gyromagnetic ratio in both GHz/T and rad/(s*T)", () => {
    expect(resolveGammaGHzPerT()).toBeCloseTo(DEFAULT_GAMMA_GHZ_PER_T, 5);
    expect(resolveGammaGHzPerT(28.02495)).toBeCloseTo(28.02495, 5);
    expect(resolveGammaGHzPerT(2 * Math.PI * 28.02495e9)).toBeCloseTo(28.02495, 4);
  });

  it("matches exact in-plane Kittel FMR limit at k = 0 and shows DE > FMR > BV dipolar saddle", () => {
    const params: MagnonicsMaterialParams = { ...DEFAULT_PERMALLOY_PARAMS, H0_mT: 220, d_nm: 50, D_int_mJpm2: 0 };
    const H0_T = 0.22;
    const expectedKittel = DEFAULT_GAMMA_GHZ_PER_T * Math.sqrt(H0_T * (H0_T + MU0 * params.Ms));

    const fKittel = evalKalinikosSlavinFreqGHz(0, 0, params, 0, "dipolar_saddle");
    expect(fKittel).toBeCloseTo(expectedKittel, 4);

    // Damon-Eshbach (k_y != 0, k_z = 0) rises above Kittel
    const fDE = evalKalinikosSlavinFreqGHz(0, 3.0, params, 0, "dipolar_saddle");
    expect(fDE).toBeGreaterThan(fKittel + 0.5);

    // Backward Volume (k_z != 0, k_y = 0) dips below Kittel in the dipolar regime
    const fBV = evalKalinikosSlavinFreqGHz(4.0, 0, params, 0, "dipolar_saddle");
    expect(fBV).toBeLessThan(fKittel - 0.3);

    // PSSW n=1 sits cleanly above n=0 due to exchange quantization (pi/d)^2
    const fPssw1 = evalKalinikosSlavinFreqGHz(0, 0, params, 1, "dipolar_saddle");
    expect(fPssw1).toBeGreaterThan(fKittel + 1.0);
  });

  it("evaluates isotropic exchange-wide paraboloid and OOP FVMSW bowl regimes", () => {
    const params = { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: 0 };

    // Exchange-wide regime: dipolar anisotropy diminishes as D_ex k^2 dominates at high k
    const fExZ = evalKalinikosSlavinFreqGHz(200, 0, params, 0, "exchange_wide");
    const fExY = evalKalinikosSlavinFreqGHz(0, 200, params, 0, "exchange_wide");
    const fDeepZ = evalKalinikosSlavinFreqGHz(600, 0, params, 0, "exchange_wide");
    const fDeepY = evalKalinikosSlavinFreqGHz(0, 600, params, 0, "exchange_wide");
    expect(fExZ).toBeGreaterThan(40);
    expect(fExY).toBeGreaterThan(fExZ);
    expect(fDeepZ).toBeGreaterThan(300);
    expect(Math.abs(fDeepY - fDeepZ) / fDeepZ).toBeLessThan(0.05);

    // Out-of-plane FVMSW is strictly rotationally isotropic in (kz, ky) and increases monotonically with |k|
    const fOop0 = evalKalinikosSlavinFreqGHz(0, 0, params, 0, "oop_fvmsw");
    const fOopZ = evalKalinikosSlavinFreqGHz(20, 0, params, 0, "oop_fvmsw");
    const fOopY = evalKalinikosSlavinFreqGHz(0, 20, params, 0, "oop_fvmsw");
    const fOopDiag = evalKalinikosSlavinFreqGHz(20 * Math.SQRT1_2, 20 * Math.SQRT1_2, params, 0, "oop_fvmsw");
    expect(fOopZ).toBeGreaterThan(fOop0);
    expect(fOopZ).toBeCloseTo(fOopY, 8);
    expect(fOopZ).toBeCloseTo(fOopDiag, 8);
  });

  it("produces non-zero DE group velocity at k = 0 via one-sided derivative without cusp dip", () => {
    const params = { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: 0 };
    const gradOrigin = evalDispersionGradAndVg(0, 0, params, "dipolar_saddle");
    const gradNear = evalDispersionGradAndVg(0, 0.2, params, "dipolar_saddle");

    // One-sided derivative avoids artificial central-difference cancellation to 0 at k=0!
    expect(gradOrigin.vgYKmPerS).toBeGreaterThan(2.0);
    expect(gradOrigin.vgMagKmPerS).toBeGreaterThan(2.0);
    expect(Math.abs(gradOrigin.vgYKmPerS - gradNear.vgYKmPerS)).toBeLessThan(1.5);

    // Backward volume wave at small k_z > 0 has negative df/dk_z => walk-off angle |psi| > 90 deg
    const gradBv = evalDispersionGradAndVg(2.0, 0, params, "dipolar_saddle");
    expect(gradBv.vgZKmPerS).toBeLessThan(0);
    expect(Math.abs(gradBv.walkoffDeg)).toBeGreaterThan(90);

    // Forward Damon-Eshbach wave has positive df/dk_y => walk-off angle |psi| < 10 deg
    const gradDe = evalDispersionGradAndVg(0, 2.0, params, "dipolar_saddle");
    expect(gradDe.vgYKmPerS).toBeGreaterThan(0);
    expect(Math.abs(gradDe.walkoffDeg)).toBeLessThan(5);
  });

  it("extracts iso-frequency contours cleanly with Marching Squares and detects dipolar caustics", () => {
    const params = { ...DEFAULT_PERMALLOY_PARAMS, H0_mT: 220, d_nm: 50, D_int_mJpm2: 0 };
    const grid = buildDispersionGrid2D(params, "dipolar_saddle", 44, {
      useRoiBounds: true,
      includePssw: true,
    });

    expect(grid.freqGHz.length).toBe(44 * 44);
    expect(grid.psswFreqGHz?.length).toBe(44 * 44);
    expect(grid.fMaxGHz).toBeGreaterThan(grid.fMinGHz);

    const fKittel = evalKalinikosSlavinFreqGHz(0, 0, params, 0, "dipolar_saddle");
    const contours = extractIsoFrequencyContours(grid, [fKittel - 0.15, fKittel, fKittel + 0.4]);
    expect(contours).toHaveLength(3);
    for (const c of contours) {
      expect(c.segments.length).toBeGreaterThan(8);
    }

    // Hyperbolic dipolar saddle IFC near Kittel exhibits caustic inflection points (kappa_IFC = 0)
    const caustics = detectCaustics(grid, fKittel + 0.25);
    expect(caustics.isIsotropic).toBe(false);
    expect(caustics.inflections.length).toBeGreaterThan(0);
    expect(caustics.causticConeAnglesDeg).not.toBeNull();
    expect(caustics.meanConeHalfAngleDeg!).toBeGreaterThan(0);
    expect(caustics.meanConeHalfAngleDeg!).toBeLessThan(90);
    expect(caustics.maxFocusingGain).toBeGreaterThanOrEqual(1);

    // Isotropic OOP FVMSW bowl has circular IFCs => zero curvature crossings / isotropic
    const oopGrid = buildDispersionGrid2D(params, "oop_fvmsw", 40, { useRoiBounds: true });
    const oopMid = 0.5 * (oopGrid.fMinGHz + oopGrid.fMaxGHz);
    const oopCaustics = detectCaustics(oopGrid, oopMid);
    expect(oopCaustics.isIsotropic).toBe(true);
    expect(oopCaustics.inflections).toHaveLength(0);
    expect(oopCaustics.causticConeAnglesDeg).toBeNull();
  });

  it("computes DMI frequency non-reciprocity and accurately recovers D_int from slope", () => {
    const D_true = 1.25; // mJ/m^2
    const params = { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: D_true };
    const grid = buildDispersionGrid2D(params, "dipolar_saddle", 33, { useRoiBounds: true });
    const nonRecip = computeNonReciprocityShift(grid);

    expect(nonRecip.maxAbsShiftGHz).toBeGreaterThan(0.5);
    expect(nonRecip.estimatedDintMJpm2).not.toBeNull();
    expect(nonRecip.estimatedDintMJpm2!).toBeCloseTo(D_true, 2);

    // Zero DMI gives identically zero non-reciprocity
    const symGrid = buildDispersionGrid2D(
      { ...DEFAULT_PERMALLOY_PARAMS, D_int_mJpm2: 0 },
      "dipolar_saddle",
      25,
      { useRoiBounds: true },
    );
    const symShift = computeNonReciprocityShift(symGrid);
    expect(symShift.maxAbsShiftGHz).toBeLessThan(1e-9);
    expect(symShift.estimatedDintMJpm2!).toBeCloseTo(0, 6);
  });

  it("extracts smooth 1D dispersion paths (DE, BV, angle, BZ) without k=0 group velocity drop", () => {
    const grid = buildDispersionGrid2D(DEFAULT_PERMALLOY_PARAMS, "dipolar_saddle", 36, {
      useRoiBounds: true,
      includePssw: true,
    });

    const de = extractDispersionPath1D(grid, "de", 90, 97);
    expect(de.k).toHaveLength(97);
    expect(de.fGHz).toHaveLength(97);
    expect(de.psswFGHz).toHaveLength(97);
    expect(de.vgKmPerS).toHaveLength(97);
    expect(de.lDecUm).toHaveLength(97);

    // Midpoint index 48 is k = 0: verify |v_g| does NOT drop to 0!
    const mid = 48;
    expect(de.k[mid]).toBeCloseTo(0, 6);
    expect(de.vgKmPerS[mid]!).toBeGreaterThan(2.0);
    expect(de.lDecUm[mid]!).toBeGreaterThan(0.5);

    const bv = extractDispersionPath1D(grid, "bv", 0, 65);
    expect(bv.fGHz[32]!).toBeGreaterThan(bv.fGHz[40]!);

    const angled = extractDispersionPath1D(grid, "angle", 30, 51);
    expect(angled.angleDeg).toBe(30);
    expect(angled.kzRadPerUm[50]!).toBeGreaterThan(angled.kyRadPerUm[50]!);

    const bz = extractDispersionPath1D(grid, "bz", 0, 91);
    expect(bz.highSymmetryLabels.map((m) => m.label)).toEqual(["Γ", "X", "M", "Γ"]);
    expect(bz.k[0]).toBe(0);
    expect(bz.k[90]!).toBeGreaterThan(bz.k[30]!);
  });

  it("supports external numeric DispersionGrid2D data for IFC, caustics, and 1D extraction", () => {
    const n = 25;
    const kz = Array.from({ length: n }, (_, i) => -4 + (8 * i) / (n - 1));
    const ky = Array.from({ length: n }, (_, j) => -4 + (8 * j) / (n - 1));
    const freq = new Float64Array(n * n);
    for (let j = 0; j < n; j++) {
      for (let i = 0; i < n; i++) {
        // Simple paraboloid f = 10 + 0.5*(kz^2 + ky^2)
        freq[j * n + i] = 10 + 0.5 * (kz[i]! * kz[i]! + ky[j]! * ky[j]!);
      }
    }

    const numGrid = createDispersionGrid2DFromData(kz, ky, freq);
    expect(numGrid.isAnalytic).toBe(false);
    expect(numGrid.fMinGHz).toBeCloseTo(10, 6);
    expect(numGrid.fMaxGHz).toBeCloseTo(26, 6);

    const contours = extractIsoFrequencyContours(numGrid, [14]);
    expect(contours[0]!.segments.length).toBeGreaterThan(16);

    const caustics = detectCaustics(numGrid, 14);
    expect(caustics.isIsotropic).toBe(true);

    const cut = extractDispersionPath1D(numGrid, "de", 90, 41);
    expect(cut.fGHz[20]!).toBeCloseTo(10, 2);
    expect(getDispersionRegimeConfig("dipolar_saddle").oop).toBe(false);
    expect(evalIfcCurvature(2, 2, DEFAULT_PERMALLOY_PARAMS, "oop_fvmsw")).not.toBeNaN();
  });
});
