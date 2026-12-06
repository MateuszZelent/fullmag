"use client";

import { useContext, useEffect, useMemo, useRef, useState, type JSX } from "react";
import { Waves } from "lucide-react";

import {
  analysisContextStore,
  derivedDatasetRegistry,
  useAnalysisContextSelector,
  type AnalyzeModulePlugin,
  type AnalyzeModuleWorkspaceProps,
} from "@/kernel/analysis";
import { KernelContext } from "@/kernel/KernelContext";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Dispersion1DCutCard } from "./components/Dispersion1DCutCard";
import { Dispersion3DCanvas } from "./components/Dispersion3DCanvas";
import { DispersionLeftPanel } from "./components/DispersionLeftPanel";
import { DISPERSION_RIGHT_TOOL_PANELS } from "./components/DispersionRightToolPanels";
import { FourierDispersionSpectrumCard } from "./components/FourierDispersionSpectrumCard";
import { Ifc2DCanvas } from "./components/Ifc2DCanvas";
import {
  buildFourierDispersionHeatmap,
  parseNativeFourierSpectrumPayload,
  resolveDispersionBundle,
  type DispersionMaterialConfig,
} from "./dispersionModel";
import { dispersionModuleStore, useDispersionSelector } from "./dispersionStore";

function extractMaterialPatchFromScene(scene: unknown): Partial<DispersionMaterialConfig> | null {
  if (!scene || typeof scene !== "object") return null;
  const root = scene as Record<string, unknown>;
  const doc =
    root.scene_document && typeof root.scene_document === "object"
      ? (root.scene_document as Record<string, unknown>)
      : root;
  const patch: Partial<DispersionMaterialConfig> = {};
  let foundAny = false;

  const materials = Array.isArray(doc.materials) ? doc.materials : [];
  for (const item of materials) {
    if (!item || typeof item !== "object") continue;
    const props = (item as Record<string, unknown>).properties;
    if (!props || typeof props !== "object") continue;
    const p = props as Record<string, unknown>;
    const ms = Number(p.Ms);
    if (Number.isFinite(ms) && ms > 0) {
      patch.Ms = ms;
      foundAny = true;
      const aex = Number(p.Aex);
      if (Number.isFinite(aex) && aex > 0) {
        patch.Aex = aex;
      }
      const ku1 = Number(p.Ku1);
      if (Number.isFinite(ku1) && ku1 !== 0) {
        const axis = Array.isArray(p.anisU) ? p.anisU.map(Number) : [0, 0, 1];
        if (Math.abs(axis[2] ?? 0) >= 0.7) {
          patch.Ku_perp_kJpm3 = ku1 * 1e-3;
        }
      }
      break;
    }
  }

  const objects = Array.isArray(doc.objects) ? doc.objects : [];
  for (const obj of objects) {
    if (!obj || typeof obj !== "object") continue;
    const rec = obj as Record<string, unknown>;
    const geom = rec.geometry as Record<string, unknown> | undefined;
    const geomParams = geom?.geometry_params as Record<string, unknown> | undefined;
    const shape = rec.shape as Record<string, unknown> | undefined;
    const sizeArr = Array.isArray(geomParams?.size)
      ? geomParams.size
      : Array.isArray(shape?.size)
        ? shape.size
        : null;
    if (sizeArr && sizeArr.length === 3) {
      const dz = Number(sizeArr[2]);
      if (Number.isFinite(dz) && dz > 0 && dz < 1e-5) {
        patch.d_nm = dz * 1e9;
        foundAny = true;
      }
    }
    const stack = Array.isArray(rec.physics_stack) ? rec.physics_stack : [];
    for (const term of stack) {
      if (!term || typeof term !== "object") continue;
      const t = term as Record<string, unknown>;
      if (t.kind === "uniaxial_anisotropy" && t.enabled !== false && t.params && typeof t.params === "object") {
        const tp = t.params as Record<string, unknown>;
        const ku1 = Number(tp.ku1);
        const axis = Array.isArray(tp.axis) ? tp.axis.map(Number) : [0, 0, 1];
        if (Number.isFinite(ku1) && Math.abs(axis[2] ?? 0) >= 0.7) {
          patch.Ku_perp_kJpm3 = ku1 * 1e-3;
          foundAny = true;
        }
      }
    }
    if (patch.d_nm != null || patch.Ku_perp_kJpm3 != null) break;
  }

  const study = doc.study && typeof doc.study === "object" ? (doc.study as Record<string, unknown>) : null;
  if (study) {
    if (Array.isArray(study.external_field) && study.external_field.length === 3) {
      const [bx, by, bz] = study.external_field.map(Number);
      if (Number.isFinite(bx) && Number.isFinite(by) && Number.isFinite(bz)) {
        const bMagT = Math.hypot(bx, by, bz);
        if (bMagT > 0) {
          patch.H0_mT = bMagT * 1e3;
          patch.theta_H_deg = (Math.asin(Math.min(1, Math.abs(bz) / bMagT)) * 180) / Math.PI;
          foundAny = true;
        }
      }
    }
    const solver = study.solver && typeof study.solver === "object" ? (study.solver as Record<string, unknown>) : null;
    const gammaFullmag = Number(solver?.gamma);
    if (Number.isFinite(gammaFullmag) && gammaFullmag > 1e3) {
      const MU0 = 4.0e-7 * Math.PI;
      const gammaGHzPerT = gammaFullmag / (2 * Math.PI * MU0 * 1e9);
      if (gammaGHzPerT > 10 && gammaGHzPerT < 60) {
        patch.gamma = gammaGHzPerT;
        foundAny = true;
      }
    }
  }

  return foundAny ? patch : null;
}

function DispersionCenterWorkspace(_props: AnalyzeModuleWorkspaceProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const activeSource = useAnalysisContextSelector((s) => s.activeSource);
  const activeDerivedDatasetId = useAnalysisContextSelector((s) => s.activeDerivedDatasetId);
  const analyticOverlayEnabled = useAnalysisContextSelector((s) => s.analyticOverlayEnabled);
  const analyticOnlyNotice = useAnalysisContextSelector((s) => s.analyticOnlyNotice);
  const analyticOnlyNoticeMessage = useAnalysisContextSelector((s) => s.analyticOnlyNoticeMessage);
  const [registryRev, setRegistryRev] = useState(0);
  const nativeFourierSpectrum = useDispersionSelector((s) => s.nativeFourierSpectrum);
  const syncedSceneForSourceRef = useRef<string | null>(null);

  useEffect(() => derivedDatasetRegistry.subscribe(() => setRegistryRev((n) => n + 1)), []);

  // Reset transient selected k* / f_0 slice whenever activeSource switches
  const activeSourceId = activeSource?.id ?? null;
  useEffect(() => {
    dispersionModuleStore.clearTransientSelection();
  }, [activeSourceId]);

  // Fetch finite-sample FEM volume-weighted Fourier dispersion spectrum I(k, f)
  // from the active session whenever available, and sync analytic K-S parameters
  // to the active scene's material/field once per source.
  useEffect(() => {
    if (!kernel) {
      dispersionModuleStore.setNativeFourierSpectrum(null);
      return;
    }
    const controller = new AbortController();
    let alive = true;
    void kernel.api.analysis.frequencyDomain
      .eigenFourierSpectrumV1({ signal: controller.signal })
      .then((resource) => {
        if (!alive || controller.signal.aborted) return;
        const parsed =
          resource?.status === "ready"
            ? parseNativeFourierSpectrumPayload(resource.payload)
            : null;
        dispersionModuleStore.setNativeFourierSpectrum(parsed);
        const sourceKey = activeSourceId ?? "__current_session__";
        if (parsed && syncedSceneForSourceRef.current !== sourceKey) {
          syncedSceneForSourceRef.current = sourceKey;
          void kernel.api.model
            .scene({ signal: controller.signal })
            .then((scene) => {
              if (!alive || controller.signal.aborted) return;
              const patch = extractMaterialPatchFromScene(scene);
              if (patch) {
                dispersionModuleStore.patchMaterial({
                  model: "ks_diagonal",
                  ...patch,
                });
              }
            })
            .catch(() => {
              // Keep existing analytic material parameters if scene endpoint is unavailable
            });
        }
      })
      .catch(() => {
        if (!alive || controller.signal.aborted) return;
        dispersionModuleStore.setNativeFourierSpectrum(null);
      });
    return () => {
      alive = false;
      controller.abort();
    };
  }, [activeSourceId, kernel]);

  const uiRegime = useDispersionSelector((s) => s.uiRegime);
  const material = useDispersionSelector((s) => s.material);
  const showPssw = useDispersionSelector((s) => s.showPssw);
  const f0GHz = useDispersionSelector((s) => s.f0GHz);
  const pathKind = useDispersionSelector((s) => s.pathKind);
  const angleDeg = useDispersionSelector((s) => s.angleDeg);

  const nativeFourierGrid = useMemo(
    () => (nativeFourierSpectrum ? buildFourierDispersionHeatmap(nativeFourierSpectrum) : null),
    [nativeFourierSpectrum],
  );

  const bundle = useMemo(
    () => {
      void registryRev;
      return resolveDispersionBundle({
        activeSource,
        activeDerivedDatasetId,
        registry: derivedDatasetRegistry,
        material,
        uiRegime,
        analyticOverlayEnabled,
        showPssw,
        f0GHz,
        pathKind,
        angleDeg,
        nativeFourierHeatmap: nativeFourierGrid?.heatmap1D ?? null,
        nativeFourierPoints: nativeFourierGrid?.simulated1DPoints,
      });
    },
    [
      activeDerivedDatasetId,
      activeSource,
      analyticOverlayEnabled,
      angleDeg,
      f0GHz,
      material,
      nativeFourierGrid,
      pathKind,
      registryRev,
      showPssw,
      uiRegime,
    ],
  );

  return (
    <div
      className="fm-analysis-plots"
      style={{
        display: "flex",
        flexDirection: "column",
        gap: "var(--fm-space-3)",
        minInlineSize: 0,
        scrollbarGutter: "stable",
        overscrollBehavior: "contain",
      }}
    >
      {analyticOnlyNotice && analyticOnlyNoticeMessage && (
        <div
          role="status"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: "var(--fm-space-2)",
            padding: "var(--fm-space-2) var(--fm-space-3)",
            border: "1px solid var(--fm-warning)",
            borderRadius: "var(--fm-radius-md)",
            background: "var(--fm-bg-surface)",
            fontSize: "var(--fm-font-size-xs)",
            color: "var(--fm-warning-text)",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
            <Badge variant="warning">ANALYTIC MODEL</Badge>
            <span>{analyticOnlyNoticeMessage}</span>
          </div>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => analysisContextStore.setAnalyticOnlyNotice(false)}
          >
            Dismiss
          </Button>
        </div>
      )}

      {nativeFourierSpectrum && (
        <FourierDispersionSpectrumCard
          payload={nativeFourierSpectrum}
          material={material}
          physicsRegime={bundle.physicsRegime}
        />
      )}

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(320px, 1fr))",
          gap: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        <Dispersion3DCanvas bundle={bundle} />
        <Ifc2DCanvas bundle={bundle} />
      </div>

      <Dispersion1DCutCard bundle={bundle} />
    </div>
  );
}

export const dispersionAnalysisPlugin: AnalyzeModulePlugin = {
  id: "analysis.dispersion",
  label: "Dispersion",
  icon: Waves,
  order: 20,
  acceptsSources: ["active-study", "saved-run", "folder-batch", "standalone-file"],
  acceptsDatasetKinds: [
    "dispersion_1d",
    "dispersion_2d_ifc",
    "dsf_1d",
    "dsf_3d",
    "folder_sweep_map",
    "folder_overlay_bundle",
  ],
  supportsBatchFolder: true,
  LeftPanel: DispersionLeftPanel,
  CenterWorkspace: DispersionCenterWorkspace,
  RightToolPanels: DISPERSION_RIGHT_TOOL_PANELS,
  spatialCapabilities: {
    supports2D: true,
    supports3D: true,
    supportsCompareAB: true,
    supportsRoiBrushing: false,
    defaultSplitMode: "solo",
  },
  commands: [
    {
      id: "analysis.dispersion.toggle-analytic-model",
      title: "Toggle Analytic Dispersion Model",
      shortTitle: "Analytic Model",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        const next = !analysisContextStore.get().analyticOverlayEnabled;
        analysisContextStore.setAnalyticOverlayEnabled(next);
        return { status: "completed" };
      },
    },
    {
      id: "analysis.dispersion.reset-camera",
      title: "Reset 3D Dispersion View",
      shortTitle: "Reset 3D View",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        dispersionModuleStore.patchState({ azimuthDeg: -38, elevationDeg: 28, zoom: 1.0 });
        return { status: "completed" };
      },
    },
    {
      id: "analysis.dispersion.export-png",
      title: "Export 3D Dispersion PNG",
      shortTitle: "Export PNG",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        dispersionModuleStore.openExportDialog("3d", "png");
        return { status: "completed" };
      },
    },
    {
      id: "analysis.dispersion.export-3d",
      title: "Export 3D Dispersion Model",
      shortTitle: "Export 3D",
      group: "analysis.dispersion",
      category: "Analyze",
      scope: "workspace",
      run: () => {
        dispersionModuleStore.openExportDialog("3d", "3d");
        return { status: "completed" };
      },
    },
  ],
};

export default dispersionAnalysisPlugin;
