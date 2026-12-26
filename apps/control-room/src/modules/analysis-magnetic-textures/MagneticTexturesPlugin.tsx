"use client";

import { useEffect, type JSX } from "react";
import {
  Atom,
  Grid3X3,
  Orbit,
  Presentation,
  Waves,
} from "lucide-react";

import {
  useAnalysisContextSelector,
  useAnalysisContextStore,
  useAnalysisRunCatalogSync,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import {
  liveTextureTracksStore,
  TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID,
} from "@/kernel/resources/textureResources";

import { CoreDomainView } from "./components/CoreDomainView";
import { LatticeDomainView } from "./components/LatticeDomainView";
import { MagneticTexturesLeftPanel } from "./components/MagneticTexturesLeftPanel";
import { MAGNETIC_TEXTURES_RIGHT_TOOL_PANELS } from "./components/MagneticTexturesRightToolPanels";
import { ModesDomainView } from "./components/ModesDomainView";
import { ReportDomainView } from "./components/ReportDomainView";
import { WaveguideDomainView } from "./components/WaveguideDomainView";
import { magneticTexturesStore, useMagneticTexturesSelector } from "./magneticTexturesStore";
import type { MagneticTexturesDomainId } from "./magneticTexturesTypes";

export const CLASSIFY_TOPOLOGICAL_MODES_COMMAND = "magnetic-textures.classify-modes";
export const COMPARE_DOUBLET_COMMAND = "magnetic-textures.compare-doublet";
export const FIT_THIELE_COMMAND = "magnetic-textures.fit-thiele";
export const COMPUTE_BICOHERENCE_COMMAND = "magnetic-textures.compute-bicoherence";
export const EXPORT_PPTX_COMMAND = "magnetic-textures.export-pptx";

const DOMAIN_TABS: readonly {
  readonly id: MagneticTexturesDomainId;
  readonly label: string;
  readonly Icon: typeof Orbit;
}[] = [
  { id: "core", label: "Core", Icon: Orbit },
  { id: "lattice", label: "Lattice", Icon: Grid3X3 },
  { id: "waveguide", label: "Waveguide", Icon: Waves },
  { id: "modes", label: "Modes", Icon: Atom },
  { id: "report", label: "Report (.pptx)", Icon: Presentation },
];

export function MagneticTexturesSyncController(): null {
  useAnalysisRunCatalogSync("analysis.magnetic-textures");
  const analysisContext = useAnalysisContextStore();
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);

  useEffect(() => {
    magneticTexturesStore.syncSourceOwner(activeSource, analysisContext);
    magneticTexturesStore.publishSpatialContext(analysisContext);
  }, [activeSource, analysisContext]);

  return null;
}

export function MagneticTexturesCenterWorkspace(
  _props: AnalyzeModuleWorkspaceProps,
): JSX.Element {
  const analysisContext = useAnalysisContextStore();
  const activeDomain = useMagneticTexturesSelector((s) => s.activeDomain);
  const statusMessage = useMagneticTexturesSelector((s) => s.statusMessage);

  return (
    <div className="fm-magtex-workspace" data-testid="magnetic-textures-workspace">
      <div className="fm-magtex-card__header">
        <div
          className="fm-magtex-nav"
          role="tablist"
          aria-label="Magnetic textures scientific domains"
        >
          {DOMAIN_TABS.map(({ id, label, Icon }) => (
            <button
              key={id}
              type="button"
              role="tab"
              className="fm-magtex-nav-btn"
              aria-selected={activeDomain === id}
              data-testid={`magtex-domain-tab-${id}`}
              onClick={() => magneticTexturesStore.setDomain(id, analysisContext)}
            >
              <Icon size={13} />
              {label}
            </button>
          ))}
        </div>

        <button
          type="button"
          className="fm-magtex-btn fm-magtex-btn--primary"
          data-testid="magtex-toolbar-export-pptx"
          onClick={() => {
            magneticTexturesStore.setDomain("report", analysisContext);
            magneticTexturesStore.patchReportConfig({ dialogOpen: true });
          }}
        >
          <Presentation size={13} />
          Export Presentation (.pptx)
        </button>
      </div>

      {statusMessage ? (
        <div
          className="fm-magtex-card"
          role="status"
          data-testid="magtex-status-banner"
          style={{ padding: "var(--fm-space-2) var(--fm-space-3)" }}
        >
          <span>{statusMessage}</span>
        </div>
      ) : null}

      {activeDomain === "core" ? <CoreDomainView /> : null}
      {activeDomain === "lattice" ? <LatticeDomainView /> : null}
      {activeDomain === "waveguide" ? <WaveguideDomainView /> : null}
      {activeDomain === "modes" ? <ModesDomainView /> : null}
      {activeDomain === "report" ? <ReportDomainView /> : null}
    </div>
  );
}

export const magneticTexturesPlugin: AnalyzeModulePlugin = {
  id: "analysis.magnetic-textures",
  label: "Magnetic Textures",
  icon: Orbit,
  order: 58,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "core_trajectory",
    "time_trajectory",
    "eigen_spectrum",
    "fmr_spectrum",
    "stft_spectrogram",
    "folder_sweep_map",
    "folder_overlay_bundle",
    "saved_scalar_trace",
  ],
  supportsBatchFolder: true,
  SyncController: MagneticTexturesSyncController,
  LeftPanel: MagneticTexturesLeftPanel,
  CenterWorkspace: MagneticTexturesCenterWorkspace,
  RightToolPanels: MAGNETIC_TEXTURES_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: true,
    defaultSplitMode: "split-2d",
  },
  commands: [
    {
      id: TOGGLE_LIVE_TEXTURE_TRACKS_COMMAND_ID,
      title: "Show texture tracks",
      shortTitle: "Texture Tracks",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      isActive: () => liveTextureTracksStore.getSnapshot().visible,
      run: () => {
        liveTextureTracksStore.toggleVisible();
        return { status: "completed" };
      },
    },
    {
      id: CLASSIFY_TOPOLOGICAL_MODES_COMMAND,
      title: "Classify Topological Spin-Texture Modes",
      shortTitle: "Classify Modes",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: (ctx) => {
        magneticTexturesStore.reclassifyLoadedModesSync(undefined, ctx.analysisContext);
        return { status: "completed" };
      },
    },
    {
      id: COMPARE_DOUBLET_COMMAND,
      title: "Compare Gyroscopic Doublet (Mode A vs B)",
      shortTitle: "Compare Doublet",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: (ctx) => {
        magneticTexturesStore.compareDoublet(ctx.analysisContext, 0);
        return { status: "completed" };
      },
    },
    {
      id: FIT_THIELE_COMMAND,
      title: "Fit Generalized Thiele Trajectory Parameters",
      shortTitle: "Fit Thiele",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: async (ctx) => {
        await magneticTexturesStore.fitThiele(ctx.api);
        return { status: "completed" };
      },
    },
    {
      id: COMPUTE_BICOHERENCE_COMMAND,
      title: "Compute Welch 3-Magnon Scattering Bicoherence",
      shortTitle: "3MS Bicoherence",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: async (ctx) => {
        await magneticTexturesStore.computeBicoherence(ctx.api);
        return { status: "completed" };
      },
    },
    {
      id: EXPORT_PPTX_COMMAND,
      title: "Export Topological Excitation Presentation (.pptx)",
      shortTitle: "Export PPTX",
      group: "analysis.magnetic-textures",
      category: "Analyze",
      scope: "workspace",
      run: async (ctx) => {
        magneticTexturesStore.setDomain("report", ctx.analysisContext);
        magneticTexturesStore.patchReportConfig({ dialogOpen: true });
        if (ctx.source === "test" || ctx.api) {
          await magneticTexturesStore.exportPptxReport(ctx.api);
        }
        return { status: "completed" };
      },
    },
  ],
};

export default magneticTexturesPlugin;
