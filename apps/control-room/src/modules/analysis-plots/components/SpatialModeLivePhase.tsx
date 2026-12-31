"use client";

import { useCallback, useMemo, useSyncExternalStore, type ReactNode } from "react";

import type { AnalysisFieldOverlayPhaseClock } from "@/kernel/visualization/AnalysisFieldOverlayPhaseClock";
import type { StandaloneField3DGeometry } from "@/modules/viewport-3d/public";
import {
  computeModeScalarField,
  prepareModePhasor,
  rotateComplexVectorsByPhasor,
  type ComplexModeSlice2D,
  type ModeComponentSelector,
  type ModeScalarRepresentation,
} from "@/shared/domain/analysis/modeDiagnostics";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";

import {
  formatPhaseDegrees,
  resolveSpatialModeViewerRangeProps,
  type SpatialModeFieldData,
  type SpatialModeViewerRangeProps,
} from "./spatialModeViewerModel";

const DEFAULT_M0_DIR: readonly [number, number, number] = [0, 0, 1];

/** Phase-independent description of how a complex mode maps to displayed values. */
export interface SpatialModeProjection {
  readonly representation: ModeScalarRepresentation;
  readonly component: ModeComponentSelector | undefined;
  readonly phasorConvention: PhasorConvention | undefined;
  readonly isScalarQuantity: boolean;
}

export interface SpatialModeRangeSelection {
  readonly mode: "auto" | "symmetric" | "manual";
  readonly min: number | null;
  readonly max: number | null;
}

/**
 * Reads the displayed phase. Only small leaf components may call this: the
 * clock notifies on every animation frame, so the caller renders at that rate.
 */
function useLivePhaseRad(clock: AnalysisFieldOverlayPhaseClock): number {
  const subscribe = useCallback((listener: () => void) => clock.subscribe(listener), [clock]);
  const getPhase = useCallback(() => clock.uniform.value, [clock]);
  return useSyncExternalStore(subscribe, getPhase, getPhase);
}

function useViewerRangeProps(
  representation: ModeScalarRepresentation,
  selection: SpatialModeRangeSelection,
  phasorEnvelopeMax: number,
): SpatialModeViewerRangeProps {
  const { max, min, mode } = selection;
  // The envelope does not depend on phase, so standing waves pass smoothly
  // through zero instead of rescaling on every animation frame.
  return useMemo(
    () =>
      resolveSpatialModeViewerRangeProps({
        representation,
        selectedMode: mode,
        selectedMin: min,
        selectedMax: max,
        phasorEnvelopeMax,
      }),
    [max, min, mode, phasorEnvelopeMax, representation],
  );
}

export function buildSpatialModeGeometry3D(
  field: SpatialModeFieldData,
  projection: SpatialModeProjection,
  phaseRad: number,
): { readonly geometry: StandaloneField3DGeometry; readonly phasorEnvelopeMax: number } {
  const { component, isScalarQuantity, representation } = projection;
  const phasorConvention = projection.phasorConvention ?? "exp_minus_i_omega_t";
  const scalarField = computeModeScalarField(
    field.vector,
    representation,
    phaseRad,
    field.m0Dir ?? DEFAULT_M0_DIR,
    { component: component ?? "transverse_1", phasorConvention },
  );
  const scalarValues = Float32Array.from(scalarField.values);
  const pointCount = scalarValues.length;
  const alphaValues = new Float32Array(pointCount);
  let alphaMax = 0;
  for (let i = 0; i < pointCount; i += 1) {
    const magnitude =
      representation === "phase"
        ? Math.hypot(
            field.vector.reX[i] ?? 0,
            field.vector.imX[i] ?? 0,
            field.vector.reY[i] ?? 0,
            field.vector.imY[i] ?? 0,
            field.vector.reZ[i] ?? 0,
            field.vector.imZ[i] ?? 0,
          )
        : Math.abs(scalarValues[i]!);
    alphaValues[i] = magnitude;
    if (Number.isFinite(magnitude) && magnitude > alphaMax) alphaMax = magnitude;
  }
  if (representation === "phasor" && scalarField.componentMaxAmplitude > 1e-30) {
    alphaMax = scalarField.componentMaxAmplitude;
  }
  if (alphaMax > 1e-30) {
    const inverse = 1 / alphaMax;
    for (let i = 0; i < pointCount; i += 1) {
      alphaValues[i] = Math.min(1, alphaValues[i]! * inverse);
    }
  } else {
    alphaValues.fill(1);
  }
  const vectorValues = isScalarQuantity
    ? null
    : rotateComplexVectorsByPhasor(field.vector, pointCount, phaseRad, phasorConvention);

  const geometry: StandaloneField3DGeometry =
    field.kind === "fdm-grid"
      ? {
          kind: "fdm-grid",
          nx: field.nx,
          ny: field.ny,
          nz: field.nz,
          bounds: field.bounds ?? [0, field.nx * 5e-9, 0, field.ny * 5e-9, 0, field.nz * 5e-9],
          scalarValues,
          alphaValues,
          vectorValues,
        }
      : {
          kind: "fem-surface",
          positions: field.positions,
          triangles: field.triangles,
          scalarValues,
          alphaValues,
          vectorValues,
        };
  return { geometry, phasorEnvelopeMax: scalarField.componentMaxAmplitude };
}

export interface SpatialModePlanarInputs {
  readonly bounds: readonly [number, number, number, number];
  readonly resolution: readonly [number, number];
  readonly mask: Uint8Array;
  readonly sliceCoordinate: number;
  readonly scalar: Float32Array;
  readonly worldVectors: Float32Array | Float64Array | null;
  readonly sampleIdentity: string;
}

/** Recomputes the 2D slice at the displayed phase without rendering its parent. */
export function LivePhasePlanarField({
  children,
  clock,
  includeWorldVectors = true,
  m0Dir = DEFAULT_M0_DIR,
  projection,
  range,
  sampleKey,
  slice,
}: {
  readonly children: (
    inputs: SpatialModePlanarInputs,
    range: SpatialModeViewerRangeProps,
  ) => ReactNode;
  readonly clock: AnalysisFieldOverlayPhaseClock;
  readonly includeWorldVectors?: boolean;
  readonly m0Dir?: readonly [number, number, number];
  readonly projection: SpatialModeProjection;
  readonly range: SpatialModeRangeSelection;
  readonly sampleKey: string;
  readonly slice: ComplexModeSlice2D;
}) {
  const phaseRad = useLivePhaseRad(clock);
  const sliceInputs = useMemo(
    () => ({
      bounds: [slice.uMin, slice.uMax, slice.vMin, slice.vMax] as const,
      resolution: [slice.nu, slice.nv] as const,
      sliceCoordinate: slice.sliceCoordinate,
      // `modeDiagnostics` uses `1 = occupied, 0 = empty`, whereas `field-map`
      // (`PLANAR_OCCUPANCY`) uses `0 = occupied, 1 = empty`.
      mask: Uint8Array.from(slice.occupancyMask, (occupied) => (occupied === 0 ? 1 : 0)),
    }),
    [slice],
  );
  const phasor = useMemo(
    () => projection.representation === "phasor"
      ? prepareModePhasor(slice.vector, m0Dir, {
          component: projection.component,
          phasorConvention: projection.phasorConvention,
        })
      : null,
    [m0Dir, projection, slice],
  );
  const phaseInputs = useMemo(() => {
    const phasorConvention = projection.phasorConvention ?? "exp_minus_i_omega_t";
    const worldVectors = includeWorldVectors && !projection.isScalarQuantity
      ? rotateComplexVectorsByPhasor(slice.vector, slice.nu * slice.nv, phaseRad, phasorConvention)
      : null;
    if (phasor) {
      return {
        phasorEnvelopeMax: phasor.componentMaxAmplitude,
        scalar: phasor.sample(phaseRad),
        worldVectors,
      };
    }
    const scalarField = computeModeScalarField(
      slice.vector,
      projection.representation,
      phaseRad,
      m0Dir,
      { component: projection.component ?? "transverse_1", phasorConvention },
    );
    return {
      phasorEnvelopeMax: scalarField.componentMaxAmplitude,
      scalar: Float32Array.from(scalarField.values),
      worldVectors,
    };
  }, [includeWorldVectors, m0Dir, phaseRad, phasor, projection, slice]);
  const viewerRangeProps = useViewerRangeProps(
    projection.representation,
    range,
    phaseInputs.phasorEnvelopeMax,
  );
  return children(
    {
      ...sliceInputs,
      scalar: phaseInputs.scalar,
      worldVectors: phaseInputs.worldVectors,
      sampleIdentity: `${sampleKey}:${Math.round(phaseRad * 100)}`,
    },
    viewerRangeProps,
  );
}

/** Recomputes the 3D field at the displayed phase without rendering its parent. */
export function LivePhaseField3D({
  children,
  clock,
  field,
  projection,
  range,
}: {
  readonly children: (
    geometry: StandaloneField3DGeometry,
    range: SpatialModeViewerRangeProps,
  ) => ReactNode;
  readonly clock: AnalysisFieldOverlayPhaseClock;
  readonly field: SpatialModeFieldData;
  readonly projection: SpatialModeProjection;
  readonly range: SpatialModeRangeSelection;
}) {
  const phaseRad = useLivePhaseRad(clock);
  const { geometry, phasorEnvelopeMax } = useMemo(
    () => buildSpatialModeGeometry3D(field, projection, phaseRad),
    [field, phaseRad, projection],
  );
  const viewerRangeProps = useViewerRangeProps(projection.representation, range, phasorEnvelopeMax);
  return children(geometry, viewerRangeProps);
}

export function LivePhaseSlider({
  clock,
  onChange,
}: {
  readonly clock: AnalysisFieldOverlayPhaseClock;
  readonly onChange: (phaseRad: number) => void;
}) {
  const phaseRad = useLivePhaseRad(clock);
  return (
    <>
      <input
        aria-label="Harmonic phase"
        aria-valuetext={formatPhaseDegrees(phaseRad)}
        className="fm-spatial-viewer__slider"
        max={Math.PI * 2}
        min={0}
        onChange={(event) => onChange(Number(event.target.value))}
        step={0.05}
        type="range"
        value={phaseRad}
      />
      <span className="min-w-[4ch] text-right tabular-nums">{formatPhaseDegrees(phaseRad)}</span>
    </>
  );
}
