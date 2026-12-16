"use client";

import {
  Compass,
  Radio,
  ScanLine,
  SlidersHorizontal,
  Sparkles,
  Waves,
  Zap,
  type LucideIcon,
} from "lucide-react";
import { createElement, useContext, type ComponentType } from "react";

import { MfmLiftScanPanel } from "./components/MfmLiftScanPanel";

import { KernelContext } from "@/kernel/KernelContext";
import {
  analysisContextStore,
  openAnalyzeForSource,
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useDerivedDatasetRegistry,
  type AnalysisDatasetKind,
  type AnalysisSource,
  type AnalyzeModuleId,
  type AnalyzeModulePanelProps,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
  type AnalyzeRightToolPanelDescriptor,
  type AnalyzeSpatialCapabilities,
} from "@/kernel/analysis";
import type { CommandContribution } from "@/kernel/commands/commandTypes";

interface OptionalPreviewSpec {
  readonly id: AnalyzeModuleId;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly order: number;
  readonly tagline: string;
  readonly equationText: string;
  readonly summary: string;
  readonly acceptsSources: readonly AnalysisSource["kind"][];
  readonly acceptsDatasetKinds: readonly AnalysisDatasetKind[];
  readonly supportsBatchFolder: boolean;
  readonly spatialCapabilities: AnalyzeSpatialCapabilities;
  readonly upstreamModuleId: AnalyzeModuleId;
  readonly upstreamCtaLabel: string;
  readonly primaryToolId: string;
  readonly primaryToolLabel: string;
  readonly primaryToolDescription: string;
  readonly primaryToolIcon: LucideIcon;
}

function buildOptionalPlugin(spec: OptionalPreviewSpec): AnalyzeModulePlugin {
  const LeftPanel: ComponentType<AnalyzeModulePanelProps> = () => {
    const activeSource = useAnalysisContextSelector((s) => s.activeSource);
    const derivedRegistry = useDerivedDatasetRegistry();
    const derived = derivedRegistry
      .listAll()
      .filter((d) => spec.acceptsDatasetKinds.includes(d.datasetKind));

    return createElement(
      "div",
      {
        className:
          "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]",
        "data-slot": `optional-left-panel-${spec.id}`,
      },
      createElement(
        "div",
        { className: "flex items-center justify-between gap-fm-2" },
        createElement(
          "span",
          { className: "truncate text-fm-xs font-semibold text-fm-primary" },
          spec.label,
        ),
        createElement(
          "span",
          {
            className:
              "rounded-fm-pill border border-fm-border bg-fm-field px-fm-2 py-0.5 text-fm-2xs text-fm-analyze-accent-text",
          },
          "Optional",
        ),
      ),
      createElement(
        "p",
        { className: "text-fm-xs text-fm-muted" },
        spec.tagline,
      ),
      createElement(
        "div",
        {
          className:
            "rounded-fm-field border border-fm-subtle bg-[var(--fm-section-bg)] p-fm-2 text-fm-xs text-fm-secondary",
        },
        activeSource
          ? `Active source: ${activeSource.label}`
          : "No active source selected yet.",
      ),
      createElement(
        "div",
        { className: "flex flex-col gap-fm-1" },
        createElement(
          "span",
          { className: "text-fm-2xs font-medium text-fm-muted" },
          `Compatible Derived Datasets (${derived.length})`,
        ),
        derived.length > 0
          ? createElement(
              "ul",
              { className: "m-0 list-none space-y-1 p-0" },
              ...derived.map((ds) =>
                createElement(
                  "li",
                  {
                    key: ds.id,
                    className:
                      "truncate rounded-fm-sm border border-fm-subtle bg-fm-field px-fm-2 py-1 font-fm-mono text-fm-2xs text-fm-primary",
                  },
                  ds.label,
                ),
              ),
            )
          : createElement(
              "p",
              { className: "text-fm-2xs text-fm-muted" },
              `Generate ${spec.acceptsDatasetKinds.join(", ")} inputs from Postprocess or a Study stage.`,
            ),
      ),
    );
  };

  const CenterWorkspace: ComponentType<AnalyzeModuleWorkspaceProps> = () => {
    const kernel = useContext(KernelContext);
    const analysisContext = useAnalysisContextStore();
    const activeSource = useAnalysisContextSelector((s) => s.activeSource);

    const handleOpenUpstream = () => {
      const targetSource = activeSource;
      if (targetSource) {
        void openAnalyzeForSource(
          {
            source: targetSource,
            moduleId: spec.upstreamModuleId,
          },
          {
            analysisContext,
            ...(kernel?.api ? { api: kernel.api } : {}),
            ...(kernel?.layout ? { layout: kernel.layout } : {}),
          },
        );
      } else {
        analysisContext.setActiveModuleId(spec.upstreamModuleId);
      }
    };

    return createElement(
      "div",
      {
        className:
          "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto overflow-x-clip bg-fm-app p-fm-4 [overscroll-behavior:contain] [scrollbar-gutter:stable]",
        "data-slot": `optional-workspace-${spec.id}`,
      },
      createElement(
        "section",
        {
          className:
            "flex min-w-0 flex-col gap-fm-3 rounded-fm-section border border-fm-border bg-fm-panel p-fm-4 shadow-none",
        },
        createElement(
          "div",
          { className: "flex flex-wrap items-center justify-between gap-fm-2" },
          createElement(
            "div",
            { className: "flex items-center gap-fm-2 min-w-0" },
            createElement(spec.icon, {
              size: 16,
              className: "shrink-0 text-fm-analyze-accent-text",
              "aria-hidden": true,
            }),
            createElement(
              "h2",
              { className: "truncate text-fm-md font-semibold text-fm-primary" },
              spec.label,
            ),
          ),
          createElement(
            "span",
            {
              className:
                "rounded-fm-pill border border-fm-border bg-fm-field px-fm-2 py-0.5 text-fm-2xs font-medium text-fm-analyze-accent-text",
            },
            "Optional Extension Preview",
          ),
        ),
        createElement(
          "p",
          { className: "font-fm-symbol text-fm-sm italic text-fm-primary" },
          spec.equationText,
        ),
        createElement(
          "p",
          { className: "text-fm-xs leading-relaxed text-fm-secondary" },
          spec.summary,
        ),
        createElement(
          "div",
          { className: "flex flex-wrap items-center gap-fm-2 pt-fm-1" },
          createElement(
            "button",
            {
              type: "button",
              className:
                "fm-button fm-button--secondary fm-button--sm",
              onClick: handleOpenUpstream,
            },
            spec.upstreamCtaLabel,
          ),
        ),
      ),
    );
  };

  const PrimaryToolPanel: ComponentType<AnalyzeModulePanelProps> = () =>
    createElement(
      "div",
      {
        className:
          "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]",
        "data-slot": `optional-tool-${spec.id}-${spec.primaryToolId}`,
      },
      createElement(
        "h4",
        { className: "text-fm-xs font-semibold text-fm-primary" },
        spec.primaryToolLabel,
      ),
      createElement(
        "p",
        { className: "text-fm-xs leading-relaxed text-fm-muted" },
        spec.primaryToolDescription,
      ),
      createElement(
        "div",
        {
          className:
            "rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2 font-fm-mono text-fm-2xs text-fm-secondary",
        },
        `Accepts: ${spec.acceptsDatasetKinds.join(" · ")}`,
      ),
    );

  const ExportPreviewToolPanel: ComponentType<AnalyzeModulePanelProps> = () =>
    createElement(
      "div",
      {
        className:
          "flex h-full min-w-0 flex-col gap-fm-2 overflow-y-auto p-fm-3 [overscroll-behavior:contain] [scrollbar-gutter:stable]",
        "data-slot": `optional-tool-${spec.id}-export`,
      },
      createElement(
        "h4",
        { className: "text-fm-xs font-semibold text-fm-primary" },
        "Export & Provenance",
      ),
      createElement(
        "p",
        { className: "text-fm-xs text-fm-muted" },
        "Reproducible Python export and figure styling inherit the active Analyze Studio session and Catppuccin theme tokens.",
      ),
    );

  const RightToolPanels: readonly AnalyzeRightToolPanelDescriptor[] = [
    {
      id: spec.primaryToolId,
      label: spec.primaryToolLabel,
      icon: spec.primaryToolIcon,
      Component: PrimaryToolPanel,
    },
    {
      id: `${spec.id}.export`,
      label: "Export & Provenance",
      icon: Sparkles,
      Component: ExportPreviewToolPanel,
    },
  ];

  const commands: readonly CommandContribution[] = [
    {
      id: `${spec.id}.open-upstream`,
      title: spec.upstreamCtaLabel,
      group: "analysis",
      category: "Analysis",
      scope: "workspace",
      isEnabled: () => true,
      run: async (context) => {
        const analysisContext = context.analysisContext ?? analysisContextStore;
        const active = analysisContext.get().activeSource;
        if (active) {
          await openAnalyzeForSource(
            { source: active, moduleId: spec.upstreamModuleId },
            {
              analysisContext,
              ...(context.api ? { api: context.api } : {}),
              ...(context.layout ? { layout: context.layout } : {}),
            },
          );
        } else {
          analysisContext.setActiveModuleId(spec.upstreamModuleId);
        }
        return {
          status: "completed",
          commandId: `${spec.id}.open-upstream`,
          message: `Switched to ${spec.upstreamModuleId}.`,
        };
      },
    },
  ];

  return {
    id: spec.id,
    label: spec.label,
    icon: spec.icon,
    order: spec.order,
    acceptsSources: spec.acceptsSources,
    acceptsDatasetKinds: spec.acceptsDatasetKinds,
    supportsBatchFolder: spec.supportsBatchFolder,
    LeftPanel,
    CenterWorkspace,
    RightToolPanels,
    spatialCapabilities: spec.spatialCapabilities,
    commands,
  };
}

export const transmissionOptionalPlugin: AnalyzeModulePlugin = buildOptionalPlugin({
  id: "analysis.transmission",
  label: "Transmission S₂₁(f)",
  icon: Radio,
  order: 70,
  tagline: "Two-port spin-wave transmission amplitude, phase delay, and non-reciprocity.",
  equationText: "S₂₁(f) = V₂(f) / V₁(f),   Δφ(f) = arg[S₂₁(f)] = −k(f) L",
  summary:
    "Inspects complex two-port propagating spin-wave transmission spectra S₂₁(f) / S₁₂(f), non-reciprocal attenuation ratios, and group-delay extraction from antenna-driven trajectories or frequency-response sweeps.",
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "fmr_spectrum",
    "dsf_1d",
    "time_trajectory",
    "folder_sweep_map",
  ],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: false,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  upstreamModuleId: "analysis.postprocess",
  upstreamCtaLabel: "Extract Spectra in Postprocess",
  primaryToolId: "transmission-ports",
  primaryToolLabel: "Ports & S₂₁(f)",
  primaryToolDescription:
    "Configure transmitter/receiver port spacing L, reference impedance, and non-reciprocity comparison S₂₁ vs S₁₂.",
  primaryToolIcon: SlidersHorizontal,
});

export const magnonOpticsOptionalPlugin: AnalyzeModulePlugin = buildOptionalPlugin({
  id: "analysis.magnon-optics",
  label: "Magnon Optics / Ray Tracing",
  icon: Compass,
  order: 80,
  tagline: "Hamiltonian ray tracing, caustic beams, and Snell refraction on 2D IFCs.",
  equationText: "dr/dt = ∇_k ω(r, k),   dk/dt = −∇_r ω(r, k),   κ_IFC = 0",
  summary:
    "Traces spin-wave caustic beams, group-velocity walk-off angles ψ, and graded-index Snell refraction directly over simulated or Kalinikos–Slavin 2D iso-frequency contours.",
  acceptsSources: ["active-study", "saved-run", "standalone-file"],
  acceptsDatasetKinds: ["dispersion_2d_ifc", "dsf_3d", "dispersion_1d"],
  supportsBatchFolder: false,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: false,
    supportsRoiBrushing: false,
    defaultSplitMode: "split-2d",
  },
  upstreamModuleId: "analysis.dispersion",
  upstreamCtaLabel: "Open 2D IFC in Dispersion",
  primaryToolId: "optics-rays",
  primaryToolLabel: "Caustics & Rays",
  primaryToolDescription:
    "Configure source beam aperture, launch wavevector fan, and caustic inflection (κ_IFC = 0) tracking.",
  primaryToolIcon: Waves,
});

export const nonlinearStoOptionalPlugin: AnalyzeModulePlugin = buildOptionalPlugin({
  id: "analysis.nonlinear-sto",
  label: "Nonlinear STO",
  icon: Zap,
  order: 90,
  tagline: "Spin-torque oscillator auto-oscillation power, frequency shift N, and STFT chirp.",
  equationText: "ω(p) = ω₀ + N p,   Δf_NL = Δf₀ (1 + ν²),   P_STO(t, f)",
  summary:
    "Analyzes nonlinear spin-torque and spin-Hall nano-oscillator trajectories: transient STFT spectrograms P(t, f), Slavin–Tiberkevich nonlinear frequency shift coefficient N, linewidth broadening ν, and topological core orbit synchronization.",
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "stft_spectrogram",
    "time_trajectory",
    "core_trajectory",
    "folder_sweep_map",
  ],
  supportsBatchFolder: true,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  upstreamModuleId: "analysis.postprocess",
  upstreamCtaLabel: "Run STFT / Core Q(t) in Postprocess",
  primaryToolId: "sto-nonlinear",
  primaryToolLabel: "STO & Nonlinear Shift",
  primaryToolDescription:
    "Configure current/field sweep normalization, STFT spectrogram resolution, and phase-noise linewidth fitting.",
  primaryToolIcon: Zap,
});

const baseMfmPlugin = buildOptionalPlugin({
  id: "analysis.mfm",
  label: "MFM Lift-Scan",
  icon: ScanLine,
  order: 95,
  tagline: "Dual-pass terrain-following Magnetic Force Microscopy phase contrast Δφ(x, y).",
  equationText: "Δφ = −(Q_c / k_c) ∂F_z/∂z,   ∂F_z/∂z = μ₀ (q_tip ∂H_z/∂z + m_tip · ∂²H/∂z²)",
  summary:
    "Computes analytical vacuum dipolar stray field H_z, vertical derivatives ∂H_z/∂z and ∂²H_z/∂z², force gradient ∂F_z/∂z, and cantilever phase shift Δφ along a non-penetrating terrain-following dual-pass trajectory z_scan(x, y) = z_top(x, y) + lift_m.",
  acceptsSources: ["active-study", "saved-run", "standalone-file"],
  acceptsDatasetKinds: ["time_trajectory", "hysteresis_loop"],
  supportsBatchFolder: false,
  spatialCapabilities: {
    supports2D: true,
    supports3D: false,
    supportsCompareAB: false,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  upstreamModuleId: "analysis.postprocess",
  upstreamCtaLabel: "Open Postprocess Studio",
  primaryToolId: "mfm-tip-lift",
  primaryToolLabel: "Tip & Lift Parameters",
  primaryToolDescription:
    "Configure strictly positive dual-pass lift height lift_m, tip dipole moment m_tip, monopole charge q_tip, cantilever Q_c/k_c, and periodic image summation.",
  primaryToolIcon: ScanLine,
});

const MfmCenterWorkspace: ComponentType<AnalyzeModuleWorkspaceProps> = () =>
  createElement(
    "div",
    {
      className:
        "flex h-full min-w-0 flex-col gap-fm-3 overflow-y-auto overflow-x-clip bg-fm-app p-fm-4 [overscroll-behavior:contain] [scrollbar-gutter:stable]",
      "data-slot": "optional-workspace-analysis.mfm",
    },
    createElement(MfmLiftScanPanel),
  );

export const mfmLiftScanOptionalPlugin: AnalyzeModulePlugin = {
  ...baseMfmPlugin,
  CenterWorkspace: MfmCenterWorkspace,
};
