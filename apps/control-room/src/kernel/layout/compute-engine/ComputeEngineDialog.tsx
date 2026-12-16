"use client";

import {
  AlertTriangle,
  ArrowDown,
  Check,
  ChevronRight,
  Cloud,
  Copy,
  Cpu,
  HardDrive,
  Layers,
  Play,
  RefreshCw,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Square,
  Zap,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";

import type {
  EngineTarget,
  LocalExecutionLane,
  MicroLabPoolFailurePolicy,
  MicroLabPoolPartition,
  MicroLabRequestedDevice,
  RemoteEnginePolicy,
  StageFamilyId,
  TransferMode,
} from "@/kernel/api/apiTypes";
import { useKernel } from "@/kernel/KernelContext";
import { useProjectDocumentSnapshot } from "@/kernel/persistence/ProjectDocumentStatus";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { useRemoteEngine } from "@/kernel/resources/useRemoteEngine";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { toast } from "@/shared/ui/toastStore";

import {
  applyGroupRouting,
  applyRoutingPreset,
  describeHandoff,
  detectActivePreset,
  extractStudyDagStages,
  formatBytesCompact,
  formatEngineTargetShort,
  formatMinutesAsLabel,
  groupCatalogStages,
  MULTI_DAY_JWT_WARNING_MINUTES,
  RESERVED_DURATION_PRESETS,
  resolveEffectiveTarget,
  validateGpuPartitionChoice,
  type RoutingPresetId,
} from "./computeEngineModel";

export interface ComputeEngineDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly onNavigateToHomeSection?: (section: "settings" | "microlab") => void;
}

type ModalTab = "routing" | "resources" | "transfer";

interface CatalogProject {
  readonly id: number;
  readonly name: string;
}

const LOCAL_LANES: readonly { readonly value: LocalExecutionLane; readonly label: string }[] = [
  { value: "auto", label: "Auto (Planner)" },
  { value: "fdm_cpu", label: "FDM CPU" },
  { value: "fdm_gpu", label: "FDM GPU" },
  { value: "fem_cpu", label: "FEM CPU" },
  { value: "fem_gpu", label: "FEM GPU" },
];

const ENGINE_TARGETS: readonly { readonly value: EngineTarget; readonly label: string }[] = [
  { value: "local", label: "Local" },
  { value: "pcss_reserved", label: "Reserved" },
  { value: "pcss_per_compute", label: "Queue" },
];

const TRANSFER_MODES: readonly {
  readonly value: TransferMode;
  readonly title: string;
  readonly description: string;
}[] = [
  {
    value: "smart_sync",
    title: "Smart Sync (Recommended)",
    description:
      "Immediately downloads scalars, tables, spectra, logs, and states needed by downstream local stages. Heavy 3D .zarr fields sync on demand or in background.",
  },
  {
    value: "full_mirror",
    title: "Full Local Mirror",
    description:
      "Downloads every generated .zarr snapshot and field archive into <project>/runs/<run_id>/ immediately after each stage.",
  },
  {
    value: "metadata_only",
    title: "Metadata & Logs Only",
    description:
      "Downloads logs, provenance, and file manifests only; pull heavy .zarr outputs manually when inspecting.",
  },
];

export function ComputeEngineDialog({
  open,
  onOpenChange,
  onNavigateToHomeSection,
}: ComputeEngineDialogProps) {
  const kernel = useKernel();
  const sessionIdentity = useSessionResourceIdentity();
  const projectSnapshot = useProjectDocumentSnapshot();
  const sceneResource = useSceneResource({ enabled: open && sessionIdentity !== null });
  const engine = useRemoteEngine({ enabled: open, pollActive: open });

  const [tab, setTab] = useState<ModalTab>("routing");
  const [filterText, setFilterText] = useState("");
  const [draft, setDraft] = useState<RemoteEnginePolicy | null>(null);
  const [reservationName, setReservationName] = useState("Fullmag GPU Reserve");
  const [projects, setProjects] = useState<readonly CatalogProject[]>([]);
  const [copiedPython, setCopiedPython] = useState(false);

  const effectivePolicy = draft ?? engine.policy;
  const isDirty = draft !== null;

  const handleDialogOpenChange = useCallback(
    (nextOpen: boolean) => {
      if (!nextOpen) {
        setDraft(null);
        setFilterText("");
      }
      onOpenChange(nextOpen);
    },
    [onOpenChange],
  );

  // Fetch available MicroLab projects when signed in & dialog open.
  useEffect(() => {
    if (!open || !engine.signedIn || !engine.sessionHandle) return;
    const controller = new AbortController();
    void kernel.api.microLab
      .queue(engine.sessionHandle, { operation: "catalog" }, controller.signal)
      .then((reply) => {
        if (controller.signal.aborted) return;
        if (reply.operation === "catalog" && Array.isArray(reply.projects)) {
          setProjects(reply.projects);
        }
      })
      .catch(() => {
        // Non-fatal: manual project_id input stays usable if catalog is temporarily unavailable.
      });
    return () => controller.abort();
  }, [open, engine.signedIn, engine.sessionHandle, kernel.api.microLab]);

  const workspaceProjectId =
    projectSnapshot.state === "ready" ? projectSnapshot.resource.project_id : undefined;

  const studyStages = useMemo(
    () => extractStudyDagStages(sceneResource.data),
    [sceneResource.data],
  );

  const groupedCatalog = useMemo(
    () => groupCatalogStages(engine.catalog, filterText),
    [engine.catalog, filterText],
  );

  const activePreset = useMemo(
    () => detectActivePreset(effectivePolicy, engine.catalog),
    [effectivePolicy, engine.catalog],
  );

  const gpuValidationError = validateGpuPartitionChoice(
    effectivePolicy.pcss_defaults.requested_device,
    effectivePolicy.pcss_defaults.partition,
  );

  const durationIndex = useMemo(() => {
    const mins = effectivePolicy.pcss_defaults.reserved_duration_minutes;
    const exact = RESERVED_DURATION_PRESETS.findIndex((p) => p.minutes === mins);
    if (exact >= 0) return exact;
    let best = 0;
    for (let i = 0; i < RESERVED_DURATION_PRESETS.length; i++) {
      if (
        Math.abs(RESERVED_DURATION_PRESETS[i]!.minutes - mins) <
        Math.abs(RESERVED_DURATION_PRESETS[best]!.minutes - mins)
      ) {
        best = i;
      }
    }
    return best;
  }, [effectivePolicy.pcss_defaults.reserved_duration_minutes]);

  const jwtMultiDayWarning =
    effectivePolicy.pcss_defaults.reserved_duration_minutes > MULTI_DAY_JWT_WARNING_MINUTES &&
    !engine.hostTokenSaved;

  const updateDraft = useCallback(
    (updater: (current: RemoteEnginePolicy) => RemoteEnginePolicy) => {
      setDraft((prev) => updater(prev ?? engine.policy));
    },
    [engine.policy],
  );

  const handleApplyPreset = (preset: RoutingPresetId) => {
    updateDraft((cur) => applyRoutingPreset(cur, preset, engine.catalog));
  };

  const handleGroupBulk = (groupId: StageFamilyId, target: EngineTarget) => {
    updateDraft((cur) => applyGroupRouting(cur, groupId, target, engine.catalog));
  };

  const handleStageKindTarget = (stageKind: string, target: EngineTarget) => {
    updateDraft((cur) => ({
      ...cur,
      stage_kind_routes: {
        ...cur.stage_kind_routes,
        [stageKind]: target,
      },
    }));
  };

  const handleStageInstanceOverride = (stageId: string, value: string) => {
    updateDraft((cur) => {
      const nextOverrides = { ...cur.stage_overrides };
      if (value === "inherit") {
        delete nextOverrides[stageId];
      } else {
        nextOverrides[stageId] = value as EngineTarget;
      }
      return { ...cur, stage_overrides: nextOverrides };
    });
  };

  const handleSavePolicy = async () => {
    if (gpuValidationError) return;
    const saved = await engine.updatePolicy(effectivePolicy);
    if (saved) {
      setDraft(null);
      toast.success("Compute Engine routing policy saved");
    }
  };

  const handleReserve = async () => {
    if (gpuValidationError) return;
    const projectId = effectivePolicy.pcss_defaults.project_id ?? projects[0]?.id;
    if (!projectId) {
      toast.error("Select a MicroLab project before reserving PCSS resources.");
      return;
    }
    await engine.createReservation({
      name: reservationName.trim() || "Fullmag Reserved Engine",
      project_id: projectId,
      workspace_project_id: workspaceProjectId,
      partition: effectivePolicy.pcss_defaults.partition,
      requested_device: effectivePolicy.pcss_defaults.requested_device,
      num_cpus: effectivePolicy.pcss_defaults.num_cpus,
      memory_gb: effectivePolicy.pcss_defaults.memory_gb,
      duration_minutes: effectivePolicy.pcss_defaults.reserved_duration_minutes,
      idle_auto_release_minutes: effectivePolicy.pcss_defaults.idle_auto_release_minutes,
    });
  };

  const handleCopyPython = async () => {
    const snippet = engine.canonicalPythonSnippet;
    if (!snippet) return;
    try {
      await navigator.clipboard.writeText(snippet);
      setCopiedPython(true);
      window.setTimeout(() => setCopiedPython(false), 1800);
    } catch {
      toast.error("Could not copy Python snippet to clipboard.");
    }
  };

  const selectedProjectId = effectivePolicy.pcss_defaults.project_id ?? projects[0]?.id ?? "";

  return (
    <Dialog open={open} onOpenChange={handleDialogOpenChange}>
      <DialogContent
        className="fm-compute-engine-dialog"
        aria-describedby="fm-compute-engine-description"
      >
        <DialogHeader>
          <div className="fm-compute-engine-dialog__header">
            <div>
              <DialogTitle>Compute Engine</DialogTitle>
              <DialogDescription id="fm-compute-engine-description">
                {engine.microLabEnabled
                  ? "Configure local execution lanes and optional hybrid PCSS / MicroLab multi-stage compute routing."
                  : "Configure local solver execution lanes. Enable MicroLab in Settings to unlock remote PCSS engines."}
              </DialogDescription>
            </div>

            {engine.microLabEnabled && engine.signedIn ? (
              <div
                className="fm-compute-engine-dialog__tabs"
                role="tablist"
                aria-label="Compute Engine sections"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "routing"}
                  className="fm-compute-engine-dialog__tab"
                  onClick={() => setTab("routing")}
                >
                  <Layers size={13} aria-hidden="true" />
                  <span>1. All Stages ({engine.catalog.compute_stages.length}) &amp; DAG</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "resources"}
                  className="fm-compute-engine-dialog__tab"
                  onClick={() => setTab("resources")}
                >
                  <Server size={13} aria-hidden="true" />
                  <span>2. Resources (30m–7d)</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "transfer"}
                  className="fm-compute-engine-dialog__tab"
                  onClick={() => setTab("transfer")}
                >
                  <HardDrive size={13} aria-hidden="true" />
                  <span>3. Files, .zarr &amp; Python</span>
                </button>
              </div>
            ) : null}
          </div>
        </DialogHeader>

        <div className="fm-dialog__body fm-compute-engine-dialog__body">
          {engine.error ? (
            <div
              className="fm-compute-engine-dialog__banner fm-compute-engine-dialog__banner--danger"
              role="alert"
            >
              <span>{engine.error}</span>
              <Button size="sm" variant="ghost" onClick={() => void engine.refresh()}>
                <RefreshCw size={12} aria-hidden="true" />
                Retry
              </Button>
            </div>
          ) : null}

          {gpuValidationError ? (
            <div
              className="fm-compute-engine-dialog__banner fm-compute-engine-dialog__banner--danger"
              role="alert"
            >
              <span>
                <AlertTriangle
                  size={14}
                  aria-hidden="true"
                  style={{ display: "inline", marginRight: 6, verticalAlign: "text-bottom" }}
                />
                {gpuValidationError}
              </span>
            </div>
          ) : null}

          {/* STRICT OPT-IN GATE: MicroLab Disabled -> Pure Local Compute Configuration */}
          {!engine.microLabEnabled ? (
            <>
              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <h3 className="fm-compute-engine-dialog__card-title">Local Execution Lane</h3>
                  <span className="fm-compute-engine-dialog__badge">Local Mode</span>
                </div>
                <p className="fm-compute-engine-dialog__muted">
                  All {engine.catalog.compute_stages.length} compute stage types execute locally on
                  this host. Forced GPU lanes never silently fall back to CPU.
                </p>
                <div className="fm-compute-engine-dialog__seg" role="group" aria-label="Local execution lane">
                  {LOCAL_LANES.map((lane) => (
                    <button
                      key={lane.value}
                      type="button"
                      aria-pressed={effectivePolicy.local_lane === lane.value}
                      className="fm-compute-engine-dialog__seg-btn"
                      onClick={() =>
                        updateDraft((cur) => ({ ...cur, local_lane: lane.value }))
                      }
                    >
                      {lane.label}
                    </button>
                  ))}
                </div>
              </section>

              <div className="fm-compute-engine-dialog__banner">
                <span className="fm-compute-engine-dialog__muted">
                  Remote PCSS / MicroLab hybrid engines are opt-in and currently disabled. Enable
                  MicroLab in Settings to route individual study stages to PCSS Reserved (30m–7d) or
                  Per-Compute worker pools.
                </span>
                {onNavigateToHomeSection ? (
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => {
                      handleDialogOpenChange(false);
                      onNavigateToHomeSection("settings");
                    }}
                  >
                    Open Settings
                  </Button>
                ) : null}
              </div>
            </>
          ) : !engine.signedIn ? (
            /* MicroLab Enabled, Not Signed In -> Local Lane + Sign-In CTA */
            <>
              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <h3 className="fm-compute-engine-dialog__card-title">Local Execution Lane</h3>
                  <span className="fm-compute-engine-dialog__badge">Local Host</span>
                </div>
                <div className="fm-compute-engine-dialog__seg" role="group" aria-label="Local execution lane">
                  {LOCAL_LANES.map((lane) => (
                    <button
                      key={lane.value}
                      type="button"
                      aria-pressed={effectivePolicy.local_lane === lane.value}
                      className="fm-compute-engine-dialog__seg-btn"
                      onClick={() =>
                        updateDraft((cur) => ({ ...cur, local_lane: lane.value }))
                      }
                    >
                      {lane.label}
                    </button>
                  ))}
                </div>
              </section>

              <div className="fm-compute-engine-dialog__banner fm-compute-engine-dialog__banner--warn">
                <div>
                  <strong>MicroLab enabled — sign in required for PCSS Remote Engine</strong>
                  <div className="fm-compute-engine-dialog__muted">
                    Sign in with your MicroLab CLI token on the Home → MicroLab screen to configure
                    hybrid per-stage PCSS routing and warm reservations (30m–7d).
                  </div>
                </div>
                {onNavigateToHomeSection ? (
                  <Button
                    size="sm"
                    variant="primary"
                    onClick={() => {
                      handleDialogOpenChange(false);
                      onNavigateToHomeSection("microlab");
                    }}
                  >
                    <Cloud size={13} aria-hidden="true" />
                    Sign in to MicroLab
                  </Button>
                ) : null}
              </div>
            </>
          ) : tab === "routing" ? (
            /* ============================================================ */
            /* TAB 1: FULL 19-STAGE CATALOG + LIVE STUDY DAG OVERRIDES      */
            /* ============================================================ */
            <>
              <div className="fm-compute-engine-dialog__presets" role="group" aria-label="Routing presets">
                {(
                  [
                    {
                      id: "all-local",
                      title: "All Local",
                      desc: "Run all 19 compute stage types on this host.",
                    },
                    {
                      id: "hybrid-spectral",
                      title: "Hybrid: Local Prep → PCSS Heavy",
                      desc: "Mesh, Relax & Fields locally; Dynamics, Spectra & Sweeps on PCSS.",
                    },
                    {
                      id: "all-reserved",
                      title: "All PCSS Reserved",
                      desc: "Everything on one warm 30m–7d reservation (0 B between stages).",
                    },
                    {
                      id: "all-batch",
                      title: "All PCSS Per-Compute",
                      desc: "Immutable snapshots & N-worker pools with 0 min idle grant billing.",
                    },
                  ] as const
                ).map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    aria-pressed={activePreset === preset.id}
                    className="fm-compute-engine-dialog__preset"
                    onClick={() => handleApplyPreset(preset.id)}
                  >
                    <span className="fm-compute-engine-dialog__preset-title">{preset.title}</span>
                    <span className="fm-compute-engine-dialog__preset-desc">{preset.desc}</span>
                  </button>
                ))}
              </div>

              <div className="fm-compute-engine-dialog__split">
                {/* Left Column: All 19 Canonical Compute Stage Types */}
                <section className="fm-compute-engine-dialog__card" aria-label="Canonical stage routing matrix">
                  <div className="fm-compute-engine-dialog__card-head">
                    <div>
                      <h3 className="fm-compute-engine-dialog__card-title">
                        All Compute Stage Types ({engine.catalog.compute_stages.length} modules)
                      </h3>
                      <div className="fm-compute-engine-dialog__muted">
                        Schema-driven from Fullmag&apos;s canonical stage catalog. Set a full group or
                        configure any module individually.
                      </div>
                    </div>
                    <input
                      type="search"
                      value={filterText}
                      onChange={(e) => setFilterText(e.target.value)}
                      placeholder="Filter stages (e.g. floquet, antenna, sweep)…"
                      aria-label="Filter compute stage types"
                      className="fm-compute-engine-dialog__search"
                    />
                  </div>

                  {groupedCatalog.map(({ group, stages }) => {
                    if (stages.length === 0) return null;
                    return (
                      <details
                        key={group.group_id}
                        open
                        className="fm-compute-engine-dialog__group"
                      >
                        <summary className="fm-compute-engine-dialog__group-summary">
                          <span className="fm-compute-engine-dialog__group-summary-main">
                            <ChevronRight
                              size={14}
                              aria-hidden="true"
                              className="fm-compute-engine-dialog__group-chevron"
                            />
                            <span>{group.label}</span>
                            <span className="fm-compute-engine-dialog__badge">{stages.length}</span>
                          </span>
                          <span
                            className="fm-compute-engine-dialog__group-bulk"
                            onClick={(e) => e.preventDefault()}
                          >
                            {ENGINE_TARGETS.map((target) => (
                              <button
                                key={target.value}
                                type="button"
                                className="fm-compute-engine-dialog__bulk-btn"
                                onClick={(e) => {
                                  e.preventDefault();
                                  e.stopPropagation();
                                  handleGroupBulk(group.group_id, target.value);
                                }}
                              >
                                All {target.label}
                              </button>
                            ))}
                          </span>
                        </summary>

                        <div className="fm-compute-engine-dialog__stage-list">
                          {stages.map((stage) => {
                            const current =
                              effectivePolicy.stage_kind_routes[stage.stage_kind] ??
                              effectivePolicy.default_target;
                            return (
                              <div
                                key={stage.stage_kind}
                                className="fm-compute-engine-dialog__stage-row"
                              >
                                <div className="fm-compute-engine-dialog__stage-meta">
                                  <span className="fm-compute-engine-dialog__stage-title">
                                    <span>{stage.display_name}</span>
                                    <code className="fm-compute-engine-dialog__stage-kind">
                                      {stage.stage_kind}
                                    </code>
                                    {stage.supports_pool ? (
                                      <span className="fm-compute-engine-dialog__badge fm-compute-engine-dialog__badge--pool">
                                        Pool ×{effectivePolicy.pcss_defaults.pool_max_workers}
                                      </span>
                                    ) : null}
                                  </span>
                                  <span className="fm-compute-engine-dialog__muted">
                                    {stage.description}
                                  </span>
                                </div>

                                <div
                                  className="fm-compute-engine-dialog__seg"
                                  role="group"
                                  aria-label={`Target for ${stage.display_name}`}
                                >
                                  {ENGINE_TARGETS.map((opt) => (
                                    <button
                                      key={opt.value}
                                      type="button"
                                      aria-pressed={current === opt.value}
                                      className="fm-compute-engine-dialog__seg-btn"
                                      onClick={() =>
                                        handleStageKindTarget(stage.stage_kind, opt.value)
                                      }
                                    >
                                      {opt.label}
                                    </button>
                                  ))}
                                </div>
                              </div>
                            );
                          })}
                        </div>
                      </details>
                    );
                  })}

                  <div className="fm-compute-engine-dialog__muted">
                    <strong>
                      +{engine.catalog.pipeline_input_nodes.length} pipeline input / I/O nodes
                    </strong>{" "}
                    (
                    {engine.catalog.pipeline_input_nodes
                      .slice(0, 6)
                      .map((n) => n.stage_kind)
                      .join(", ")}
                    , …) automatically travel with the compute stage they configure.
                  </div>
                </section>

                {/* Right Column: Live Study DAG Overrides & Handoff Preview */}
                <section className="fm-compute-engine-dialog__card" aria-label="Study DAG overrides and handoffs">
                  <div className="fm-compute-engine-dialog__card-head">
                    <div>
                      <h3 className="fm-compute-engine-dialog__card-title">
                        Active Study DAG &amp; Cross-Boundary Handoffs
                      </h3>
                      <div className="fm-compute-engine-dialog__muted">
                        {studyStages[0]?.isSample
                          ? "Preview of a multi-stage workflow (no study stages authored in current session yet)."
                          : "Live stages from current session. Override individual stage instances if needed."}
                      </div>
                    </div>
                  </div>

                  <div>
                    {studyStages.map((stage, index) => {
                      const resolved = resolveEffectiveTarget(
                        effectivePolicy,
                        stage.stage_id,
                        stage.stage_kind,
                      );
                      const nextStage = studyStages[index + 1];
                      const nextResolved = nextStage
                        ? resolveEffectiveTarget(
                            effectivePolicy,
                            nextStage.stage_id,
                            nextStage.stage_kind,
                          )
                        : null;
                      const handoff =
                        nextStage && nextResolved
                          ? describeHandoff(
                              resolved.target,
                              nextResolved.target,
                              stage.stage_kind,
                              effectivePolicy.transfer_mode,
                            )
                          : null;

                      return (
                        <div key={stage.stage_id}>
                          <div className="fm-compute-engine-dialog__dag-item">
                            <div className="fm-compute-engine-dialog__dag-head">
                              <div className="fm-compute-engine-dialog__stage-meta">
                                <span className="fm-compute-engine-dialog__stage-title">
                                  <span>
                                    {index + 1}. {stage.label}
                                  </span>
                                  <code className="fm-compute-engine-dialog__stage-kind">
                                    {stage.stage_kind}
                                  </code>
                                  {resolved.overridden ? (
                                    <span className="fm-compute-engine-dialog__badge fm-compute-engine-dialog__badge--warn">
                                      Override
                                    </span>
                                  ) : null}
                                </span>
                              </div>
                              <select
                                aria-label={`Override execution target for ${stage.label}`}
                                className="fm-compute-engine-dialog__select"
                                style={{ width: "auto" }}
                                value={effectivePolicy.stage_overrides[stage.stage_id] ?? "inherit"}
                                onChange={(e) =>
                                  handleStageInstanceOverride(stage.stage_id, e.target.value)
                                }
                              >
                                <option value="inherit">
                                  Inherit ({formatEngineTargetShort(resolved.target)})
                                </option>
                                <option value="local">Local</option>
                                <option value="pcss_reserved">PCSS Reserved</option>
                                <option value="pcss_per_compute">PCSS Per-Compute</option>
                              </select>
                            </div>
                          </div>

                          {handoff ? (
                            <div
                              className={`fm-compute-engine-dialog__handoff ${
                                handoff.zeroBounce ? "fm-compute-engine-dialog__handoff--zero" : ""
                              }`}
                            >
                              <ArrowDown size={12} aria-hidden="true" />
                              <span>{handoff.label}</span>
                            </div>
                          ) : null}
                        </div>
                      );
                    })}
                  </div>

                  {engine.runs.length > 0 ? (
                    <div className="fm-compute-engine-dialog__card" style={{ padding: 12 }}>
                      <div className="fm-compute-engine-dialog__card-head">
                        <span className="fm-compute-engine-dialog__card-title">
                          Recent Hybrid Runs ({engine.runs.length})
                        </span>
                      </div>
                      {engine.runs.slice(0, 4).map((run) => (
                        <div key={run.run_id} className="fm-compute-engine-dialog__lease">
                          <div>
                            <div className="fm-compute-engine-dialog__stage-title">
                              <span>{run.name}</span>
                              <span className="fm-compute-engine-dialog__badge">{run.status}</span>
                            </div>
                            <div className="fm-compute-engine-dialog__muted">
                              {run.completed_stages}/{run.total_stages} stages · {run.transfer_mode}
                            </div>
                          </div>
                          <div className="fm-compute-engine-dialog__lease-actions">
                            {run.status === "running" ? (
                              <Button
                                size="sm"
                                variant="ghost"
                                onClick={() => void engine.controlRun(run.run_id, "cancel")}
                              >
                                <Square size={11} aria-hidden="true" />
                                Cancel
                              </Button>
                            ) : null}
                            {run.status === "failed" ? (
                              <Button
                                size="sm"
                                variant="secondary"
                                onClick={() =>
                                  void engine.controlRun(run.run_id, "resume_from_failed_stage")
                                }
                              >
                                <Play size={11} aria-hidden="true" />
                                Resume from checkpoint
                              </Button>
                            ) : null}
                          </div>
                        </div>
                      ))}
                    </div>
                  ) : null}
                </section>
              </div>
            </>
          ) : tab === "resources" ? (
            /* ============================================================ */
            /* TAB 2: LOCAL LANE + PCSS RESERVED (30m-7d) + PER-COMPUTE     */
            /* ============================================================ */
            <>
              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <h3 className="fm-compute-engine-dialog__card-title">
                    <Cpu
                      size={14}
                      aria-hidden="true"
                      style={{ display: "inline", marginRight: 6, verticalAlign: "text-bottom" }}
                    />
                    Local Host Execution Lane
                  </h3>
                </div>
                <div className="fm-compute-engine-dialog__seg" role="group" aria-label="Local execution lane">
                  {LOCAL_LANES.map((lane) => (
                    <button
                      key={lane.value}
                      type="button"
                      aria-pressed={effectivePolicy.local_lane === lane.value}
                      className="fm-compute-engine-dialog__seg-btn"
                      onClick={() =>
                        updateDraft((cur) => ({ ...cur, local_lane: lane.value }))
                      }
                    >
                      {lane.label}
                    </button>
                  ))}
                </div>
              </section>

              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <div>
                    <h3 className="fm-compute-engine-dialog__card-title">
                      PCSS Reserved Engine (Warm Daemon · 30 min – 7 days)
                    </h3>
                    <div className="fm-compute-engine-dialog__muted">
                      Keep a persistent headless worker warm across solves and projects with
                      SHA-256 delta-sync and automatic idle release.
                    </div>
                  </div>
                  <span className="fm-compute-engine-dialog__badge fm-compute-engine-dialog__badge--live">
                    Signed in as @{engine.username}
                  </span>
                </div>

                <div className="fm-compute-engine-dialog__form-grid">
                  <label className="fm-compute-engine-dialog__field">
                    <span>Reservation name</span>
                    <input
                      type="text"
                      className="fm-compute-engine-dialog__input"
                      value={reservationName}
                      onChange={(e) => setReservationName(e.target.value)}
                    />
                  </label>

                  <label className="fm-compute-engine-dialog__field">
                    <span>MicroLab Project</span>
                    {projects.length > 0 ? (
                      <select
                        className="fm-compute-engine-dialog__select"
                        value={selectedProjectId}
                        onChange={(e) => {
                          const parsed = Number.parseInt(e.target.value, 10);
                          updateDraft((cur) => ({
                            ...cur,
                            pcss_defaults: {
                              ...cur.pcss_defaults,
                              project_id: Number.isFinite(parsed) ? parsed : undefined,
                            },
                          }));
                        }}
                      >
                        {projects.map((p) => (
                          <option key={p.id} value={p.id}>
                            #{p.id} · {p.name}
                          </option>
                        ))}
                      </select>
                    ) : (
                      <input
                        type="number"
                        min={1}
                        className="fm-compute-engine-dialog__input"
                        placeholder="Project ID"
                        value={effectivePolicy.pcss_defaults.project_id ?? ""}
                        onChange={(e) => {
                          const val = e.currentTarget.valueAsNumber;
                          updateDraft((cur) => ({
                            ...cur,
                            pcss_defaults: {
                              ...cur.pcss_defaults,
                              project_id: Number.isFinite(val) && val > 0 ? val : undefined,
                            },
                          }));
                        }}
                      />
                    )}
                  </label>

                  <label className="fm-compute-engine-dialog__field">
                    <span>Slurm Partition</span>
                    <select
                      className="fm-compute-engine-dialog__select"
                      value={effectivePolicy.pcss_defaults.partition}
                      onChange={(e) =>
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            partition: e.target.value as MicroLabPoolPartition,
                          },
                        }))
                      }
                    >
                      <option value="proxima">proxima (GPU)</option>
                      <option value="proxima-cpu">proxima-cpu (CPU only)</option>
                      <option value="standard">standard (CPU only)</option>
                    </select>
                  </label>

                  <label className="fm-compute-engine-dialog__field">
                    <span>Requested Device (Fail-Closed)</span>
                    <select
                      className="fm-compute-engine-dialog__select"
                      value={effectivePolicy.pcss_defaults.requested_device}
                      onChange={(e) =>
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            requested_device: e.target.value as MicroLabRequestedDevice,
                          },
                        }))
                      }
                    >
                      <option value="gpu">GPU (strict — no CPU fallback)</option>
                      <option value="auto">Auto (preserve provenance)</option>
                      <option value="cpu">CPU</option>
                    </select>
                  </label>

                  <label className="fm-compute-engine-dialog__field">
                    <span>CPUs</span>
                    <input
                      type="number"
                      min={4}
                      max={128}
                      className="fm-compute-engine-dialog__input"
                      value={effectivePolicy.pcss_defaults.num_cpus}
                      onChange={(e) => {
                        const v = e.currentTarget.valueAsNumber;
                        if (!Number.isFinite(v)) return;
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            num_cpus: Math.min(128, Math.max(4, v)),
                          },
                        }));
                      }}
                    />
                  </label>

                  <label className="fm-compute-engine-dialog__field">
                    <span>RAM (GiB)</span>
                    <input
                      type="number"
                      min={1}
                      max={1024}
                      className="fm-compute-engine-dialog__input"
                      value={effectivePolicy.pcss_defaults.memory_gb}
                      onChange={(e) => {
                        const v = e.currentTarget.valueAsNumber;
                        if (!Number.isFinite(v)) return;
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            memory_gb: Math.min(1024, Math.max(1, v)),
                          },
                        }));
                      }}
                    />
                  </label>

                  <label className="fm-compute-engine-dialog__field">
                    <span>Idle Auto-Release Guard</span>
                    <select
                      className="fm-compute-engine-dialog__select"
                      value={effectivePolicy.pcss_defaults.idle_auto_release_minutes}
                      onChange={(e) =>
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            idle_auto_release_minutes: Number.parseInt(e.target.value, 10) || 0,
                          },
                        }))
                      }
                    >
                      <option value={0}>Off (keep until walltime or manual release)</option>
                      <option value={30}>30 minutes idle</option>
                      <option value={60}>1 hour idle (recommended)</option>
                      <option value={120}>2 hours idle</option>
                      <option value={240}>4 hours idle</option>
                    </select>
                  </label>
                </div>

                <label className="fm-compute-engine-dialog__field">
                  <span>
                    Reservation Duration (30 min – 7 days):{" "}
                    <strong>
                      {formatMinutesAsLabel(effectivePolicy.pcss_defaults.reserved_duration_minutes)}
                    </strong>
                  </span>
                  <input
                    type="range"
                    min={0}
                    max={RESERVED_DURATION_PRESETS.length - 1}
                    step={1}
                    value={durationIndex}
                    className="fm-compute-engine-dialog__slider"
                    onChange={(e) => {
                      const preset = RESERVED_DURATION_PRESETS[Number(e.target.value)];
                      if (!preset) return;
                      updateDraft((cur) => ({
                        ...cur,
                        pcss_defaults: {
                          ...cur.pcss_defaults,
                          reserved_duration_minutes: preset.minutes,
                        },
                      }));
                    }}
                  />
                </label>

                <label className="fm-compute-engine-dialog__checkbox">
                  <input
                    type="checkbox"
                    checked={effectivePolicy.pcss_defaults.share_reservation_across_projects}
                    onChange={(e) =>
                      updateDraft((cur) => ({
                        ...cur,
                        pcss_defaults: {
                          ...cur.pcss_defaults,
                          share_reservation_across_projects: e.target.checked,
                        },
                      }))
                    }
                  />
                  <span>
                    Allow re-attaching this warm reservation across different .fms projects without
                    releasing Slurm
                  </span>
                </label>

                {jwtMultiDayWarning ? (
                  <div className="fm-compute-engine-dialog__banner fm-compute-engine-dialog__banner--warn">
                    <span>
                      Duration exceeds 8 hours and no CLI token is saved in the local host vault.
                      Save your CLI token on this host so Fullmag can silently refresh MicroLab JWT
                      during multi-day reservations.
                    </span>
                  </div>
                ) : null}

                <div className="fm-compute-engine-dialog__card-head">
                  <span className="fm-compute-engine-dialog__muted">
                    {engine.hostTokenSaved
                      ? "Encrypted host CLI token vault ready for silent multi-day JWT refresh."
                      : "Session-only login active."}
                  </span>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={Boolean(gpuValidationError) || engine.busyAction === "reserve"}
                    onClick={() => void handleReserve()}
                  >
                    <Zap size={13} aria-hidden="true" />
                    {engine.busyAction === "reserve"
                      ? "Submitting to PCSS…"
                      : "Reserve Warm Engine"}
                  </Button>
                </div>

                {engine.reservations.length > 0 ? (
                  <div style={{ display: "grid", gap: 8 }}>
                    {engine.reservations.map((lease) => {
                      const live =
                        lease.status === "provisioning" ||
                        lease.status === "ready" ||
                        lease.status === "busy" ||
                        lease.status === "detached";
                      return (
                        <div key={lease.reservation_id} className="fm-compute-engine-dialog__lease">
                          <div className="fm-compute-engine-dialog__stage-meta">
                            <span className="fm-compute-engine-dialog__stage-title">
                              <span>{lease.name}</span>
                              <span
                                className={`fm-compute-engine-dialog__badge ${
                                  lease.status === "ready" || lease.status === "busy"
                                    ? "fm-compute-engine-dialog__badge--live"
                                    : ""
                                }`}
                              >
                                {lease.status}
                              </span>
                              {lease.task_id ? (
                                <code className="fm-compute-engine-dialog__stage-kind">
                                  task #{lease.task_id}
                                </code>
                              ) : null}
                            </span>
                            <span className="fm-compute-engine-dialog__muted">
                              {lease.partition} · {lease.requested_device.toUpperCase()} ·{" "}
                              {lease.num_cpus} CPU · {lease.memory_gb} GiB · {lease.time_limit} ·
                              cache: {lease.cached_assets_count} files (
                              {formatBytesCompact(lease.cached_bytes)})
                            </span>
                          </div>

                          {live ? (
                            <div className="fm-compute-engine-dialog__lease-actions">
                              {lease.status === "detached" ? (
                                <Button
                                  size="sm"
                                  variant="secondary"
                                  onClick={() =>
                                    void engine.controlReservation(lease.reservation_id, {
                                      action: "attach",
                                      workspace_project_id: workspaceProjectId,
                                    })
                                  }
                                >
                                  Attach
                                </Button>
                              ) : (
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  onClick={() =>
                                    void engine.controlReservation(lease.reservation_id, {
                                      action: "detach",
                                    })
                                  }
                                >
                                  Detach
                                </Button>
                              )}
                              <Button
                                size="sm"
                                variant="ghost"
                                onClick={() =>
                                  void engine.controlReservation(lease.reservation_id, {
                                    action: "release",
                                  })
                                }
                              >
                                Release Now
                              </Button>
                            </div>
                          ) : null}
                        </div>
                      );
                    })}
                  </div>
                ) : null}
              </section>

              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <div>
                    <h3 className="fm-compute-engine-dialog__card-title">
                      PCSS Per-Compute Queue &amp; Parallel Pool
                    </h3>
                    <div className="fm-compute-engine-dialog__muted">
                      Each Compute creates an immutable snapshot and releases Slurm immediately upon
                      completion (0 idle grant hours).
                    </div>
                  </div>
                </div>
                <div className="fm-compute-engine-dialog__form-grid">
                  <label className="fm-compute-engine-dialog__field">
                    <span>Max parallel pool workers (1–32)</span>
                    <input
                      type="number"
                      min={1}
                      max={32}
                      className="fm-compute-engine-dialog__input"
                      value={effectivePolicy.pcss_defaults.pool_max_workers}
                      onChange={(e) => {
                        const v = e.currentTarget.valueAsNumber;
                        if (!Number.isFinite(v)) return;
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            pool_max_workers: Math.min(32, Math.max(1, v)),
                          },
                        }));
                      }}
                    />
                  </label>
                  <label className="fm-compute-engine-dialog__field">
                    <span>Per-job time limit (HH:MM:SS)</span>
                    <input
                      type="text"
                      className="fm-compute-engine-dialog__input"
                      value={effectivePolicy.pcss_defaults.per_compute_time_limit}
                      onChange={(e) =>
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            per_compute_time_limit: e.target.value,
                          },
                        }))
                      }
                    />
                  </label>
                  <label className="fm-compute-engine-dialog__field">
                    <span>Pool failure policy</span>
                    <select
                      className="fm-compute-engine-dialog__select"
                      value={effectivePolicy.pcss_defaults.failure_policy}
                      onChange={(e) =>
                        updateDraft((cur) => ({
                          ...cur,
                          pcss_defaults: {
                            ...cur.pcss_defaults,
                            failure_policy: e.target.value as MicroLabPoolFailurePolicy,
                          },
                        }))
                      }
                    >
                      <option value="continue_independent">Continue independent shards</option>
                      <option value="stop_on_first_error">Stop pool on first error</option>
                    </select>
                  </label>
                </div>
                <label className="fm-compute-engine-dialog__checkbox">
                  <input
                    type="checkbox"
                    checked={effectivePolicy.pcss_defaults.non_blocking_per_compute}
                    onChange={(e) =>
                      updateDraft((cur) => ({
                        ...cur,
                        pcss_defaults: {
                          ...cur.pcss_defaults,
                          non_blocking_per_compute: e.target.checked,
                        },
                      }))
                    }
                  />
                  <span>
                    Keep local editor unblocked immediately after Per-Compute snapshot submission
                  </span>
                </label>
              </section>
            </>
          ) : (
            /* ============================================================ */
            /* TAB 3: PROJECT FILES, SHA-256 CACHE, .ZARR & PYTHON EXPORT   */
            /* ============================================================ */
            <>
              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <h3 className="fm-compute-engine-dialog__card-title">
                    Result Retrieval &amp; .zarr Sync Policy
                  </h3>
                </div>
                <div className="fm-compute-engine-dialog__presets" role="radiogroup" aria-label="Transfer mode">
                  {TRANSFER_MODES.map((mode) => (
                    <button
                      key={mode.value}
                      type="button"
                      role="radio"
                      aria-checked={effectivePolicy.transfer_mode === mode.value}
                      className="fm-compute-engine-dialog__preset"
                      onClick={() =>
                        updateDraft((cur) => ({ ...cur, transfer_mode: mode.value }))
                      }
                    >
                      <span className="fm-compute-engine-dialog__preset-title">{mode.title}</span>
                      <span className="fm-compute-engine-dialog__preset-desc">
                        {mode.description}
                      </span>
                    </button>
                  ))}
                </div>

                <label className="fm-compute-engine-dialog__field">
                  <span>Optional confined local output directory (leave empty for project default)</span>
                  <input
                    type="text"
                    className="fm-compute-engine-dialog__input"
                    placeholder="Default: <user-data>/microlab-pools/hybrid-<run_id>/"
                    value={effectivePolicy.pcss_defaults.output_directory ?? ""}
                    onChange={(e) => {
                      const val = e.target.value.trim();
                      updateDraft((cur) => ({
                        ...cur,
                        pcss_defaults: {
                          ...cur.pcss_defaults,
                          output_directory: val ? val : undefined,
                        },
                      }));
                    }}
                  />
                </label>
              </section>

              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <h3 className="fm-compute-engine-dialog__card-title">
                    <ShieldCheck
                      size={14}
                      aria-hidden="true"
                      style={{ display: "inline", marginRight: 6, verticalAlign: "text-bottom" }}
                    />
                    SHA-256 Delta-Sync Cache &amp; .fms Portability Boundary
                  </h3>
                  <span className="fm-compute-engine-dialog__badge">
                    {engine.cacheStats.entries} cached · {engine.cacheStats.hit_count} hits · saved{" "}
                    {formatBytesCompact(engine.cacheStats.saved_bytes)}
                  </span>
                </div>
                <div className="fm-compute-engine-dialog__muted">
                  <strong>Portable .fms archive:</strong> stores only abstract stage routing intent
                  and asset SHA-256 digests (no tokens, no Slurm IDs, no PCSS grant IDs). Opening
                  the project without MicroLab degrades cleanly to Local execution.
                  <br />
                  <strong>Local FEM mesh integrity:</strong> when Mesh is Local and Solve is Remote,
                  Fullmag transfers the exact <code>.msh</code> + <code>node_indexing_sha256</code>{" "}
                  and never re-runs Gmsh remotely.
                </div>
              </section>

              <section className="fm-compute-engine-dialog__card">
                <div className="fm-compute-engine-dialog__card-head">
                  <h3 className="fm-compute-engine-dialog__card-title">
                    <SlidersHorizontal
                      size={14}
                      aria-hidden="true"
                      style={{ display: "inline", marginRight: 6, verticalAlign: "text-bottom" }}
                    />
                    Canonical Python DSL Export
                  </h3>
                  <Button size="sm" variant="ghost" onClick={() => void handleCopyPython()}>
                    {copiedPython ? (
                      <>
                        <Check size={12} aria-hidden="true" />
                        Copied
                      </>
                    ) : (
                      <>
                        <Copy size={12} aria-hidden="true" />
                        Copy Python
                      </>
                    )}
                  </Button>
                </div>
                <pre className="fm-compute-engine-dialog__code">
                  {engine.canonicalPythonSnippet || "# Save policy to generate canonical Python DSL snippet."}
                </pre>
              </section>
            </>
          )}
        </div>

        <DialogFooter>
          {isDirty ? (
            <span className="fm-compute-engine-dialog__badge fm-compute-engine-dialog__badge--warn">
              Unsaved changes
            </span>
          ) : null}
          <Button variant="ghost" onClick={() => handleDialogOpenChange(false)}>
            Close
          </Button>
          <Button
            variant="primary"
            disabled={!isDirty || Boolean(gpuValidationError) || engine.busyAction === "policy"}
            onClick={() => void handleSavePolicy()}
          >
            {engine.busyAction === "policy" ? "Saving…" : "Save Compute Engine Policy"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
