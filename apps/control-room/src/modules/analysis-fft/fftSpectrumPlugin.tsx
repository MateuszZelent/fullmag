"use client";

import { AudioWaveform, SlidersHorizontal } from "lucide-react";

import type {
  AnalyzeModulePlugin,
  AnalyzeModuleWorkspaceProps,
  AnalyzeRightToolPanelDescriptor,
} from "@/kernel/analysis/analysisContextTypes";
import type { CommandContribution } from "@/kernel/commands/commandTypes";

import {
  FFT_SPECTRUM_ACCEPTS_DATASET_KINDS,
  FFT_SPECTRUM_ACCEPTS_SOURCES,
  FFT_SPECTRUM_MODULE_ID,
  FFT_SPECTRUM_MODULE_LABEL,
  FFT_SPECTRUM_MODULE_ORDER,
  FFT_SPECTRUM_SPATIAL_CAPABILITIES,
} from "./fftMetadata";
import {
  FftSpectrumInspectorPanel,
  FftSpectrumLeftPanel,
  WorkspaceBoundFftSpectrumCenter,
} from "./fftSpectrumWorkspace";

function FftSpectrumInspectorToolPanel() {
  return <FftSpectrumInspectorPanel />;
}

function FftSpectrumCenterHost({ instanceId }: AnalyzeModuleWorkspaceProps) {
  return <WorkspaceBoundFftSpectrumCenter key={instanceId} instanceId={instanceId} />;
}

export const FFT_SPECTRUM_RIGHT_TOOL_PANELS: readonly AnalyzeRightToolPanelDescriptor[] = [
  {
    id: "fft-spectrum-inspector",
    label: "FFT Parameters",
    icon: SlidersHorizontal,
    Component: FftSpectrumInspectorToolPanel,
  },
];

export const FFT_SPECTRUM_COMMANDS: readonly CommandContribution[] = [
  {
    id: "fft-spectrum.compute",
    title: "Compute FFT Spectrum",
    shortTitle: "Compute FFT",
    group: "analysis",
    category: "Analysis",
    scope: "workspace",
    isEnabled: () => true,
    run: async () => ({
      status: "completed",
      commandId: "fft-spectrum.compute",
      message: "Triggered explicit FFT Spectrum compute.",
    }),
  },
];

export const fftSpectrumPlugin: AnalyzeModulePlugin = {
  id: FFT_SPECTRUM_MODULE_ID,
  label: FFT_SPECTRUM_MODULE_LABEL,
  icon: AudioWaveform,
  order: FFT_SPECTRUM_MODULE_ORDER,
  acceptsSources: FFT_SPECTRUM_ACCEPTS_SOURCES,
  acceptsDatasetKinds: FFT_SPECTRUM_ACCEPTS_DATASET_KINDS,
  supportsBatchFolder: true,
  LeftPanel: FftSpectrumLeftPanel,
  CenterWorkspace: FftSpectrumCenterHost,
  RightToolPanels: FFT_SPECTRUM_RIGHT_TOOL_PANELS,
  spatialCapabilities: FFT_SPECTRUM_SPATIAL_CAPABILITIES,
  commands: FFT_SPECTRUM_COMMANDS,
};

export default fftSpectrumPlugin;
