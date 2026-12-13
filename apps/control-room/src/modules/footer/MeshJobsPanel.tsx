"use client";

import {
  AlertTriangle,
  ArrowUpRight,
  Check,
  Circle,
  CircleCheckBig,
  Copy,
  Eye,
  Layers,
  LoaderCircle,
  Square,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { createCommandContext } from "@/kernel/commands/commandContext";
import { restoreMeshBuildObservation } from "@/kernel/authoring/geometryLifecycleCommandContributions";
import { useKernel } from "@/kernel/KernelContext";
import {
  useMeshBuildCurrent,
  useMeshBuildHistoryResource,
  useMeshBuildLatestSuccessful,
  useMeshSharedDomainManifestResource,
} from "@/kernel/resources/geometryLifecycleResources";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import {
  useCommandQueueResource,
  useEngineLogResource,
} from "@/kernel/resources/studyRuntimeResources";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { getLatestMeshTopologyRenderedConfirmation } from "@/shared/domain/mesh/meshViewportDeliveryConfirmation";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";

import {
  buildMeshJobsModel,
  meshBuildSummaryTone,
  serializeMeshJobsSummary,
  type MeshJobsModel,
  type MeshJobsSummaryTone,
} from "./meshJobsModel";
import { MeshBuildLogConsole } from "./MeshBuildLogConsole";

export function MeshJobsPanel({
  onOpenProblems,
}: {
  onOpenProblems?: () => void;
} = {}) {
  const kernel = useKernel();
  const sessionIdentity = useSessionResourceIdentity();
  const sessionId = sessionIdentity?.sessionId ?? null;
  const sessionScopeKey = sessionRequestScopeKey(sessionIdentity) ?? undefined;
  const [busViewportConfirmation, setBusViewportConfirmation] = useState<{
    confirmation: {
      meshRevision: number | string;
      rendererId: string;
    };
    sessionId: string | null;
  } | null>(null);
  const viewportConfirmation =
    busViewportConfirmation && busViewportConfirmation.sessionId === sessionId
      ? busViewportConfirmation.confirmation
      : getLatestMeshTopologyRenderedConfirmation(sessionId);
  const activeBuild = useMeshBuildCurrent();
  const latestBuild = useMeshBuildLatestSuccessful();
  const history = useMeshBuildHistoryResource();
  const sharedDomainManifest = useMeshSharedDomainManifestResource();
  const engineLog = useEngineLogResource();
  const commandQueue = useCommandQueueResource();

  useEffect(() => {
    const unsubscribe = kernel.bus.on("mesh:topology-rendered", (event) => {
      setBusViewportConfirmation({
        confirmation: {
          meshRevision: event.meshRevision,
          rendererId: event.rendererId,
        },
        sessionId,
      });
    });
    return () => {
      unsubscribe();
    };
  }, [kernel.bus, sessionId]);

  const activeMeshCommand = useMemo(() => {
    const commands = commandQueue.data?.commands ?? [];
    return (
      commands.find((command) => {
        const kind = command.kind.trim().toLowerCase();
        const status = command.status.trim().toLowerCase();
        return (
          (kind === "mesh_build" || kind === "remesh") &&
          (status === "accepted" || status === "running" || status === "queued")
        );
      }) ?? null
    );
  }, [commandQueue.data?.commands]);

  const model = buildMeshJobsModel({
    activeBuild: activeBuild.data as Record<string, unknown> | null,
    activeCommand: activeMeshCommand,
    engineLog: engineLog.data,
    history: history.data as { history?: Record<string, unknown>[] } | null,
    latestSuccessfulBuild: latestBuild.data as Record<string, unknown> | null,
    loadedMeshRevision: sharedDomainManifest.data?.revision ?? null,
    viewportConfirmation,
  });
  const historyCount = Array.isArray(history.data?.history)
    ? history.data.history.length
    : 0;

  const handleOpenProblems =
    onOpenProblems ??
    (() => {
      kernel.bus.emit("footer:tab-requested", {
        reason: "mesh-build-error",
        tab: "problems",
      });
    });

  const effectiveActiveStatus =
    activeMeshCommand && activeBuild.status === "ready"
      ? activeMeshCommand.status
      : model.lastBuildError && !model.isActiveBuild && activeBuild.status === "ready"
        ? "failed"
        : activeBuild.status;

  const handleCancelBuild =
    model.isActiveBuild || activeMeshCommand !== null
      ? () => {
          void kernel.commands.execute(
            "mesh.cancel-build",
            createCommandContext("inspector", kernel, {
              sessionScopeKey: sessionScopeKey ?? null,
              sourceDetail: "operations.mesh-builds",
            }),
          );
        }
      : undefined;

  return (
    <MeshJobsPanelView
      activeStatus={effectiveActiveStatus}
      onCancelBuild={handleCancelBuild}
      onObserve={
        activeBuild.data?.provenance?.command_id
          ? () => {
              void restoreMeshBuildObservation(
                createCommandContext("inspector", kernel),
                activeBuild.data!.provenance!.command_id!,
              );
            }
          : undefined
      }
      onOpenProblems={handleOpenProblems}
      historyCount={historyCount}
      model={model}
    />
  );
}

function StatusToneIcon({ tone }: { tone: MeshJobsSummaryTone }) {
  switch (tone) {
    case "danger":
      return <AlertTriangle size={11} aria-hidden="true" />;
    case "warning":
      return <AlertTriangle size={11} aria-hidden="true" />;
    case "success":
      return <CircleCheckBig size={11} aria-hidden="true" />;
    case "accent":
      return <LoaderCircle size={11} aria-hidden="true" className="fm-mesh-jobs__spin" />;
    default:
      return <Circle size={7} strokeWidth={0} fill="currentColor" aria-hidden="true" />;
  }
}

function phaseTone(status: string): MeshJobsSummaryTone {
  const token = status.trim().toLowerCase();
  if (token === "failed" || token === "error") return "danger";
  if (token === "running" || token === "active" || token === "in_progress") return "accent";
  if (token === "completed" || token === "done" || token === "ready") return "success";
  if (token === "cancelled" || token === "canceled" || token === "skipped") return "warning";
  return "neutral";
}

export function MeshJobsPanelView({
  activeStatus,
  onCancelBuild,
  onObserve,
  onOpenProblems,
  historyCount,
  model,
}: {
  activeStatus: string;
  onCancelBuild?: () => void;
  onObserve?: () => void;
  onOpenProblems?: () => void;
  historyCount: number;
  model: MeshJobsModel;
}) {
  const [selectedHistoryId, setSelectedHistoryId] = useState<string | null>(null);
  const [copyFeedback, setCopyFeedback] = useState<string>("");
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const summaryTone = meshBuildSummaryTone(model, activeStatus);
  const selectedHistoryRow =
    model.historyRows.find((row) => row.id === selectedHistoryId) ?? null;

  const handleCopySummary = async () => {
    try {
      await copyTextToClipboard(serializeMeshJobsSummary(model, activeStatus));
      setCopyFeedback("Mesh build summary copied.");
    } catch {
      setCopyFeedback("Could not copy mesh build summary.");
    }
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = window.setTimeout(() => setCopyFeedback(""), 2200);
  };

  return (
    <div className="fm-mesh-jobs" data-mesh-status={activeStatus}>
      <div className="fm-mesh-jobs__grid">
        <div
          className="fm-footer-scroll fm-mesh-jobs__overview"
          tabIndex={0}
          role="region"
          aria-label="Mesh build status and history"
        >
          <section
            className="fm-footer-card fm-mesh-jobs__card"
            data-category="operations"
            aria-label="Active mesh build"
          >
            <header className="fm-footer-card__header">
              <span className="fm-footer-card__title">
                <span className="fm-footer-card__dot" aria-hidden="true" />
                <span>Active Build</span>
              </span>
              <span className="fm-footer-badge" data-tone={summaryTone}>
                <StatusToneIcon tone={summaryTone} />
                <span>
                  {summaryTone === "danger" &&
                  (activeStatus === "ready" || activeStatus === "idle")
                    ? "failed"
                    : activeStatus}
                </span>
              </span>
              <div className="fm-mesh-jobs__card-actions">
                {onCancelBuild ? (
                  <Button size="sm" type="button" variant="danger" onClick={onCancelBuild}>
                    <Square size={12} aria-hidden="true" />
                    <span>Cancel build</span>
                  </Button>
                ) : null}
                {onObserve ? (
                  <Button size="sm" type="button" variant="secondary" onClick={onObserve}>
                    <Eye size={12} aria-hidden="true" />
                    <span>Observe current build</span>
                  </Button>
                ) : null}
                <Button
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => void handleCopySummary()}
                >
                  {copyFeedback.includes("copied") ? (
                    <Check size={12} aria-hidden="true" />
                  ) : (
                    <Copy size={12} aria-hidden="true" />
                  )}
                  <span>Copy summary</span>
                </Button>
              </div>
            </header>

            <div className="fm-mesh-jobs__active-body">
              <output className="fm-mesh-jobs__active-title">
                {model.activeTitle}
              </output>

              {model.lastBuildError ? (
                <div className="fm-mesh-jobs__error" role="alert">
                  <div className="fm-mesh-jobs__error-head">
                    <AlertTriangle size={13} aria-hidden="true" />
                    <span className="fm-mesh-jobs__error-label">Last build error</span>
                    {onOpenProblems ? (
                      <Button
                        size="sm"
                        type="button"
                        variant="ghost"
                        className="fm-mesh-jobs__error-jump"
                        onClick={onOpenProblems}
                      >
                        <span>View in Problems</span>
                        <ArrowUpRight size={12} aria-hidden="true" />
                      </Button>
                    ) : null}
                  </div>
                  <span className="fm-mesh-jobs__error-message">{model.lastBuildError}</span>
                </div>
              ) : null}

              <div className="fm-mesh-jobs__facts">
                <section
                  className="fm-mesh-jobs__fact-group"
                  aria-label="Published mesh output"
                >
                  <div className="fm-mesh-jobs__fact-heading">
                    <span>Published Output</span>
                    <span className="fm-mesh-jobs__fact-meta">resources</span>
                  </div>
                  <dl className="fm-mesh-jobs__kv-list">
                    {model.publishedRows.map((row) => (
                      <div className="fm-footer-kv-row fm-mesh-jobs__kv" key={row.label}>
                        <dt className="fm-footer-kv-row__label">{row.label}</dt>
                        <dd className="fm-footer-kv-row__value" title={row.value}>
                          {row.value}
                        </dd>
                      </div>
                    ))}
                  </dl>
                </section>

                <section
                  className="fm-mesh-jobs__fact-group"
                  aria-label="Latest successful mesh"
                >
                  <div className="fm-mesh-jobs__fact-heading">
                    <span>Latest Success</span>
                    <span className="fm-mesh-jobs__fact-meta">{historyCount} builds</span>
                  </div>
                  <dl className="fm-mesh-jobs__kv-list">
                    {model.latestRows.map((row) => (
                      <div className="fm-footer-kv-row fm-mesh-jobs__kv" key={row.label}>
                        <dt className="fm-footer-kv-row__label">{row.label}</dt>
                        <dd className="fm-footer-kv-row__value" title={row.value}>
                          {row.value}
                        </dd>
                      </div>
                    ))}
                  </dl>
                </section>

                <section
                  className="fm-mesh-jobs__fact-group"
                  aria-label="Viewport mesh confirmation"
                >
                  <div className="fm-mesh-jobs__fact-heading">
                    <span>Viewport Delivery</span>
                    <span className="fm-mesh-jobs__fact-meta">diagnostic</span>
                  </div>
                  <dl className="fm-mesh-jobs__kv-list">
                    {model.viewportRows.map((row) => (
                      <div className="fm-footer-kv-row fm-mesh-jobs__kv" key={row.label}>
                        <dt className="fm-footer-kv-row__label">{row.label}</dt>
                        <dd className="fm-footer-kv-row__value" title={row.value}>
                          {row.value}
                        </dd>
                      </div>
                    ))}
                  </dl>
                </section>
              </div>
            </div>
          </section>

          <section
            className="fm-footer-card fm-mesh-jobs__card"
            aria-label="Mesh build pipeline"
          >
            <header className="fm-footer-card__header">
              <span className="fm-footer-card__title">
                <Layers size={12} aria-hidden="true" />
                <span>Pipeline</span>
              </span>
              <span className="fm-footer-card__meta">
                {model.phaseRows.length} phases
              </span>
            </header>
            {model.phaseRows.length > 0 ? (
              <div
                className="fm-footer-scroll fm-mesh-jobs__table-wrap"
                tabIndex={0}
                role="region"
                aria-label="Mesh build pipeline"
              >
                <table aria-label="Mesh build pipeline" className="fm-mesh-jobs__table">
                  <thead>
                    <tr>
                      <th scope="col">Phase</th>
                      <th scope="col">Status</th>
                      <th scope="col">Progress</th>
                      <th scope="col">Detail</th>
                    </tr>
                  </thead>
                  <tbody>
                    {model.phaseRows.map((phase) => {
                      const tone = phaseTone(phase.status);
                      return (
                        <tr className="fm-mesh-jobs__row" key={phase.id}>
                          <th scope="row">{phase.label}</th>
                          <td>
                            <span className="fm-footer-badge" data-tone={tone}>
                              <StatusToneIcon tone={tone} />
                              <span>{phase.status}</span>
                            </span>
                          </td>
                          <td>
                            {phase.progressPercent === null ? (
                              <span className="fm-mesh-jobs__muted">-</span>
                            ) : (
                              <span className="fm-mesh-jobs__progress-cell">
                                <span className="fm-footer-meter" aria-hidden="true">
                                  <span
                                    className="fm-footer-meter__fill"
                                    data-tone={tone === "neutral" ? "accent" : tone}
                                    style={{ width: `${Math.min(100, Math.max(0, phase.progressPercent))}%` }}
                                  />
                                </span>
                                <span>{phase.progressPercent}%</span>
                              </span>
                            )}
                          </td>
                          <td className="fm-mesh-jobs__detail-cell">
                            {phase.detail || "-"}
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>
            ) : (
              <div className="fm-footer-empty-strip" role="status">
                No active mesh pipeline phases.
              </div>
            )}
          </section>

          <section
            className="fm-footer-card fm-mesh-jobs__card"
            aria-label="Mesh build history"
          >
            <header className="fm-footer-card__header">
              <span className="fm-footer-card__title">
                <span>Build History</span>
              </span>
              <span className="fm-footer-card__meta">
                {historyCount} builds
              </span>
            </header>
            {model.historyRows.length > 0 ? (
              <>
                <div
                  className="fm-footer-scroll fm-mesh-jobs__table-wrap"
                  tabIndex={0}
                  role="region"
                  aria-label="Mesh build history"
                >
                  <table aria-label="Mesh build history" className="fm-mesh-jobs__table">
                    <thead>
                      <tr>
                        <th scope="col">Mesh</th>
                        <th scope="col">Target</th>
                        <th scope="col">Reason</th>
                        <th scope="col" className="fm-mesh-jobs__col-num">Nodes</th>
                        <th scope="col" className="fm-mesh-jobs__col-num">Elements</th>
                      </tr>
                    </thead>
                    <tbody>
                      {model.historyRows.map((row) => {
                        const isSelected = selectedHistoryId === row.id;
                        return (
                          <tr
                            className="fm-mesh-jobs__row fm-mesh-jobs__row--selectable"
                            data-selected={isSelected || undefined}
                            key={row.id}
                          >
                            <td>
                              <button
                                type="button"
                                className="fm-mesh-jobs__row-btn"
                                aria-pressed={isSelected}
                                onClick={() =>
                                  setSelectedHistoryId((current) =>
                                    current === row.id ? null : row.id,
                                  )
                                }
                              >
                                {row.mesh}
                              </button>
                            </td>
                            <td>{row.target}</td>
                            <td>{row.reason}</td>
                            <td className="fm-mesh-jobs__col-num">{row.nodes}</td>
                            <td className="fm-mesh-jobs__col-num">{row.elements}</td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
                {selectedHistoryRow ? (
                  <div className="fm-mesh-jobs__history-detail" role="region" aria-label="Selected mesh build details">
                    <span><strong>{selectedHistoryRow.mesh}</strong></span>
                    <span>Target: {selectedHistoryRow.target}</span>
                    <span>Reason: {selectedHistoryRow.reason}</span>
                    <span>Nodes: {selectedHistoryRow.nodes}</span>
                    <span>Elements: {selectedHistoryRow.elements}</span>
                  </div>
                ) : null}
              </>
            ) : (
              <div className="fm-footer-empty-strip" role="status">
                No recorded mesh builds yet.
              </div>
            )}
          </section>
        </div>

        <section
          className="fm-footer-card fm-mesh-jobs__log-card"
          aria-label="Mesh build log"
        >
          <header className="fm-footer-card__header">
            <span className="fm-footer-card__title">
              <span>Build Log</span>
            </span>
            <span className="fm-footer-card__meta">
              {model.logRows.length} mesh entries
            </span>
          </header>
          <div className="fm-mesh-jobs__log-body">
            <MeshBuildLogConsole rows={model.logRows} />
          </div>
        </section>
      </div>

      <span className="fm-footer-live-region" role="status" aria-live="polite">
        {copyFeedback}
      </span>
    </div>
  );
}
