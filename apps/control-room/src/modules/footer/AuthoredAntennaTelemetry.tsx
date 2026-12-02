"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Clipboard, Radio } from "lucide-react";

import type { SceneResource } from "@/kernel/api/apiTypes";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { readStudyStageSource } from "@/shared/domain/study/studyStageSource";

export function readAuthoredAntennaStages(scene: SceneResource | null) {
  const source = readStudyStageSource(scene?.study);
  const stages = source.entries
    .filter((entry) => (entry.stageKind ?? entry.payload.kind) === "antenna_field_solve")
    .map((entry) => {
      const id = typeof entry.payload.stage_id === "string" ? entry.payload.stage_id : null;
      const definitions = scene?.antenna_field_solve_stages?.filter((stage) => stage.id === id) ?? [];
      const definition = definitions.length === 1 ? definitions[0] : null;
      return { id, label: entry.label, queueId: entry.queueId, enabled: entry.enabled, definition };
    });
  return { stages, error: source.error };
}

type AuthoredStatusTone = "neutral" | "accent" | "warning" | "danger" | "info";

export function AuthoredAntennaTelemetry({
  scene,
  sceneStatus,
  hasRun,
}: {
  scene: SceneResource | null;
  sceneStatus: string;
  hasRun: boolean | null;
}) {
  const { stages, error } = readAuthoredAntennaStages(scene);
  const enabled = stages.some((stage) => stage.enabled);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => () => {
    if (copyTimer.current) clearTimeout(copyTimer.current);
  }, []);

  const handleCopyStage = useCallback((key: string, summary: string, label: string) => {
    void copyTextToClipboard(summary).then(() => {
      setCopiedId(key);
      setAnnouncement(`Copied ${label}`);
      if (copyTimer.current) clearTimeout(copyTimer.current);
      copyTimer.current = setTimeout(() => {
        setCopiedId(null);
      }, 1_800);
    }).catch(() => {
      setAnnouncement(`Could not copy ${label}`);
    });
  }, []);

  let title: string;
  let description: string;
  let badgeLabel: string;
  let badgeTone: AuthoredStatusTone;
  if (!scene) {
    title = sceneStatus === "error" ? "Antenna study could not be loaded" : "Loading antenna study";
    description = "The authored study must be available before its antenna stages can be shown.";
    badgeLabel = sceneStatus === "error" ? "Load failed" : "Loading";
    badgeTone = sceneStatus === "error" ? "danger" : "info";
  } else if (error) {
    title = "Antenna study needs attention";
    description = error;
    badgeLabel = "Needs attention";
    badgeTone = "danger";
  } else if (!stages.length) {
    title = "No antenna stage scheduled";
    description = "Add an antenna field solve stage to the executable study. An antenna object alone does not schedule a solve.";
    badgeLabel = "Not scheduled";
    badgeTone = "neutral";
  } else if (!enabled) {
    title = "Antenna stages disabled";
    description = "Enable an antenna stage and its parent groups before computing the study.";
    badgeLabel = "Disabled";
    badgeTone = "warning";
  } else if (hasRun === null) {
    title = "Antenna execution state unavailable";
    description = "The authored stages are listed below. Waiting for the current session status before reporting whether execution has started.";
    badgeLabel = "Awaiting status";
    badgeTone = "info";
  } else if (hasRun) {
    title = "Antenna execution progress unavailable";
    description = "The authored stages are listed below. No matching antenna execution record is published for the current session and run.";
    badgeLabel = "No active record";
    badgeTone = "warning";
  } else {
    title = "Antenna stage configured — not started";
    description = "Compute starts study validation and preparation. Progress and estimated time appear when the solver publishes its workload.";
    badgeLabel = "Ready";
    badgeTone = "accent";
  }

  return (
    <div className="fm-footer-telemetry fm-footer-telemetry--authored" role="region" aria-label="Antenna telemetry">
      <div className="fm-footer-telemetry__metrics">
        <div
          className="fm-footer-telemetry__metrics-grid fm-footer-telemetry__metrics-grid--compact"
          data-card-count={stages.length > 0 ? "2" : "1"}
        >
          <section
            aria-label="Antenna study status"
            className="fm-footer-telemetry__group"
            data-card="antenna-authored-status"
            data-group="runtime"
          >
            <header className="fm-footer-telemetry__group-head">
              <h3 className="fm-footer-telemetry__group-title">Antenna study</h3>
              <span className="fm-footer-telemetry__pill" data-tone={badgeTone}>
                <Radio size={11} aria-hidden="true" />
                {badgeLabel}
              </span>
            </header>
            <div className="fm-footer-telemetry__authored-summary">
              <strong className="fm-footer-telemetry__authored-title">{title}</strong>
              <span className="fm-footer-telemetry__authored-desc">{description}</span>
            </div>
          </section>

          {stages.length > 0 ? (
            <section
              aria-label="Scheduled antenna stages"
              className="fm-footer-telemetry__group"
              data-card="antenna-authored-stages"
              data-group="solver"
            >
              <header className="fm-footer-telemetry__group-head">
                <h3 className="fm-footer-telemetry__group-title">Scheduled stages</h3>
                <span className="fm-footer-telemetry__stage-badge">
                  {stages.length} {stages.length === 1 ? "stage" : "stages"}
                </span>
              </header>
              <ul className="fm-footer-telemetry__stage-list">
                {stages.map((stage, index) => {
                  const itemKey = stage.queueId ?? stage.id ?? String(index);
                  const stageName = stage.label ?? stage.id ?? "Antenna stage";
                  const stageIdText = stage.label && stage.id ? ` (${stage.id})` : "";
                  const stateText = stage.enabled ? "Enabled" : "Disabled";
                  const definitionText = stage.definition
                    ? `Source: ${stage.definition.source_object_id} · Transport: ${stage.definition.current_transport_id}`
                    : "Definition unavailable";
                  const fullSummary = `${stageName}${stageIdText} · ${stateText} · ${definitionText}`;
                  const isCopied = copiedId === itemKey;
                  return (
                    <li key={itemKey} className="fm-footer-telemetry__stage-item" data-enabled={stage.enabled ? "true" : "false"}>
                      <div className="fm-footer-telemetry__stage-item-main">
                        <span className="fm-footer-telemetry__stage-item-name">
                          <span>{stageName}{stageIdText}</span>
                          <span
                            className="fm-footer-telemetry__pill fm-footer-telemetry__pill--compact"
                            data-tone={stage.enabled ? "success" : "neutral"}
                          >
                            {stateText}
                          </span>
                        </span>
                        <span className="fm-footer-telemetry__stage-item-meta">
                          {definitionText}
                        </span>
                      </div>
                      <button
                        type="button"
                        className="fm-footer-telemetry__icon-btn"
                        data-copied={isCopied ? "true" : undefined}
                        aria-label={`Copy ${stageName} details`}
                        title={isCopied ? "Copied stage summary" : "Copy stage summary"}
                        onClick={() => handleCopyStage(itemKey, fullSummary, stageName)}
                      >
                        {isCopied ? <Check size={12} aria-hidden="true" /> : <Clipboard size={12} aria-hidden="true" />}
                      </button>
                    </li>
                  );
                })}
              </ul>
            </section>
          ) : null}
        </div>
      </div>
      <span className="fm-footer-telemetry__live-region" role="status" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}
