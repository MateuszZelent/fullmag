import {
  AlertTriangle,
  Box,
  CheckCircle2,
  Columns2,
  Cpu,
  FileCode2,
  Layers,
  Lock,
  Play,
  RefreshCw,
  RotateCcw,
  Save,
  Server,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import { type FormEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  type ComparisonCampaignRecord,
  type FemAirboxConfig,
  type LlgIntegratorChoice,
  type PlannerCapabilityCell,
  type ProvisionerCheckoutInfo,
  type RenderVariantsResponse,
  type ScenarioDetailRecord,
  type ScenarioVersionRecord,
  type StudyVariantConfigRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import { buildTargetRevisionPayload, type TargetRevisionSelection } from "../model/v2Helpers";
import {
  autoAirboxIssue,
  initialStudyAirbox,
  mergeStudyVariantsWithDefaults,
  parseCustomSweepPoints,
  resolveComparePairSelection,
} from "../model/v3Helpers";
import { definitionAssertionsForVersion, definitionRequiresOracle, type StudyLiveScriptDraft } from "../model/studyDefinitionDraft";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import { formatPolishCount } from "../model/studyStudioModel";

export interface StudyVariantsCampaignTabProps {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly liveDraft?: StudyLiveScriptDraft | null;
  readonly targetRevision: TargetRevisionSelection;
  readonly checkouts: readonly ProvisionerCheckoutInfo[];
  readonly onCampaignLaunched: (campaign: ComparisonCampaignRecord) => void;
  readonly onVersionCreated: (updated: ScenarioDetailRecord, newVersionId: string) => void;
  readonly onOpenDefinition: () => void;
}

type SweepPresetId = "none" | "dt_fs" | "nx_grid" | "custom";

const PRESET_SWEEPS: Record<
  Exclude<SweepPresetId, "custom">,
  {
    readonly label: string;
    readonly paramName: string | null;
    readonly unit: string | null;
    readonly points: readonly { readonly label: string; readonly value: number }[];
  }
> = {
  none: {
    label: "Bez sweepu (1 punkt na wariant)",
    paramName: null,
    unit: null,
    points: [],
  },
  dt_fs: {
    label: "Sweep czasowy Δt (40 / 20 / 10 fs)",
    paramName: "dt",
    unit: "fs",
    points: [
      { label: "40fs", value: 40 },
      { label: "20fs", value: 20 },
      { label: "10fs", value: 10 },
    ],
  },
  nx_grid: {
    label: "Sweep siatki nx (8 / 16 / 32)",
    paramName: "nx",
    unit: "cells",
    points: [
      { label: "nx=8", value: 8 },
      { label: "nx=16", value: 16 },
      { label: "nx=32", value: 32 },
    ],
  },
};

export function StudyVariantsCampaignTab(props: StudyVariantsCampaignTabProps) {
  const { scenario, version } = props;

  // Source files loaded from version (overridden by liveDraft if user edited/translated in Tab 1)
  const [loadedStudyPy, setLoadedStudyPy] = useState<string>("");
  const [loadedMx3Source, setLoadedMx3Source] = useState<string>("");
  const [loadingSources, setLoadingSources] = useState<boolean>(true);
  const [sourceLoadError, setSourceLoadError] = useState<string | null>(null);

  // Planner capability matrix
  const [capabilities, setCapabilities] = useState<PlannerCapabilityCell[]>([]);

  // Interactive campaign configurator state
  const [variants, setVariants] = useState<StudyVariantConfigRecord[]>(() =>
    mergeStudyVariantsWithDefaults(version.default_variants),
  );
  const [airbox, setAirbox] = useState<FemAirboxConfig>(() =>
    initialStudyAirbox(mergeStudyVariantsWithDefaults(version.default_variants)),
  );
  const [integrator, setIntegrator] = useState<LlgIntegratorChoice>("rk4");
  const [requestedMumax3Oracle, setIncludeMumax3Oracle] = useState<boolean>(
    () =>
      version.source_kind === "mx3" || (version.package_files ?? []).includes("reference.mx3"),
  );
  const [mumax3IncludeSweep, setMumax3IncludeSweep] = useState<boolean>(false);
  const [mumax3ForceRerun, setMumax3ForceRerun] = useState<boolean>(false);

  // Sweep configuration
  const [sweepPreset, setSweepPreset] = useState<SweepPresetId>("none");
  const [customParamName, setCustomParamName] = useState<string>("dt");
  const [customParamUnit, setCustomParamUnit] = useState<string>("fs");
  const [customValuesText, setCustomValuesText] = useState<string>("40, 20, 10");

  // Live rendered plan & active script preview / comparison state
  const [renderedPlan, setRenderedPlan] = useState<RenderVariantsResponse | null>(null);
  const [renderingPlan, setRenderingPlan] = useState<boolean>(false);
  const [renderError, setRenderError] = useState<string | null>(null);
  const [activeScriptTab, setActiveScriptTab] = useState<string>("");
  const [scriptViewMode, setScriptViewMode] = useState<"single" | "compare">("single");
  const [compareLeftKey, setCompareLeftKey] = useState<string>("");
  const [compareRightKey, setCompareRightKey] = useState<string>("");
  const [campaignTitle, setCampaignTitle] = useState<string>("");

  // Submission / version save state
  const [launching, setLaunching] = useState<boolean>(false);
  const [savingDefaults, setSavingDefaults] = useState<boolean>(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [actionNotice, setActionNotice] = useState<string | null>(null);

  const planReqSeqRef = useRef(0);

  const requiresOracleParity = definitionRequiresOracle(version.version_id, version.manifest.assertions, props.liveDraft);
  const includeMumax3Oracle = requestedMumax3Oracle || requiresOracleParity;

  // Reset form state whenever scenario/version changes
  useEffect(() => {
    const merged = mergeStudyVariantsWithDefaults(version.default_variants);
    setVariants(merged);
    setAirbox(initialStudyAirbox(merged));
    const firstEnabledIntegrator = merged.find((v) => v.enabled)?.spec.integrator;
    setIntegrator(firstEnabledIntegrator ?? "rk4");
    const hasMx3Pkg =
      version.source_kind === "mx3" || (version.package_files ?? []).includes("reference.mx3");
    setIncludeMumax3Oracle(hasMx3Pkg);
    setMumax3IncludeSweep(false);
    setMumax3ForceRerun(false);
    setSweepPreset("none");
    setCampaignTitle("");
    setRenderedPlan(null);
    setRenderError(null);
    setActionError(null);
    setActionNotice(null);
    setActiveScriptTab(merged.find((v) => v.enabled)?.variant_id ?? merged[0]?.variant_id ?? "");
    setScriptViewMode("single");
    setCompareLeftKey("");
    setCompareRightKey("");
  }, [scenario.scenario_id, version.version_id, version.default_variants, version.source_kind, version.package_files]);

  // Load planner capabilities once
  useEffect(() => {
    let cancelled = false;
    void testlabApi
      .getPlannerCapabilities()
      .then((caps) => {
        if (!cancelled) setCapabilities(caps);
      })
      .catch(() => {
        // Non-blocking fallback
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Load version's scenario.py and reference.mx3 (if present)
  useEffect(() => {
    let cancelled = false;
    setLoadingSources(true);
    setSourceLoadError(null);
    setLoadedStudyPy("");
    setLoadedMx3Source("");

    const pkgFiles = version.package_files ?? [];
    const hasMx3File = pkgFiles.includes("reference.mx3") || version.source_kind === "mx3";

    void (async () => {
      try {
        const [pyRes, mx3Res] = await Promise.all([
          testlabApi.readVersionFile(version.version_id, version.entrypoint).catch(() => null),
          hasMx3File
            ? testlabApi.readVersionFile(version.version_id, "reference.mx3").catch(() => null)
            : Promise.resolve(null),
        ]);
        if (cancelled) return;
        setLoadedStudyPy(pyRes?.content ?? "");
        setLoadedMx3Source(mx3Res?.content ?? "");
      } catch (err) {
        if (!cancelled) {
          setSourceLoadError(err instanceof Error ? err.message : String(err));
        }
      } finally {
        if (!cancelled) setLoadingSources(false);
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [version.version_id, version.entrypoint, version.package_files, version.source_kind]);

  const hasLiveDraftForVersion =
    Boolean(props.liveDraft) && props.liveDraft?.versionId === version.version_id;

  const effectiveStudyPy =
    hasLiveDraftForVersion && props.liveDraft?.studyPy !== null && props.liveDraft?.studyPy !== undefined
      ? props.liveDraft.studyPy
      : loadedStudyPy;

  const effectiveMx3Source =
    hasLiveDraftForVersion && props.liveDraft?.mx3Source !== null && props.liveDraft?.mx3Source !== undefined
      ? props.liveDraft.mx3Source
      : loadedMx3Source;

  const hasMx3Source =
    version.source_kind === "mx3" ||
    (version.package_files ?? []).includes("reference.mx3") ||
    effectiveMx3Source.trim().length > 0;

  const hasEnabledAirboxFem = useMemo(
    () =>
      variants.some(
        (v) =>
          v.enabled &&
          v.spec.discretization === "fem" &&
          v.spec.fem_demag !== "fredkin_koehler",
      ),
    [variants],
  );
  const airboxIssue = hasEnabledAirboxFem ? autoAirboxIssue(airbox) : null;

  const effectiveSweep = useMemo(() => {
    if (sweepPreset !== "custom") {
      return PRESET_SWEEPS[sweepPreset];
    }
    const cleanName = customParamName.trim() || null;
    const cleanUnit = customParamUnit.trim() || null;
    const pts = cleanName ? parseCustomSweepPoints(customValuesText, customParamUnit) : [];
    return {
      label: "Własny sweep",
      paramName: pts.length > 0 ? cleanName : null,
      unit: pts.length > 0 ? cleanUnit : null,
      points: pts,
    };
  }, [sweepPreset, customParamName, customParamUnit, customValuesText]);

  const buildRenderRequest = useCallback(() => {
    if (airboxIssue) throw new Error(airboxIssue);
    if (requiresOracleParity && !effectiveMx3Source.trim()) {
      throw new Error("Kryteria MuMax3 Oracle wymagają niepustego skryptu reference.mx3 w Definicji.");
    }
    return {
      study_py: effectiveStudyPy,
      reference_mx3: hasMx3Source ? effectiveMx3Source : null,
      variants,
      include_mumax3_oracle: hasMx3Source && includeMumax3Oracle,
      mumax3_include_sweep: hasMx3Source && includeMumax3Oracle && mumax3IncludeSweep,
      mumax3_force_rerun: mumax3ForceRerun,
      sweep_param_name: effectiveSweep.paramName,
      sweep_param_unit: effectiveSweep.unit,
      sweep_points: effectiveSweep.points,
    };
  }, [
    airboxIssue,
    requiresOracleParity,
    effectiveStudyPy,
    effectiveMx3Source,
    hasMx3Source,
    variants,
    includeMumax3Oracle,
    mumax3IncludeSweep,
    mumax3ForceRerun,
    effectiveSweep,
  ]);

  const refreshVariantPlan = useCallback(async () => {
    if (loadingSources) return;
    if (!effectiveStudyPy.trim() && !(hasMx3Source && effectiveMx3Source.trim())) {
      setRenderedPlan(null);
      return;
    }
    const seq = ++planReqSeqRef.current;
    setRenderingPlan(true);
    setRenderError(null);
    try {
      const plan = await testlabApi.renderStudyVariants(
        buildRenderRequest(),
        scenario.scenario_id,
      );
      if (seq === planReqSeqRef.current) {
        setRenderedPlan(plan);
      }
    } catch (err) {
      if (seq === planReqSeqRef.current) {
        setRenderedPlan(null);
        setRenderError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (seq === planReqSeqRef.current) {
        setRenderingPlan(false);
      }
    }
  }, [loadingSources, effectiveStudyPy, hasMx3Source, effectiveMx3Source, buildRenderRequest, scenario.scenario_id]);

  // Debounced live refresh of FDM/FEM/MuMax3 generated scripts and job queue
  useEffect(() => {
    if (loadingSources) return;
    const timer = setTimeout(() => {
      void refreshVariantPlan();
    }, 180);
    return () => clearTimeout(timer);
  }, [loadingSources, refreshVariantPlan]);

  // Mutators
  const toggleVariant = (variantId: string) => {
    setVariants((prev) =>
      prev.map((v) => (v.variant_id === variantId ? { ...v, enabled: !v.enabled } : v)),
    );
  };

  const applyIntegratorToAll = (nextIntegrator: LlgIntegratorChoice) => {
    setIntegrator(nextIntegrator);
    setVariants((prev) =>
      prev.map((v) => ({
        ...v,
        spec: { ...v.spec, integrator: nextIntegrator },
      })),
    );
  };

  const updateAirbox = (patch: Partial<FemAirboxConfig>) => {
    const mergedAirbox: FemAirboxConfig = { ...airbox, ...patch };
    setAirbox(mergedAirbox);
    setVariants((prev) =>
      prev.map((v) => {
        if (v.spec.discretization !== "fem" || v.spec.fem_demag === "fredkin_koehler") {
          return v;
        }
        return {
          ...v,
          spec: {
            ...v.spec,
            fem_demag: mergedAirbox.boundary,
            fem_airbox: mergedAirbox,
          },
        };
      }),
    );
  };

  const setVariantOverrideScript = (variantId: string, script: string | null) => {
    setVariants((prev) =>
      prev.map((v) => (v.variant_id === variantId ? { ...v, override_script: script } : v)),
    );
  };

  // Build script preview tabs & side-by-side comparison sources (always exposing reference.mx3 when present)
  type ScriptSourceEntry = {
    readonly key: string;
    readonly label: string;
    readonly kind: "mx3" | "base_py" | "variant";
    readonly variant: StudyVariantConfigRecord | null;
  };

  const scriptTabs = useMemo<ScriptSourceEntry[]>(() => {
    const items: ScriptSourceEntry[] = [];
    if (hasMx3Source && effectiveMx3Source.trim().length > 0) {
      items.push({
        key: "__mumax3_oracle__",
        label: includeMumax3Oracle ? "MuMax3 Oracle (.mx3)" : "Oryginał MuMax3 (.mx3)",
        kind: "mx3",
        variant: null,
      });
    }
    for (const v of variants) {
      if (v.enabled) {
        items.push({
          key: v.variant_id,
          label: v.label,
          kind: "variant",
          variant: v,
        });
      }
    }
    return items;
  }, [hasMx3Source, effectiveMx3Source, includeMumax3Oracle, variants]);

  const compareSources = useMemo<ScriptSourceEntry[]>(() => {
    const items: ScriptSourceEntry[] = [...scriptTabs];
    if (effectiveStudyPy.trim().length > 0) {
      // Place base scenario.py after enabled FDM/FEM variants so default comparison pairs
      // MuMax3 (.mx3) ↔ first generated FDM/FEM variant (or FDM ↔ FEM) right away.
      items.push({
        key: "__base_study__",
        label: `Bazowy Fullmag (${version.entrypoint})`,
        kind: "base_py",
        variant: null,
      });
    }
    return items;
  }, [scriptTabs, effectiveStudyPy, version.entrypoint]);

  const effectiveScriptTab = useMemo(() => {
    if (scriptTabs.some((t) => t.key === activeScriptTab)) return activeScriptTab;
    return scriptTabs[0]?.key ?? "";
  }, [scriptTabs, activeScriptTab]);

  const activeTabInfo = scriptTabs.find((t) => t.key === effectiveScriptTab) ?? null;

  const preferredCompareLeft =
    hasMx3Source && effectiveMx3Source.trim().length > 0
      ? "__mumax3_oracle__"
      : (variants.find((v) => v.enabled)?.variant_id ?? "__base_study__");
  const comparePair = resolveComparePairSelection(
    compareSources,
    compareLeftKey,
    compareRightKey,
    preferredCompareLeft,
  );

  const findRenderedJobForSource = (entry: ScriptSourceEntry | null) => {
    if (!renderedPlan || !entry) return null;
    if (entry.kind === "mx3") {
      return renderedPlan.jobs.find((j) => j.spec.engine === "mumax3") ?? null;
    }
    if (entry.kind === "variant" && entry.variant) {
      return renderedPlan.jobs.find((j) => j.variant_id === entry.variant!.variant_id) ?? null;
    }
    return null;
  };

  const persistAsNewVersion = async (plan: RenderVariantsResponse): Promise<ScenarioDetailRecord> => {
    const assertions = definitionAssertionsForVersion(version.version_id, version.manifest.assertions, props.liveDraft);
    const packageFiles: Record<string, string> = {};

    // Preserve companion non-variant package files (e.g. observables.py, fixtures)
    const liveExtra = hasLiveDraftForVersion ? (props.liveDraft?.extraFiles ?? {}) : {};
    const preservedPaths = (version.package_files ?? []).filter(
      (relPath) =>
        relPath !== "scenario.yaml" &&
        relPath !== version.entrypoint &&
        relPath !== "reference.mx3" &&
        !relPath.startsWith("variants/"),
    );
    await Promise.all(
      preservedPaths.map(async (relPath) => {
        if (liveExtra[relPath] !== undefined) {
          packageFiles[relPath] = liveExtra[relPath]!;
          return;
        }
        const loaded = await testlabApi.readVersionFile(version.version_id, relPath).catch(() => null);
        if (loaded) {
          packageFiles[relPath] = loaded.content;
        }
      }),
    );
    for (const [relPath, content] of Object.entries(liveExtra)) {
      if (
        relPath !== "scenario.yaml" &&
        relPath !== version.entrypoint &&
        relPath !== "reference.mx3" &&
        !relPath.startsWith("variants/")
      ) {
        packageFiles[relPath] = content;
      }
    }

    if (hasMx3Source && effectiveMx3Source.trim()) {
      packageFiles["reference.mx3"] = effectiveMx3Source;
    }
    for (const job of plan.jobs) {
      if (
        !job.blocked &&
        job.script_filename &&
        job.script_filename !== version.entrypoint &&
        job.script_filename !== "scenario.yaml"
      ) {
        packageFiles[job.script_filename] = job.effective_script;
      }
    }

    const updated = await testlabApi.createScenarioVersion(scenario.scenario_id, {
      title: version.manifest.title,
      goal: version.goal,
      mode: version.mode,
      ...(version.mode === "ui" && version.ui_scope ? { ui_scope: version.ui_scope } : {}),
      target: version.target,
      profile: version.profile,
      timeout_s: version.timeout_s,
      inputs: version.manifest.inputs,
      steps: version.manifest.steps,
      assertions,
      entrypoint_source: effectiveStudyPy || undefined,
      package_files: packageFiles,
      source_kind:
        hasMx3Source && effectiveMx3Source.trim()
          ? "mx3"
          : (version.source_kind ?? "fullmag_python"),
      study_family: version.study_family ?? null,
      default_variants: variants,
      fidelity_diagnostics: (hasLiveDraftForVersion ? props.liveDraft?.translation?.diagnostics : null) ?? version.fidelity_diagnostics,
      test_level: version.test_level,
      purposes: version.purposes,
      product_area: hasEnabledAirboxFem ? "fem" : version.product_area,
      evidence_tier: version.evidence_tier,
      execution_adapter: version.execution_adapter,
      requested_lane: version.requested_lane,
      watch_paths: version.watch_paths,
    });
    return updated;
  };

  const handleSaveVariantsAsNewVersion = async () => {
    setSavingDefaults(true);
    setActionError(null);
    setActionNotice(null);
    try {
      const freshPlan = await testlabApi.renderStudyVariants(
        buildRenderRequest(),
        scenario.scenario_id,
      );
      setRenderedPlan(freshPlan);
      const updated = await persistAsNewVersion(freshPlan);
      setActionNotice(
        `Zapisano warianty i wygenerowane skrypty jako nową wersję ${updated.latest_version_id}.`,
      );
      props.onVersionCreated(updated, updated.latest_version_id);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
    } finally {
      setSavingDefaults(false);
    }
  };

  const handleLaunchCampaign = async (event: FormEvent) => {
    event.preventDefault();
    if (launching) return;
    setLaunching(true);
    setActionError(null);
    setActionNotice(null);

    try {
      const freshPlan = await testlabApi.renderStudyVariants(
        buildRenderRequest(),
        scenario.scenario_id,
      );
      setRenderedPlan(freshPlan);
      if (freshPlan.runnable_simulations === 0) {
        setActionError("Zaznacz co najmniej jeden dostępny wariant solvera lub MuMax3 Oracle.");
        return;
      }

      let targetVersionId = version.version_id;
      // If user edited or freshly translated scripts in Tab 1 without saving, persist v(N+1) first
      // so the workers execute the exact edited code rather than stale previous version files.
      if (hasLiveDraftForVersion && props.liveDraft?.dirty) {
        const updated = await persistAsNewVersion(freshPlan);
        targetVersionId = updated.latest_version_id;
        props.onVersionCreated(updated, updated.latest_version_id);
      }

      const rev = buildTargetRevisionPayload(props.targetRevision, props.checkouts);
      const resolvedTitle =
        campaignTitle.trim() ||
        `Seria ${freshPlan.runnable_simulations} sym. (${rev.target_ref ?? rev.target_commit?.slice(0, 7) ?? "master"})`;

      const campaign = await testlabApi.createStudyCampaign(scenario.scenario_id, {
        version_id: targetVersionId,
        title: resolvedTitle,
        target_ref_kind: rev.target_ref_kind,
        target_ref: rev.target_ref,
        target_checkout: rev.target_checkout,
        target_commit: rev.target_commit,
        target_node_id: rev.target_node_id,
        force_rerun: rev.force_rerun,
        include_mumax3_oracle: hasMx3Source && includeMumax3Oracle,
        mumax3_include_sweep: hasMx3Source && includeMumax3Oracle && mumax3IncludeSweep,
        mumax3_force_rerun: mumax3ForceRerun,
        baseline_mode:
          hasMx3Source && includeMumax3Oracle ? "oracle_mumax3" : "baseline_variant",
        variants,
        sweep_param_name: effectiveSweep.paramName,
        sweep_param_unit: effectiveSweep.unit,
        sweep_points: effectiveSweep.points,
      });

      props.onCampaignLaunched(campaign);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
    } finally {
      setLaunching(false);
    }
  };

  const blockedCells = capabilities.filter((c) => !c.supported);
  const enabledCount = variants.filter((v) => v.enabled).length;
  const runnableCount = renderedPlan?.runnable_simulations ?? enabledCount + (hasMx3Source && includeMumax3Oracle ? 1 : 0);

  return (
    <form
      className="tl-variants-workspace"
      onSubmit={(e) => void handleLaunchCampaign(e)}
      aria-labelledby="study-variants-form-heading"
      data-testid="study-variants-campaign-tab"
    >
      {sourceLoadError ? (
        <div className="tl-alert tl-alert--danger" role="alert">
          Błąd wczytywania skryptów pakietu: {sourceLoadError}
        </div>
      ) : null}
      {renderError ? (
        <div className="tl-alert tl-alert--danger" role="alert">
          Błąd generowania skryptów wariantów: {renderError}
        </div>
      ) : null}
      {actionError ? (
        <div className="tl-alert tl-alert--danger" role="alert">
          {actionError}
        </div>
      ) : null}
      {actionNotice ? (
        <div className="tl-alert tl-alert--ok" role="status">
          {actionNotice}
        </div>
      ) : null}

      {hasLiveDraftForVersion && props.liveDraft?.dirty ? (
        <div className="tl-fidelity-banner tl-fidelity-banner--warn" role="status">
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
            <div style={{ display: "flex", alignItems: "flex-start", gap: 8, flex: "1 1 320px", minWidth: 0 }}>
              <AlertTriangle size={15} style={{ flex: "none", marginTop: 2 }} aria-hidden="true" />
              <span style={{ lineHeight: 1.45 }}>
                <strong>Używasz niezapisanych zmian z zakładki „1. Skrypt i translacja”.</strong>{" "}
                Uruchomienie kampanii automatycznie zapisze je jako <code>v{scenario.latest_version_number + 1}</code>, razem z edytowanymi kryteriami.
              </span>
            </div>
            <button
              type="button"
              className="fm-button fm-button--ghost"
              style={{ fontSize: 11.5, minHeight: 24, paddingInline: 8, flex: "none" }}
              onClick={props.onOpenDefinition}
            >
              Wróć do skryptu
            </button>
          </div>
        </div>
      ) : null}

      {/* SECTION 1: SOLVER MATRIX + MUMAX3 ORACLE */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 12 }}>
          <div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <SlidersHorizontal size={15} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
              <h3 id="study-variants-form-heading" style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                Konfiguracja kampanii solverów (FDM / FEM / MuMax3)
              </h3>
              <span className="tl-pill tl-pill--solver" data-testid="study-variants-sim-counter">
                <Layers size={11} aria-hidden="true" />
                Zaplanowano: <strong>{runnableCount}</strong> sym.
              </span>
              {hasEnabledAirboxFem ? (
                <span className="tl-pill tl-pill--ui">
                  <Box size={11} aria-hidden="true" />
                  FEM Airbox aktywny
                </span>
              ) : null}
            </div>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 3 }}>
              Zaznacz realizacje Fullmaga i referencję MuMax3, dostosuj Airbox / sweep oraz podejrzyj lub
              zmodyfikuj wygenerowane skrypty przed uruchomieniem kolejki.
            </p>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <label className="tl-inline-control" htmlFor="study-var-integrator">
              <span>Integrator LLG:</span>
              <select
                id="study-var-integrator"
                name="integrator"
                className="tl-select tl-input--mono"
                style={{ width: 116, height: 28, fontSize: 12 }}
                value={integrator}
                onChange={(e) => applyIntegratorToAll(e.target.value as LlgIntegratorChoice)}
              >
                <option value="rk4">rk4</option>
                <option value="rk45">rk45</option>
                <option value="rk23">rk23</option>
                <option value="heun">heun</option>
                <option value="abm3">abm3</option>
              </select>
            </label>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 12, paddingInline: 10 }}
              disabled={renderingPlan || loadingSources}
              onClick={() => void refreshVariantPlan()}
              data-testid="study-variants-regenerate-btn"
            >
              <RefreshCw size={12} className={renderingPlan ? "tl-spin" : undefined} aria-hidden="true" />
              <span>{renderingPlan ? "Generowanie…" : "Wygeneruj skrypty FDM / FEM"}</span>
            </button>
          </div>
        </div>

        {/* MuMax3 Oracle Section (when .mx3 source is present) */}
        {hasMx3Source ? (
          <fieldset className="tl-fieldset tl-fieldset--oracle" style={{ marginBottom: 12 }} data-testid="study-mumax3-oracle-fieldset">
            <legend className="tl-fieldset__legend">
              Symulacja referencyjna MuMax3 Oracle (CUDA GPU · baseline parytetu)
            </legend>
            <div className="tl-checkbox-grid">
              <label className="tl-check-card">
                <input
                  type="checkbox"
                  name="include_mumax3_oracle"
                  checked={includeMumax3Oracle}
                  disabled={requiresOracleParity}
                  onChange={(e) => setIncludeMumax3Oracle(e.target.checked)}
                  data-testid="study-opt-mumax3-oracle"
                />
                <span>
                  <strong>
                    Uruchom referencję w MuMax3 (.mx3)
                    {requiresOracleParity ? " (wymagane przez kryteria MuMax3 Oracle)" : ""}
                  </strong>
                  <small>
                    Uruchamia <code>reference.mx3</code> w MuMax3 CUDA FP32 i automatycznie odczytuje{" "}
                    <code>.ovf</code>, <code>table.txt</code> oraz energie jako wartości oczekiwane.
                  </small>
                </span>
              </label>
              <label className="tl-check-card">
                <input
                  type="checkbox"
                  name="mumax3_include_sweep"
                  checked={mumax3IncludeSweep}
                  disabled={!includeMumax3Oracle || effectiveSweep.points.length === 0}
                  onChange={(e) => setMumax3IncludeSweep(e.target.checked)}
                />
                <span>
                  <strong>MuMax3 dla każdego punktu sweepu</strong>
                  <small>
                    Uruchamia osobny przebieg MuMax3 dla każdego kroku sweepu (zamiast tylko bazowego).
                  </small>
                </span>
              </label>
              <label className="tl-check-card">
                <input
                  type="checkbox"
                  name="mumax3_force_rerun"
                  checked={mumax3ForceRerun}
                  disabled={!includeMumax3Oracle}
                  onChange={(e) => setMumax3ForceRerun(e.target.checked)}
                />
                <span>
                  <strong>Pomiń cache MuMax3 (wymuś przeliczenie)</strong>
                  <small>
                    Domyślnie wynik MuMax3 jest reużywany po hashu SHA-256 skryptu <code>.mx3</code>.
                  </small>
                </span>
              </label>
            </div>
          </fieldset>
        ) : null}

        {/* FDM / FEM Solver Variants Grid */}
        <fieldset className="tl-fieldset">
          <legend className="tl-fieldset__legend">
            Realizacje solverów Fullmag (FDM / FEM · CPU / GPU · FP32 / FP64)
          </legend>
          <div className="tl-variant-grid">
            {variants.map((v) => {
              const isFem = v.spec.discretization === "fem";
              return (
                <label
                  key={v.variant_id}
                  className={`tl-variant-card ${v.enabled ? "tl-variant-card--active" : ""}`}
                  data-testid={`study-variant-${v.variant_id}`}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                    <input
                      type="checkbox"
                      name={`variant_${v.variant_id}`}
                      checked={v.enabled}
                      onChange={() => toggleVariant(v.variant_id)}
                    />
                    <strong style={{ fontSize: 12.5 }}>{v.label}</strong>
                  </div>
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                    <span className="tl-pill tl-pill--mono">
                      {(v.spec.discretization ?? "fdm").toUpperCase()}
                    </span>
                    <span className="tl-pill tl-pill--mono">{v.spec.device.toUpperCase()}</span>
                    <span className="tl-pill tl-pill--mono">
                      {v.spec.precision === "single" ? "FP32" : "FP64"}
                    </span>
                    {isFem && v.spec.fem_demag ? (
                      <span className="tl-pill">{v.spec.fem_demag}</span>
                    ) : null}
                    {v.override_script ? (
                      <span className="tl-pill tl-pill--warn">User Override</span>
                    ) : null}
                  </div>
                </label>
              );
            })}
          </div>

          {blockedCells.length > 0 ? (
            <div className="tl-locked-cells" data-testid="study-locked-capabilities">
              <span className="tl-label" style={{ display: "inline-flex", alignItems: "center", gap: 5 }}>
                <Lock size={12} aria-hidden="true" />
                Kombinacje zablokowane przez planner (brak cichego fallbacku):
              </span>
              <div className="tl-locked-cells__grid">
                {blockedCells.map((cell) => (
                  <div key={cell.cell_id} className="tl-locked-cell" title={cell.reason}>
                    <strong>{cell.label}</strong>
                    <span>{cell.reason}</span>
                  </div>
                ))}
              </div>
            </div>
          ) : null}
        </fieldset>

        {/* FEM Airbox & Gmsh panel — appears immediately when any FEM Airbox variant is selected */}
        {hasEnabledAirboxFem ? (
          <fieldset
            className="tl-fieldset tl-fieldset--fem"
            style={{ marginTop: 12 }}
            data-testid="study-fem-airbox-panel"
          >
            <legend className="tl-fieldset__legend">
              Konfiguracja FEM Airbox i siatki Gmsh (aktualizuje wygenerowany skrypt FEM na żywo)
            </legend>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                flexWrap: "wrap",
                gap: 8,
                marginBottom: 10,
              }}
            >
              <div className="tl-segmented" role="group" aria-label="Tryb FEM Airbox i siatki">
                <button
                  type="button"
                  className="tl-segmented__btn"
                  aria-pressed={airbox.mode === "auto"}
                  onClick={() => updateAirbox({ mode: "auto" })}
                  data-testid="study-airbox-mode-auto"
                >
                  Automatyczny (automesh — zalecany)
                </button>
                <button
                  type="button"
                  className="tl-segmented__btn"
                  aria-pressed={airbox.mode === "manual"}
                  onClick={() => updateAirbox({ mode: "manual" })}
                  data-testid="study-airbox-mode-manual"
                >
                  Ręczny (manual padding / Gmsh)
                </button>
              </div>
              <span style={{ fontSize: 11.5, color: "var(--fm-text-secondary)" }}>
                {airbox.mode === "auto"
                  ? "Automatyczny dobór dotyczy izolowanych geometrii z demagnetyzacją Poissona i analitycznym stanem początkowym. Przy przemiataniach NX/NY/NZ siatkę określa wariant przestrzenny."
                  : "Ręczne wymiary Airboxa (padding × rozmiar obiektu) oraz jawna gradacja Gmsh."}
              </span>
            </div>
            {airbox.mode === "auto" ? (
              <div className="tl-form-grid tl-form-grid--5">
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-bound">Warunek brzegowy</label>
                  <select
                    id="st-ab-bound"
                    name="airbox_boundary"
                    className="tl-select"
                    value={airbox.boundary}
                    onChange={(e) =>
                      updateAirbox({ boundary: e.target.value as FemAirboxConfig["boundary"] })
                    }
                  >
                    <option value="poisson_robin">Poisson-Robin (MFEM)</option>
                    <option value="poisson_dirichlet">Poisson-Dirichlet (MFEM)</option>
                  </select>
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-hmax">Limit pilota h_max (nm)</label>
                  <input
                    id="st-ab-hmax"
                    name="airbox_hmax_nm"
                    type="number"
                    step="any"
                    min="0.5"
                    className="tl-input tl-input--mono"
                    value={airbox.hmax_nm}
                    onChange={(e) => updateAirbox({ hmax_nm: Number(e.target.value) || 8 })}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-atol">field_atol (A/m, opc.)</label>
                  <input
                    id="st-ab-atol"
                    name="airbox_field_atol"
                    type="number"
                    step="any"
                    min={Number.MIN_VALUE}
                    placeholder="domyślnie 1000"
                    className="tl-input tl-input--mono"
                    value={airbox.field_atol ?? ""}
                    onChange={(e) => updateAirbox({ field_atol: e.target.value === "" ? null : e.target.valueAsNumber })}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-rtol">field_rtol (opc.)</label>
                  <input
                    id="st-ab-rtol"
                    name="airbox_field_rtol"
                    type="number"
                    step="any"
                    min="0"
                    placeholder="domyślnie 0.02"
                    className="tl-input tl-input--mono"
                    value={airbox.field_rtol ?? ""}
                    onChange={(e) => updateAirbox({ field_rtol: e.target.value === "" ? null : e.target.valueAsNumber })}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-dofs">max_dofs (opc.)</label>
                  <input
                    id="st-ab-dofs"
                    name="airbox_max_dofs"
                    type="number"
                    step="1"
                    min="1"
                    max={Number.MAX_SAFE_INTEGER}
                    placeholder="bez limitu P2"
                    className="tl-input tl-input--mono"
                    value={airbox.max_dofs ?? ""}
                    onChange={(e) => updateAirbox({ max_dofs: e.target.value === "" ? null : e.target.valueAsNumber })}
                  />
                </div>
              </div>
            ) : (
              <div className="tl-form-grid tl-form-grid--5">
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-bound">Warunek brzegowy</label>
                  <select
                    id="st-ab-bound"
                    name="airbox_boundary"
                    className="tl-select"
                    value={airbox.boundary}
                    onChange={(e) =>
                      updateAirbox({ boundary: e.target.value as FemAirboxConfig["boundary"] })
                    }
                  >
                    <option value="poisson_robin">Poisson-Robin (MFEM)</option>
                    <option value="poisson_dirichlet">Poisson-Dirichlet (MFEM)</option>
                  </select>
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-pad">Airbox padding (× rozmiar)</label>
                  <input
                    id="st-ab-pad"
                    name="airbox_padding"
                    type="number"
                    step="any"
                    min="1.5"
                    max="10"
                    className="tl-input tl-input--mono"
                    value={airbox.padding_factor}
                    onChange={(e) => updateAirbox({ padding_factor: Number(e.target.value) || 3 })}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-hmax">Gmsh h_max (nm)</label>
                  <input
                    id="st-ab-hmax"
                    name="airbox_hmax_nm"
                    type="number"
                    step="any"
                    min="0.5"
                    className="tl-input tl-input--mono"
                    value={airbox.hmax_nm}
                    onChange={(e) => updateAirbox({ hmax_nm: Number(e.target.value) || 8 })}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-hmin">Gmsh h_min (nm)</label>
                  <input
                    id="st-ab-hmin"
                    name="airbox_hmin_nm"
                    type="number"
                    step="any"
                    min="0.2"
                    className="tl-input tl-input--mono"
                    value={airbox.hmin_nm ?? 2}
                    onChange={(e) => updateAirbox({ hmin_nm: Number(e.target.value) || 2 })}
                  />
                </div>
                <div className="tl-field">
                  <label className="tl-label" htmlFor="st-ab-grow">Growth rate</label>
                  <input
                    id="st-ab-grow"
                    name="airbox_growth_rate"
                    type="number"
                    step="any"
                    min="1.05"
                    max="2.5"
                    className="tl-input tl-input--mono"
                    value={airbox.growth_rate}
                    onChange={(e) => updateAirbox({ growth_rate: Number(e.target.value) || 1.35 })}
                  />
                </div>
              </div>
            )}
            <div
              style={{
                display: "flex",
                alignItems: "center",
                flexWrap: "wrap",
                gap: 14,
                marginTop: 10,
                paddingTop: 10,
                borderTop: "1px solid var(--fm-border-subtle)",
              }}
            >
              <div className="tl-field" style={{ minWidth: 190, margin: 0 }}>
                <label className="tl-label" htmlFor="st-ab-opt">Optymalizacja siatki Gmsh</label>
                <select
                  id="st-ab-opt"
                  name="airbox_optimize"
                  className="tl-select"
                  data-testid="study-airbox-optimize"
                  value={airbox.optimize ?? "Netgen"}
                  onChange={(e) =>
                    updateAirbox({
                      optimize: e.target.value as NonNullable<FemAirboxConfig["optimize"]>,
                    })
                  }
                >
                  <option value="Netgen">Netgen (zalecana · HXT + Netgen)</option>
                  <option value="Gmsh">Gmsh (lokalna optymalizacja)</option>
                  <option value="None">Wyłączona (bez optymalizacji)</option>
                </select>
              </div>
              {airbox.mode === "auto" ? (
                <label
                  style={{
                    display: "inline-flex",
                    alignItems: "center",
                    gap: 8,
                    fontSize: 12,
                    color: "var(--fm-text-primary)",
                    cursor: "pointer",
                    paddingTop: 16,
                  }}
                >
                  <input
                    type="checkbox"
                    data-testid="study-airbox-force"
                    checked={Boolean(airbox.force)}
                    onChange={(e) => updateAirbox({ force: e.target.checked })}
                  />
                  <span>
                    <strong>Wymuś auto-sizing (<code>force=True</code>)</strong> — pozwala <code>automesh</code> i <code>airbox.auto</code> nadpisać limity rozmiaru, gradacji i warstw thin-film
                  </span>
                </label>
              ) : null}
            </div>
          </fieldset>
        ) : null}

        {/* Sweep Parameter Selector (including arbitrary custom parameter) */}
        <fieldset className="tl-fieldset" style={{ marginTop: 12 }}>
          <legend className="tl-fieldset__legend">Sweep zbieżności (Δt, siatka nx lub własny parametr)</legend>
          <div className="tl-sweep-row">
            {(["none", "dt_fs", "nx_grid", "custom"] as const).map((pid) => (
              <label key={pid} className="tl-radio-pill">
                <input
                  type="radio"
                  name="study-sweep-preset"
                  checked={sweepPreset === pid}
                  onChange={() => setSweepPreset(pid)}
                  data-testid={`study-sweep-${pid}`}
                />
                <span>
                  {pid === "custom" ? "Własny parametr (uniwersalny)" : PRESET_SWEEPS[pid].label}
                </span>
              </label>
            ))}
          </div>

          {sweepPreset === "custom" ? (
            <div className="tl-form-grid" style={{ marginTop: 10 }}>
              <div className="tl-field">
                <label className="tl-label" htmlFor="st-sw-name">Nazwa parametru</label>
                <input
                  id="st-sw-name"
                  name="sweep_param_name"
                  className="tl-input tl-input--mono"
                  placeholder="np. dt, nx, alpha, Ku1"
                  value={customParamName}
                  onChange={(e) => setCustomParamName(e.target.value)}
                />
              </div>
              <div className="tl-field">
                <label className="tl-label" htmlFor="st-sw-unit">Jednostka</label>
                <input
                  id="st-sw-unit"
                  name="sweep_param_unit"
                  className="tl-input tl-input--mono"
                  placeholder="np. fs, cells, 1"
                  value={customParamUnit}
                  onChange={(e) => setCustomParamUnit(e.target.value)}
                />
              </div>
              <div className="tl-field">
                <label className="tl-label" htmlFor="st-sw-vals">Wartości (po przecinku)</label>
                <input
                  id="st-sw-vals"
                  name="sweep_values"
                  className="tl-input tl-input--mono"
                  placeholder="np. 40, 20, 10"
                  value={customValuesText}
                  onChange={(e) => setCustomValuesText(e.target.value)}
                />
              </div>
            </div>
          ) : null}
        </fieldset>
      </div>

      {/* SECTION 2: LIVE GENERATED & EDITABLE FDM / FEM / MUMAX3 SCRIPTS */}
      <div className="tl-surface-card" data-testid="study-generated-scripts-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <Sparkles size={15} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
              <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                Wygenerowane skrypty dla zaznaczonych solverów (podgląd, edycja i porównanie)
              </h3>
            </div>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 3 }}>
              Każdy zaznaczony wariant dostaje własny skrypt z konfiguracją urządzenia, precyzji,
              integratora i (dla FEM) Airbox/Gmsh. Możesz porównać dwa skrypty obok siebie (np. MuMax3 ↔ FDM lub FDM ↔ FEM) lub edytować wybrany wariant przed startem.
            </p>
          </div>
          {compareSources.length >= 2 ? (
            <div className="tl-segmented" role="group" aria-label="Tryb podglądu skryptów wariantów">
              <button
                type="button"
                className="tl-segmented__btn"
                aria-pressed={scriptViewMode === "single"}
                onClick={() => setScriptViewMode("single")}
                data-testid="study-variants-single-btn"
              >
                <FileCode2 size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                Pojedynczy skrypt
              </button>
              <button
                type="button"
                className="tl-segmented__btn"
                aria-pressed={scriptViewMode === "compare"}
                onClick={() => setScriptViewMode("compare")}
                data-testid="study-variants-compare-btn"
              >
                <Columns2 size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                Porównaj obok siebie
              </button>
            </div>
          ) : null}
        </div>

        {scriptTabs.length === 0 && compareSources.length === 0 ? (
          <div className="tl-alert" role="status">
            Zaznacz co najmniej jeden wariant solvera powyżej (FDM, FEM lub MuMax3), aby wygenerować i podejrzeć jego skrypt.
          </div>
        ) : scriptViewMode === "compare" && compareSources.length >= 2 ? (
          <div className="tl-split-editor" data-testid="study-variants-split-editor">
            {(
              [
                {
                  side: "left" as const,
                  selectedKey: comparePair.leftKey,
                  onSelect: setCompareLeftKey,
                  selectTestId: "study-compare-left-select",
                  editorTestId: "study-compare-left-editor",
                  paneLabel: "Lewy skrypt",
                },
                {
                  side: "right" as const,
                  selectedKey: comparePair.rightKey,
                  onSelect: setCompareRightKey,
                  selectTestId: "study-compare-right-select",
                  editorTestId: "study-compare-right-editor",
                  paneLabel: "Prawy skrypt",
                },
              ] as const
            ).map((pane) => {
              const entry =
                compareSources.find((item) => item.key === pane.selectedKey) ??
                compareSources[0] ??
                null;
              const job = findRenderedJobForSource(entry);
              return (
                <div key={pane.side} className="tl-field">
                  <div className="tl-split-pane-header">
                    <select
                      className="tl-select tl-input--mono"
                      aria-label={`Wybierz ${pane.paneLabel.toLowerCase()} do porównania`}
                      value={entry?.key ?? ""}
                      onChange={(e) => pane.onSelect(e.target.value)}
                      data-testid={pane.selectTestId}
                    >
                      {compareSources.map((src) => (
                        <option key={src.key} value={src.key}>
                          {src.label}
                        </option>
                      ))}
                    </select>
                    {entry?.variant?.override_script ? (
                      <button
                        type="button"
                        className="fm-button fm-button--ghost"
                        style={{ fontSize: 11, paddingInline: 8, minHeight: 24, flex: "none", whiteSpace: "nowrap" }}
                        onClick={() => setVariantOverrideScript(entry.variant!.variant_id, null)}
                      >
                        <RotateCcw size={11} aria-hidden="true" />
                        <span>Przywróć auto</span>
                      </button>
                    ) : entry && entry.kind !== "variant" ? (
                      <button
                        type="button"
                        className="fm-button fm-button--ghost"
                        style={{ fontSize: 11, paddingInline: 8, minHeight: 24, flex: "none", whiteSpace: "nowrap" }}
                        onClick={props.onOpenDefinition}
                      >
                        <span>Edytuj w zakł. 1</span>
                      </button>
                    ) : null}
                  </div>
                  {entry?.kind === "mx3" ? (
                    <FullmagCodeEditor
                      language="mx3"
                      fileLabel={job?.script_filename ?? "reference.mx3"}
                      readOnly
                      ariaLabel={`${pane.paneLabel}: ${entry.label}`}
                      value={job?.effective_script ?? effectiveMx3Source}
                      minHeight={320}
                      maxHeight={540}
                      testId={pane.editorTestId}
                    />
                  ) : entry?.kind === "base_py" ? (
                    <FullmagCodeEditor
                      language="python"
                      fileLabel={version.entrypoint}
                      readOnly
                      ariaLabel={`${pane.paneLabel}: ${entry.label}`}
                      value={effectiveStudyPy}
                      minHeight={320}
                      maxHeight={540}
                      testId={pane.editorTestId}
                    />
                  ) : entry?.variant ? (
                    <FullmagCodeEditor
                      language="python"
                      fileLabel={job?.script_filename ?? `variants/${entry.variant.variant_id}.py`}
                      statusBadge={entry.variant.override_script ? "Override" : null}
                      ariaLabel={`${pane.paneLabel}: ${entry.label}`}
                      value={entry.variant.override_script ?? job?.effective_script ?? effectiveStudyPy}
                      onChange={(next) => setVariantOverrideScript(entry.variant!.variant_id, next)}
                      minHeight={320}
                      maxHeight={540}
                      testId={pane.editorTestId}
                    />
                  ) : null}
                </div>
              );
            })}
          </div>
        ) : (
          <>
            <div className="tl-variant-script-tabs" role="tablist" aria-label="Wygenerowane skrypty wariantów">
              {scriptTabs.map((tab) => (
                <button
                  key={tab.key}
                  type="button"
                  role="tab"
                  aria-selected={effectiveScriptTab === tab.key}
                  className="tl-center-tab"
                  onClick={() => setActiveScriptTab(tab.key)}
                  data-testid={`study-script-tab-${tab.key}`}
                >
                  <Cpu size={12} aria-hidden="true" />
                  <span>{tab.label}</span>
                  {tab.variant?.override_script ? (
                    <span className="tl-pill tl-pill--warn" style={{ height: 17, fontSize: 10 }}>
                      Override
                    </span>
                  ) : null}
                </button>
              ))}
            </div>

            {activeTabInfo ? (() => {
              const activeRenderedJob = findRenderedJobForSource(activeTabInfo);
              return (
                <div style={{ marginTop: 8 }}>
                  <div
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      alignItems: "center",
                      flexWrap: "wrap",
                      gap: 8,
                      marginBottom: 6,
                    }}
                  >
                    <span style={{ fontSize: 11.5, color: "var(--fm-text-secondary)" }}>
                      Plik wykonywany przez workera:{" "}
                      <code className="tl-mono">
                        {activeRenderedJob?.script_filename ??
                          (activeTabInfo.kind === "mx3"
                            ? "reference.mx3"
                            : `variants/${activeTabInfo.variant?.variant_id}.py`)}
                      </code>{" "}
                      · Źródło:{" "}
                      <strong>
                        {activeTabInfo.kind === "mx3"
                          ? "MuMax3 (.mx3)"
                          : activeTabInfo.variant?.override_script
                            ? "Edytowany ręcznie (User Override)"
                            : "Auto-generowany (live z planera)"}
                      </strong>
                    </span>
                    {activeTabInfo.variant?.override_script ? (
                      <button
                        type="button"
                        className="fm-button fm-button--ghost"
                        style={{ fontSize: 11, paddingInline: 8, minHeight: 24 }}
                        onClick={() => setVariantOverrideScript(activeTabInfo.variant!.variant_id, null)}
                      >
                        <RotateCcw size={11} aria-hidden="true" />
                        <span>Przywróć auto-generowany</span>
                      </button>
                    ) : null}
                  </div>

                  {activeTabInfo.kind === "mx3" ? (
                    <>
                      <FullmagCodeEditor
                        language="mx3"
                        fileLabel={activeRenderedJob?.script_filename ?? "reference.mx3"}
                        readOnly
                        ariaLabel="Skrypt referencyjny MuMax3 (.mx3)"
                        value={activeRenderedJob?.effective_script ?? effectiveMx3Source}
                        minHeight={300}
                        maxHeight={520}
                        testId="study-variant-script-editor"
                      />
                      <p style={{ margin: "4px 0 0", fontSize: 11, color: "var(--fm-text-muted)" }}>
                        Edycja <code>reference.mx3</code> dostępna w zakładce „1. Skrypt i translacja”.
                      </p>
                    </>
                  ) : (
                    <FullmagCodeEditor
                      language="python"
                      fileLabel={
                        activeRenderedJob?.script_filename ??
                        `variants/${activeTabInfo.variant?.variant_id}.py`
                      }
                      statusBadge={activeTabInfo.variant?.override_script ? "Override" : null}
                      ariaLabel={`Wygenerowany skrypt wariantu ${activeTabInfo.label}`}
                      value={
                        activeTabInfo.variant?.override_script ??
                        activeRenderedJob?.effective_script ??
                        effectiveStudyPy
                      }
                      onChange={(next) => {
                        if (activeTabInfo.variant) {
                          setVariantOverrideScript(activeTabInfo.variant.variant_id, next);
                        }
                      }}
                      minHeight={320}
                      maxHeight={540}
                      testId="study-variant-script-editor"
                    />
                  )}
                </div>
              );
            })() : null}
          </>
        )}
      </div>

      {/* SECTION 3: PLANNED QUEUE & LAUNCH CAMPAIGN */}
      <div className="tl-surface-card" data-testid="study-campaign-queue-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 12 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Plan kolejki kampanii i uruchomienie (
              {formatPolishCount(renderedPlan?.runnable_simulations ?? runnableCount, [
                "symulacja",
                "symulacje",
                "symulacji",
              ])}
              )
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              System automatycznie zakolejkuje wszystkie wybrane warianty, rozdzieli je pomiędzy workery CPU / GPU / MuMax3 i połączy wyniki w jednym grafie DAG.
            </p>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 12, paddingInline: 11 }}
              disabled={savingDefaults || launching || runnableCount === 0}
              onClick={() => void handleSaveVariantsAsNewVersion()}
              data-testid="study-save-variants-version-btn"
            >
              <Save size={13} aria-hidden="true" />
              <span>
                {savingDefaults
                  ? "Zapisywanie…"
                  : `Zapisz warianty jako v${scenario.latest_version_number + 1}`}
              </span>
            </button>
            <button
              type="submit"
              className="fm-button fm-button--primary"
              style={{ fontSize: 12.5, paddingInline: 16 }}
              disabled={launching || runnableCount === 0}
              data-testid="study-launch-campaign-btn"
            >
              <Play size={14} aria-hidden="true" />
              <span>
                {launching
                  ? "Kolejkowanie kampanii…"
                  : hasLiveDraftForVersion && props.liveDraft?.dirty
                    ? `Zapisz v${scenario.latest_version_number + 1} i uruchom kampanię (${renderedPlan?.runnable_simulations ?? runnableCount})`
                    : `Uruchom kampanię (${renderedPlan?.runnable_simulations ?? runnableCount} symulacji)`}
              </span>
            </button>
          </div>
        </div>

        <div className="tl-form-grid" style={{ marginBottom: 12 }}>
          <div className="tl-field">
            <label className="tl-label" htmlFor="st-camp-title">
              Nazwa kampanii (opcjonalna)
            </label>
            <input
              id="st-camp-title"
              name="campaign_title"
              className="tl-input"
              placeholder={`${scenario.title} — seria porównawcza`}
              value={campaignTitle}
              onChange={(e) => setCampaignTitle(e.target.value)}
            />
          </div>
          <div className="tl-field">
            <span className="tl-label">Podział zadań na workery</span>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6, paddingTop: 4 }}>
              {(renderedPlan?.worker_summary ?? []).length === 0 ? (
                <span className="tl-pill">Brak zaplanowanych zadań</span>
              ) : (
                renderedPlan!.worker_summary.map((ws) => (
                  <span key={`${ws.environment_id}-${ws.worker_hint}`} className="tl-pill">
                    <Server size={11} aria-hidden="true" />
                    <span>
                      {ws.worker_hint}: <strong>{ws.job_count}</strong>
                    </span>
                  </span>
                ))
              )}
              {(renderedPlan?.blocked_simulations ?? 0) > 0 ? (
                <span className="tl-pill tl-pill--danger">
                  Zablokowane: {renderedPlan!.blocked_simulations}
                </span>
              ) : (
                <span className="tl-pill tl-pill--ok">
                  <CheckCircle2 size={11} aria-hidden="true" />0 blokad
                </span>
              )}
            </div>
          </div>
        </div>

        {(renderedPlan?.jobs ?? []).length > 0 ? (
          <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Tabela zaplanowanych zadań kampanii">
            <table className="tl-table">
              <thead>
                <tr>
                  <th scope="col" style={{ width: 38 }}>#</th>
                  <th scope="col">Wariant / Punkt</th>
                  <th scope="col">Silnik i precyzja</th>
                  <th scope="col">Skrypt</th>
                  <th scope="col">Worker / Środowisko</th>
                  <th scope="col">Cache</th>
                </tr>
              </thead>
              <tbody>
                {renderedPlan!.jobs.map((job) => (
                  <tr key={job.node_id} style={{ opacity: job.blocked ? 0.55 : 1 }}>
                    <td className="tl-mono">{job.job_index}</td>
                    <td>
                      <strong>{job.label}</strong>
                      {job.blocked ? (
                        <div style={{ fontSize: 11, color: "var(--fm-danger-text, #f38ba8)" }}>
                          Zablokowane: {job.block_reason}
                        </div>
                      ) : null}
                    </td>
                    <td>
                      <span className="tl-pill tl-pill--mono">
                        {job.spec.engine === "mumax3"
                          ? "MuMax3 CUDA FP32"
                          : `${(job.spec.discretization ?? "fdm").toUpperCase()} ${job.spec.device.toUpperCase()} ${job.spec.precision === "single" ? "FP32" : "FP64"}`}
                      </span>
                    </td>
                    <td>
                      <code style={{ fontSize: 11 }}>{job.script_filename}</code>{" "}
                      {job.script_source === "user_override" ? (
                        <span className="tl-pill tl-pill--warn">Override</span>
                      ) : null}
                    </td>
                    <td style={{ fontSize: 11.5 }}>{job.preferred_worker_hint}</td>
                    <td style={{ fontSize: 11, color: "var(--fm-text-secondary)" }}>
                      {job.cache_policy}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : null}
      </div>
    </form>
  );
}
