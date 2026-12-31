"use client";

import { createContext, createElement, useContext, type ComponentType } from "react";

import type { AnalysisViewNode } from "@/kernel/analysis";
import type {
  TrajectoryFemMode,
  TrajectoryModeSlice2D,
  TrajectoryModeVolume3D,
} from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export type FftSpatialPayload = TrajectoryModeSlice2D | TrajectoryModeVolume3D | TrajectoryFemMode;

export interface FftSpatialModeViewProps {
  view: AnalysisViewNode;
  sourceId: string;
  payload?: FftSpatialPayload | null;
  leaseId?: string;
  showLayer3D?: boolean;
  axisAngleDeg?: number;
}

// The host supplies its spatial viewer. Neither FFT plugin loads the shell or the other plugin.
export const FftFieldRendererContext = createContext<ComponentType<FftSpatialModeViewProps> | null>(null);

export function FftSpatialModeView(props: FftSpatialModeViewProps) {
  const renderer = useContext(FftFieldRendererContext);
  return renderer
    ? createElement(renderer, props)
    : <p role="status">Open this field in Analyze Studio to view its amplitude and phase.</p>;
}
