import type { EChartsOption } from "echarts";

import type {
  MfmLiftScanRequest,
  MfmLiftScanResource,
} from "@/kernel/api/apiTypes";
import {
  minMaxFinite,
  type ResolvedChartThemePalette,
} from "@/shared/charts/ScientificEChart";

export type MfmScanMode = "1d_profile" | "2d_map";

export type MfmDisplayQuantity =
  | "phase_deg"
  | "phase_rad"
  | "dFz_dz"
  | "d2Hz_dz2"
  | "dHz_dz"
  | "Hz_Apm";

export interface MfmQuantityMeta {
  readonly id: MfmDisplayQuantity;
  readonly label: string;
  readonly shortLabel: string;
  readonly unit: string;
  readonly symbol: string;
}

export const MFM_DISPLAY_QUANTITIES: readonly MfmQuantityMeta[] = [
  {
    id: "phase_deg",
    label: "Cantilever phase shift Δφ (deg)",
    shortLabel: "Δφ (deg)",
    unit: "deg",
    symbol: "Δφ",
  },
  {
    id: "phase_rad",
    label: "Cantilever phase shift Δφ (rad)",
    shortLabel: "Δφ (rad)",
    unit: "rad",
    symbol: "Δφ",
  },
  {
    id: "dFz_dz",
    label: "Force gradient ∂F_z/∂z (N/m)",
    shortLabel: "∂F_z/∂z",
    unit: "N/m",
    symbol: "∂F_z/∂z",
  },
  {
    id: "d2Hz_dz2",
    label: "Curvature ∂²H_z/∂z² (A/m³)",
    shortLabel: "∂²H_z/∂z²",
    unit: "A/m³",
    symbol: "∂²H_z/∂z²",
  },
  {
    id: "dHz_dz",
    label: "Field gradient ∂H_z/∂z (A/m²)",
    shortLabel: "∂H_z/∂z",
    unit: "A/m²",
    symbol: "∂H_z/∂z",
  },
  {
    id: "Hz_Apm",
    label: "Stray field H_z (A/m)",
    shortLabel: "H_z",
    unit: "A/m",
    symbol: "H_z",
  },
];

export interface MfmLiftScanDraft {
  readonly objectId: string;
  readonly liftNm: number;
  readonly tipMomentXAm2: number;
  readonly tipMomentYAm2: number;
  readonly tipMomentZAm2: number;
  readonly tipMonopoleAm: number;
  readonly cantileverQOverK: number;
  readonly scanMode: MfmScanMode;
  readonly nx: number;
  readonly ny: number;
  readonly pbcImagesX: number;
  readonly pbcImagesY: number;
  readonly selectedQuantity: MfmDisplayQuantity;
}

export function createDefaultMfmLiftScanDraft(): MfmLiftScanDraft {
  return {
    objectId: "",
    liftNm: 40,
    tipMomentXAm2: 0,
    tipMomentYAm2: 0,
    tipMomentZAm2: 1e-16,
    tipMonopoleAm: 0,
    cantileverQOverK: 1e3,
    scanMode: "1d_profile",
    nx: 48,
    ny: 24,
    pbcImagesX: 0,
    pbcImagesY: 0,
    selectedQuantity: "phase_deg",
  };
}

export function validateMfmLiftScanDraft(draft: MfmLiftScanDraft): string | null {
  if (!Number.isFinite(draft.liftNm) || draft.liftNm <= 0) {
    return "Dual-pass lift height must be strictly positive (> 0 nm) to prevent tip-body collision.";
  }
  if (
    !Number.isFinite(draft.tipMomentXAm2) ||
    !Number.isFinite(draft.tipMomentYAm2) ||
    !Number.isFinite(draft.tipMomentZAm2)
  ) {
    return "Tip dipole moment components (m_x, m_y, m_z) must be finite.";
  }
  if (!Number.isFinite(draft.tipMonopoleAm)) {
    return "Tip monopole charge q_tip must be finite.";
  }
  if (!Number.isFinite(draft.cantileverQOverK) || draft.cantileverQOverK <= 0) {
    return "Cantilever Q_c / k_c must be strictly positive (> 0 m/N).";
  }
  if (!Number.isInteger(draft.nx) || draft.nx < 2 || draft.nx > 128) {
    return "Horizontal sample count nx must be an integer between 2 and 128.";
  }
  if (
    draft.scanMode === "2d_map" &&
    (!Number.isInteger(draft.ny) || draft.ny < 2 || draft.ny > 128)
  ) {
    return "2D raster sample count ny must be an integer between 2 and 128.";
  }
  if (
    !Number.isInteger(draft.pbcImagesX) ||
    draft.pbcImagesX < 0 ||
    draft.pbcImagesX > 16 ||
    !Number.isInteger(draft.pbcImagesY) ||
    draft.pbcImagesY < 0 ||
    draft.pbcImagesY > 16
  ) {
    return "PBC image half-counts must be integers between 0 and 16.";
  }
  return null;
}

export function buildMfmLiftScanRequest(draft: MfmLiftScanDraft): MfmLiftScanRequest {
  return {
    ...(draft.objectId.trim() ? { object_id: draft.objectId.trim() } : {}),
    lift_m: Number((draft.liftNm * 1e-9).toPrecision(12)),
    tip_moment_Am2: [
      draft.tipMomentXAm2,
      draft.tipMomentYAm2,
      draft.tipMomentZAm2,
    ],
    tip_monopole_Am: draft.tipMonopoleAm,
    cantilever_q_over_k: draft.cantileverQOverK,
    nx: draft.nx,
    ny: draft.scanMode === "2d_map" ? draft.ny : 1,
    pbc_images: [draft.pbcImagesX, draft.pbcImagesY],
  };
}

export function getMfmQuantityValues(
  result: MfmLiftScanResource,
  quantity: MfmDisplayQuantity,
): readonly number[] {
  switch (quantity) {
    case "phase_deg":
      return result.phase_deg;
    case "phase_rad":
      return result.phase_rad;
    case "dFz_dz":
      return result.dFz_dz;
    case "d2Hz_dz2":
      return result.d2Hz_dz2;
    case "dHz_dz":
      return result.dHz_dz;
    case "Hz_Apm":
      return result.Hz_Apm;
  }
}

export function getMfmQuantityMeta(quantity: MfmDisplayQuantity): MfmQuantityMeta {
  return (
    MFM_DISPLAY_QUANTITIES.find((item) => item.id === quantity) ??
    MFM_DISPLAY_QUANTITIES[0]!
  );
}

export function buildMfmSignalChartOption(
  result: MfmLiftScanResource,
  quantity: MfmDisplayQuantity,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const meta = getMfmQuantityMeta(quantity);
  const values = getMfmQuantityValues(result, quantity);
  const is2D = result.ny > 1 && result.nx > 1 && values.length === result.nx * result.ny;

  if (is2D) {
    const xsNm: string[] = [];
    const ysNm: string[] = [];
    for (let ix = 0; ix < result.nx; ix += 1) {
      const pt = result.scan_points_m[ix];
      const x = pt?.[0];
      xsNm.push(x !== undefined && Number.isFinite(x) ? (x * 1e9).toFixed(1) : String(ix));
    }
    for (let iy = 0; iy < result.ny; iy += 1) {
      const pt = result.scan_points_m[iy * result.nx];
      const y = pt?.[1];
      ysNm.push(y !== undefined && Number.isFinite(y) ? (y * 1e9).toFixed(1) : String(iy));
    }
    const heatData: [number, number, number][] = [];
    for (let iy = 0; iy < result.ny; iy += 1) {
      for (let ix = 0; ix < result.nx; ix += 1) {
        const val = values[iy * result.nx + ix] ?? 0;
        heatData.push([ix, iy, Number.isFinite(val) ? val : 0]);
      }
    }
    const extrema = minMaxFinite(values);
    const minVal = extrema ? extrema.min : -1;
    const maxVal = extrema ? extrema.max : 1;
    const span = maxVal - minVal;

    return {
      animation: false,
      backgroundColor: "transparent",
      tooltip: {
        trigger: "item",
        backgroundColor: palette.tooltipBackground,
        borderColor: palette.borderControl,
        textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
      },
      grid: { left: 56, right: 64, top: 24, bottom: 44 },
      xAxis: {
        type: "category",
        name: "x (nm)",
        nameLocation: "middle",
        nameGap: 26,
        data: xsNm,
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
        nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
      },
      yAxis: {
        type: "category",
        name: "y (nm)",
        nameLocation: "middle",
        nameGap: 40,
        data: ysNm,
        axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
        nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
      },
      visualMap: {
        min: minVal,
        max: span > 0 ? maxVal : minVal + 1e-12,
        calculable: true,
        orient: "vertical",
        right: 4,
        top: "center",
        itemWidth: 10,
        itemHeight: 130,
        textStyle: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
        inRange: {
          color: [palette.axisZ, palette.panelBackground, palette.danger],
        },
      },
      series: [
        {
          name: `${meta.symbol} (${meta.unit})`,
          type: "heatmap",
          data: heatData,
        },
      ],
    };
  }

  const profileData: [number, number][] = [];
  const count = Math.min(result.scan_points_m.length, values.length);
  for (let idx = 0; idx < count; idx += 1) {
    const pt = result.scan_points_m[idx];
    const x = pt?.[0];
    const v = values[idx];
    if (x !== undefined && v !== undefined && Number.isFinite(x) && Number.isFinite(v)) {
      profileData.push([x * 1e9, v]);
    }
  }

  return {
    animation: false,
    backgroundColor: "transparent",
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
    },
    grid: { left: 68, right: 20, top: 24, bottom: 42 },
    xAxis: {
      type: "value",
      name: "Scan coordinate x (nm)",
      nameLocation: "middle",
      nameGap: 26,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    yAxis: {
      type: "value",
      name: `${meta.symbol} (${meta.unit})`,
      nameLocation: "middle",
      nameGap: 50,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    series: [
      {
        name: `${meta.symbol} (${meta.unit})`,
        type: "line",
        showSymbol: profileData.length <= 48,
        symbolSize: 4,
        lineStyle: { width: 2, color: palette.accent },
        itemStyle: { color: palette.accent },
        data: profileData,
      },
    ],
  };
}

export function buildMfmTerrainChartOption(
  result: MfmLiftScanResource,
  palette: ResolvedChartThemePalette,
): EChartsOption {
  const rowCount = Math.max(1, result.ny);
  const midRow = Math.floor(rowCount / 2);
  const colCount = result.nx > 0 ? result.nx : result.scan_points_m.length;
  const start = midRow * colCount;
  const end = Math.min(start + colCount, result.scan_points_m.length, result.top_surface_z_m.length);

  const surfaceSeries: [number, number][] = [];
  const tipSeries: [number, number][] = [];
  for (let i = start; i < end; i += 1) {
    const pt = result.scan_points_m[i];
    const x = pt?.[0];
    const zScan = pt?.[2];
    const zTop = result.top_surface_z_m[i];
    if (
      x !== undefined &&
      zScan !== undefined &&
      zTop !== undefined &&
      Number.isFinite(x) &&
      Number.isFinite(zTop) &&
      Number.isFinite(zScan)
    ) {
      surfaceSeries.push([x * 1e9, zTop * 1e9]);
      tipSeries.push([x * 1e9, zScan * 1e9]);
    }
  }

  return {
    animation: false,
    backgroundColor: "transparent",
    legend: {
      top: 0,
      right: 8,
      textStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    tooltip: {
      trigger: "axis",
      backgroundColor: palette.tooltipBackground,
      borderColor: palette.borderControl,
      textStyle: { color: palette.textPrimary, fontFamily: palette.monoFontFamily, fontSize: 11 },
    },
    grid: { left: 60, right: 20, top: 28, bottom: 40 },
    xAxis: {
      type: "value",
      name: "x (nm)",
      nameLocation: "middle",
      nameGap: 24,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    yAxis: {
      type: "value",
      name: "Elevation z (nm)",
      nameLocation: "middle",
      nameGap: 42,
      axisLine: { lineStyle: { color: palette.borderControl } },
      splitLine: { lineStyle: { color: palette.borderSubtle } },
      axisLabel: { color: palette.textSecondary, fontFamily: palette.monoFontFamily, fontSize: 10 },
      nameTextStyle: { color: palette.textSecondary, fontSize: 11 },
    },
    series: [
      {
        name: "Top surface z_top(x)",
        type: "line",
        showSymbol: false,
        lineStyle: { width: 2, color: palette.textMuted },
        areaStyle: { color: palette.fieldBackground },
        data: surfaceSeries,
      },
      {
        name: "Dual-pass tip z_scan(x) = z_top + lift",
        type: "line",
        showSymbol: false,
        lineStyle: { width: 2, type: "dashed", color: palette.live },
        data: tipSeries,
      },
    ],
  };
}

export function buildMfmPythonReproductionSnippet(draft: MfmLiftScanDraft): string {
  const req = buildMfmLiftScanRequest(draft);
  const mom = req.tip_moment_Am2 ?? [0, 0, 1e-16];
  const mx = mom[0] ?? 0;
  const my = mom[1] ?? 0;
  const mz = mom[2] ?? 1e-16;
  const liftM = req.lift_m ?? 40e-9;
  const momentStr = `(${mx.toExponential(3)}, ${my.toExponential(3)}, ${mz.toExponential(3)})`;
  return [
    "import fullmag as fm",
    "",
    "tip = fm.analysis.MfmTipSpec(",
    `    tip_moment_Am2=${momentStr},`,
    `    tip_monopole_Am=${req.tip_monopole_Am ?? 0},`,
    `    cantilever_q_over_k=${req.cantilever_q_over_k ?? 1e3},`,
    ")",
    "mfm = fm.analysis.compute_mfm_lift_scan(",
    "    state,  # FEMMagnetizationState or StructuredMagnetization",
    '    top_surface="auto",',
    `    lift_m=${liftM.toExponential(4)},`,
    "    tip=tip,",
    `    images=(${req.pbc_images?.[0] ?? 0}, ${req.pbc_images?.[1] ?? 0}),`,
    ")",
    'print(f"Peak-to-peak MFM phase contrast: {mfm.phase_peak_to_peak_deg:.4f} deg")',
  ].join("\n");
}
