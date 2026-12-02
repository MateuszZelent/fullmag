"use client";

import {
  Activity,
  AlertCircle,
  AlertTriangle,
  Check,
  Clock,
  Copy,
  Download,
  Maximize2,
  Play,
  Square,
  Trash2,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { serializeDiagnosticArtifactJson } from "@/kernel/performance/diagnostic-recorder/diagnosticArtifactExport";
import type {
  DiagnosticAnyRecord,
  DiagnosticRecorderProfile,
} from "@/kernel/performance/diagnostic-recorder/diagnosticRecorderTypes";
import { useDiagnosticRecorderSnapshot } from "@/kernel/performance/diagnostic-recorder/useDiagnosticRecorderSnapshot";
import type { ModuleProps } from "@/kernel/types";
import { copyTextToClipboard } from "@/shared/browser/copyTextToClipboard";
import { Button } from "@/shared/ui/Button";

const PROFILE_OPTIONS: readonly {
  label: string;
  value: DiagnosticRecorderProfile;
}[] = [
  { label: "Boot", value: "boot" },
  { label: "Session", value: "session" },
  { label: "Viewport 3D", value: "viewport-3d" },
  { label: "Memory leak", value: "memory-leak" },
  { label: "Forensic", value: "forensic" },
];

export function DiagnosticRecorderFooterPanel({
  kernel,
}: {
  kernel: ModuleProps["kernel"];
}) {
  const snapshot = useDiagnosticRecorderSnapshot(kernel.diagnosticRecorder);
  const [profileSelection, setProfileSelection] = useState<{
    base: DiagnosticRecorderProfile;
    value: DiagnosticRecorderProfile;
  }>({ base: snapshot.profile, value: snapshot.profile });
  const selectedProfile =
    profileSelection.base === snapshot.profile
      ? profileSelection.value
      : snapshot.profile;
  const [copiedSummary, setCopiedSummary] = useState(false);
  const [announcement, setAnnouncement] = useState("");
  const [liveNowMs, setLiveNowMs] = useState<number | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (!snapshot.recording) {
      return;
    }
    const intervalId = setInterval(() => {
      setLiveNowMs(Date.now());
    }, 1000);
    return () => {
      clearInterval(intervalId);
    };
  }, [snapshot.recording]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const slowest = snapshot.summary.slowestRecord;
  const latestMemory = snapshot.streams.memory.at(-1);
  const memoryBytes =
    latestMemory?.usedJSHeapBytes ?? latestMemory?.trackedBytes ?? null;
  const viewportResourceCount = snapshot.streams.viewport3d.filter(
    (record) => record.name === "viewport-3d.resource-tracked",
  ).length;
  const consoleErrorCount = snapshot.streams.console.filter(
    (record) => record.level === "error",
  ).length;

  const captureSpanMs = useMemo(
    () =>
      computeCaptureDurationMs(
        snapshot.streams,
        snapshot.recording ? liveNowMs : null,
      ),
    [liveNowMs, snapshot.recording, snapshot.streams],
  );

  const channels = useMemo(
    () => [
      {
        count: snapshot.streams.requests.length,
        id: "requests",
        label: "Requests",
        tone: "default" as const,
      },
      {
        count: snapshot.streams.performance.length,
        id: "performance",
        label: "Main thread",
        tone: "default" as const,
      },
      {
        count:
          snapshot.streams.viewport3d.length +
          snapshot.streams.viewport3dBuild.length,
        id: "viewport3d",
        label: "Viewport 3D",
        tone: "default" as const,
      },
      {
        count: snapshot.streams.react.length,
        id: "react",
        label: "React",
        tone: "default" as const,
      },
      {
        count: snapshot.streams.resources.length,
        id: "resources",
        label: "Resources",
        tone: "default" as const,
      },
      {
        count: snapshot.streams.console.length,
        id: "console",
        label: "Console",
        tone: consoleErrorCount > 0 ? ("danger" as const) : ("default" as const),
      },
      {
        count: snapshot.streams.memory.length,
        id: "memory",
        label: "Memory",
        tone: "default" as const,
      },
      {
        count: snapshot.streams.timeline.length,
        id: "timeline",
        label: "Timeline",
        tone: "default" as const,
      },
    ],
    [consoleErrorCount, snapshot.streams],
  );

  const activeChannelCount = channels.filter((item) => item.count > 0).length;

  const recentRecords = useMemo(
    () => collectRecentRecords(snapshot.streams, 3),
    [snapshot.streams],
  );

  const recordUsagePct =
    snapshot.maxRecords > 0
      ? Math.min(
          100,
          Math.round((snapshot.summary.recordCount / snapshot.maxRecords) * 100),
        )
      : 0;
  const bufferUsagePct =
    snapshot.maxBytes > 0
      ? Math.min(
          100,
          Math.round((snapshot.estimatedByteLength / snapshot.maxBytes) * 100),
        )
      : 0;
  const bufferTone =
    bufferUsagePct >= 90
      ? "danger"
      : bufferUsagePct >= 75
        ? "warning"
        : "accent";

  const handleToggleRecording = useCallback(() => {
    if (snapshot.recording) {
      kernel.diagnosticRecorder.stop();
      setLiveNowMs(null);
      setAnnouncement("Stopped diagnostic recording.");
    } else {
      kernel.diagnosticRecorder.start(selectedProfile);
      setLiveNowMs(Date.now());
      setAnnouncement(
        `Started diagnostic recording with ${selectedProfile} profile.`,
      );
    }
  }, [kernel.diagnosticRecorder, selectedProfile, snapshot.recording]);

  const handleProfileChange = useCallback(
    (nextProfile: DiagnosticRecorderProfile) => {
      setProfileSelection({ base: snapshot.profile, value: nextProfile });
      if (snapshot.recording) {
        kernel.diagnosticRecorder.start(nextProfile);
        setAnnouncement(`Switched active diagnostic profile to ${nextProfile}.`);
      }
    },
    [kernel.diagnosticRecorder, snapshot.profile, snapshot.recording],
  );

  const handleClearClick = useCallback(() => {
    kernel.diagnosticRecorder.clear();
    setAnnouncement("Cleared captured diagnostic records.");
  }, [kernel.diagnosticRecorder]);

  const handleCopySummaryClick = useCallback(async () => {
    const artifact = kernel.diagnosticRecorder.exportArtifact();
    try {
      await copyTextToClipboard(artifact.suspectReport.text);
      setCopiedSummary(true);
      setAnnouncement("Copied diagnostic summary report to clipboard.");
    } catch {
      setAnnouncement("Failed to copy diagnostic summary report.");
    }
    if (copyTimerRef.current !== null) {
      clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = setTimeout(() => {
      setCopiedSummary(false);
      copyTimerRef.current = null;
    }, 1800);
  }, [kernel.diagnosticRecorder]);

  const handleOpenClick = useCallback(() => {
    kernel.bus.emit("diagnostics:recorder-open-requested", {
      source: "footer",
    });
  }, [kernel.bus]);

  const handleExportClick = useCallback(() => {
    const artifact = kernel.diagnosticRecorder.exportArtifact();
    downloadTextFile({
      filename: diagnosticArtifactFilename(snapshot.scenario),
      mimeType: "application/json",
      text: serializeDiagnosticArtifactJson(artifact),
    });
    setAnnouncement(`Exported diagnostic JSON for ${snapshot.scenario}.`);
  }, [kernel.diagnosticRecorder, snapshot.scenario]);

  return (
    <div className="fm-footer-recorder" data-recording={snapshot.recording}>
      <div
        className="fm-footer-recorder__toolbar"
        role="toolbar"
        aria-label="Diagnostic recorder controls"
      >
        <div
          className="fm-footer-recorder__toolbar-group"
          role="group"
          aria-label="Recording state and profile"
        >
          <span
            className="fm-footer-recorder__status-pill"
            data-tone={snapshot.recording ? "live" : "neutral"}
          >
            <span
              className="fm-footer-recorder__status-dot"
              aria-hidden="true"
            />
            <span>{snapshot.recording ? "Recording" : "Idle"}</span>
          </span>

          <span
            className="fm-footer-recorder__duration"
            aria-label={`Capture duration ${formatDurationCompact(captureSpanMs)}`}
            title="Captured time span"
          >
            <Clock size={12} aria-hidden="true" />
            <span>{formatDurationCompact(captureSpanMs)}</span>
          </span>

          <span
            className="fm-footer-recorder__sep"
            role="separator"
            aria-orientation="vertical"
          />

          <label className="fm-footer-recorder__profile-field">
            <span className="fm-footer-recorder__profile-label">Profile</span>
            <select
              aria-label="Diagnostic profile"
              className="fm-footer-recorder__profile-select"
              value={selectedProfile}
              onChange={(event) =>
                handleProfileChange(
                  event.target.value as DiagnosticRecorderProfile,
                )
              }
            >
              {PROFILE_OPTIONS.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </select>
          </label>

          <Button
            size="sm"
            type="button"
            variant={snapshot.recording ? "danger" : "primary"}
            onClick={handleToggleRecording}
          >
            {snapshot.recording ? (
              <>
                <Square size={12} aria-hidden="true" />
                Stop
              </>
            ) : (
              <>
                <Play size={12} aria-hidden="true" />
                Start
              </>
            )}
          </Button>

          <Button
            size="sm"
            type="button"
            variant="ghost"
            disabled={snapshot.summary.recordCount === 0}
            aria-label="Clear captured diagnostics"
            onClick={handleClearClick}
          >
            <Trash2 size={13} aria-hidden="true" />
            Clear
          </Button>
        </div>

        <div
          className="fm-footer-recorder__actions"
          role="group"
          aria-label="Diagnostic export actions"
        >
          <Button
            size="sm"
            type="button"
            variant="ghost"
            onClick={() => void handleCopySummaryClick()}
          >
            {copiedSummary ? (
              <Check size={13} aria-hidden="true" />
            ) : (
              <Copy size={13} aria-hidden="true" />
            )}
            {copiedSummary ? "Copied" : "Copy summary"}
          </Button>
          <Button
            size="sm"
            type="button"
            variant="secondary"
            onClick={handleExportClick}
          >
            <Download size={13} aria-hidden="true" />
            Export JSON
          </Button>
          <Button
            size="sm"
            type="button"
            variant="secondary"
            onClick={handleOpenClick}
          >
            <Maximize2 size={13} aria-hidden="true" />
            Open recorder
          </Button>
        </div>
      </div>

      <div className="fm-footer-recorder__board">
        <section
          className="fm-footer-recorder__card"
          data-category="diagnostics"
          aria-label="Capture status and budget"
        >
          <div className="fm-footer-recorder__card-header">
            <span className="fm-footer-recorder__card-dot" aria-hidden="true" />
            <span className="fm-footer-recorder__card-title">Capture</span>
            <span className="fm-footer-recorder__card-meta">
              {snapshot.profile}
            </span>
          </div>

          <div className="fm-footer-recorder__kv-list">
            <div className="fm-footer-recorder__kv-row">
              <span className="fm-footer-recorder__kv-label">Samples</span>
              <span className="fm-footer-recorder__kv-value">
                {snapshot.summary.recordCount} / {snapshot.maxRecords}
              </span>
            </div>
            <div
              className="fm-footer-recorder__meter"
              role="progressbar"
              aria-label="Sample buffer usage"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={recordUsagePct}
            >
              <div
                className="fm-footer-recorder__meter-fill"
                data-tone={recordUsagePct >= 90 ? "warning" : "accent"}
                style={{ width: `${recordUsagePct}%` }}
              />
            </div>

            <div className="fm-footer-recorder__kv-row">
              <span className="fm-footer-recorder__kv-label">Buffer</span>
              <span className="fm-footer-recorder__kv-value">
                {formatBytes(snapshot.estimatedByteLength)} /{" "}
                {formatBytes(snapshot.maxBytes)}
              </span>
            </div>
            <div
              className="fm-footer-recorder__meter"
              role="progressbar"
              aria-label="Memory budget usage"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={bufferUsagePct}
            >
              <div
                className="fm-footer-recorder__meter-fill"
                data-tone={bufferTone}
                style={{ width: `${bufferUsagePct}%` }}
              />
            </div>

            <div className="fm-footer-recorder__kv-row">
              <span className="fm-footer-recorder__kv-label">JS Heap</span>
              <span className="fm-footer-recorder__kv-value">
                {formatBytes(memoryBytes)}
              </span>
            </div>

            <div className="fm-footer-recorder__severity-row">
              <span
                className="fm-footer-recorder__pill"
                data-tone={
                  snapshot.summary.criticalCount > 0 ? "danger" : "neutral"
                }
              >
                <AlertCircle size={11} aria-hidden="true" />
                <span>Critical {snapshot.summary.criticalCount}</span>
              </span>
              <span
                className="fm-footer-recorder__pill"
                data-tone={
                  snapshot.summary.warningCount > 0 ? "warning" : "neutral"
                }
              >
                <AlertTriangle size={11} aria-hidden="true" />
                <span>Warn {snapshot.summary.warningCount}</span>
              </span>
              {snapshot.droppedCount > 0 ? (
                <span
                  className="fm-footer-recorder__pill"
                  data-tone="warning"
                >
                  <span>Dropped {snapshot.droppedCount}</span>
                </span>
              ) : null}
            </div>
          </div>
        </section>

        <section
          className="fm-footer-recorder__card"
          data-category="runtime"
          aria-label="Capture channels"
        >
          <div className="fm-footer-recorder__card-header">
            <span className="fm-footer-recorder__card-dot" aria-hidden="true" />
            <span className="fm-footer-recorder__card-title">Channels</span>
            <span className="fm-footer-recorder__card-meta">
              {activeChannelCount}/{channels.length} active
            </span>
          </div>

          <div className="fm-footer-recorder__channels">
            {channels.map((channel) => (
              <div
                key={channel.id}
                className="fm-footer-recorder__channel"
                data-active={channel.count > 0 ? "true" : "false"}
                data-tone={channel.tone}
              >
                <span className="fm-footer-recorder__channel-label">
                  {channel.label}
                </span>
                <strong className="fm-footer-recorder__channel-count">
                  {channel.count}
                </strong>
              </div>
            ))}
          </div>
        </section>

        <section
          className="fm-footer-recorder__card"
          data-category="solver"
          aria-label="Bundle highlights and recent samples"
        >
          <div className="fm-footer-recorder__card-header">
            <span className="fm-footer-recorder__card-dot" aria-hidden="true" />
            <span className="fm-footer-recorder__card-title">
              Bundle summary
            </span>
            <span className="fm-footer-recorder__card-meta">
              {snapshot.scenario}
            </span>
          </div>

          <div className="fm-footer-recorder__kv-list">
            <div className="fm-footer-recorder__kv-row">
              <span className="fm-footer-recorder__kv-label">Slowest</span>
              <span
                className="fm-footer-recorder__kv-value fm-footer-recorder__slowest"
                tabIndex={0}
                title={
                  slowest
                    ? `${slowest.name} (${formatMs(slowest.durationMs)})`
                    : "No timed samples"
                }
              >
                {slowest
                  ? `${slowest.name} · ${formatMs(slowest.durationMs)}`
                  : "n/a"}
              </span>
            </div>

            <div className="fm-footer-recorder__kv-row">
              <span className="fm-footer-recorder__kv-label">Viewport 3D</span>
              <span className="fm-footer-recorder__kv-value">
                {viewportResourceCount} tracked ·{" "}
                {snapshot.streams.viewport3dBuild.length} builds
              </span>
            </div>

            {recentRecords.length > 0 ? (
              <ul
                className="fm-footer-recorder__recent"
                aria-label="Recent diagnostic records"
              >
                {recentRecords.map((record) => (
                  <li
                    key={record.id || `${record.timestampMs}:${record.name}`}
                    className="fm-footer-recorder__recent-item"
                    data-severity={record.severity}
                  >
                    <span className="fm-footer-recorder__recent-lane">
                      {record.lane}
                    </span>
                    <span
                      className="fm-footer-recorder__recent-name"
                      tabIndex={0}
                      title={record.name}
                    >
                      {record.name}
                    </span>
                    <span className="fm-footer-recorder__recent-dur">
                      {record.durationMs !== null
                        ? formatMs(record.durationMs)
                        : record.severity}
                    </span>
                  </li>
                ))}
              </ul>
            ) : (
              <div className="fm-footer-recorder__idle-hint" role="status">
                <Activity size={12} aria-hidden="true" />
                <span>
                  {snapshot.recording
                    ? "Listening for requests, frames, and memory samples."
                    : "Press Start to capture a diagnostic bundle."}
                </span>
              </div>
            )}
          </div>
        </section>
      </div>

      <span className="fm-visually-hidden" role="status" aria-live="polite">
        {announcement}
      </span>
    </div>
  );
}

function computeCaptureDurationMs(
  streams: ReturnType<
    ModuleProps["kernel"]["diagnosticRecorder"]["getSnapshot"]
  >["streams"],
  liveNowMs: number | null,
): number {
  let minTs = Number.POSITIVE_INFINITY;
  let maxTs = Number.NEGATIVE_INFINITY;
  for (const list of Object.values(streams) as DiagnosticAnyRecord[][]) {
    for (const record of list) {
      if (!Number.isFinite(record.timestampMs)) continue;
      if (record.timestampMs < minTs) minTs = record.timestampMs;
      if (record.timestampMs > maxTs) maxTs = record.timestampMs;
    }
  }
  if (!Number.isFinite(minTs)) return 0;
  const endTs =
    typeof liveNowMs === "number" && liveNowMs > maxTs ? liveNowMs : maxTs;
  return Math.max(0, endTs - minTs);
}

function collectRecentRecords(
  streams: ReturnType<
    ModuleProps["kernel"]["diagnosticRecorder"]["getSnapshot"]
  >["streams"],
  limit: number,
): DiagnosticAnyRecord[] {
  const all = (Object.values(streams).flat() as DiagnosticAnyRecord[]).filter(
    (record) => Number.isFinite(record.timestampMs),
  );
  return all
    .toSorted((left, right) => right.timestampMs - left.timestampMs)
    .slice(0, limit);
}

function formatDurationCompact(durationMs: number): string {
  if (!Number.isFinite(durationMs) || durationMs <= 0) return "0.0 s";
  if (durationMs < 10_000) return `${(durationMs / 1000).toFixed(1)} s`;
  const totalSeconds = Math.floor(durationMs / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes === 0) return `${totalSeconds} s`;
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}

function formatBytes(bytes: number | null): string {
  if (bytes === null) return "n/a";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function formatMs(value: number | null): string {
  return typeof value === "number" ? `${value.toFixed(1)} ms` : "n/a";
}

function diagnosticArtifactFilename(scenario: string): string {
  return `fullmag-diagnostics-${Date.now()}-${scenario}.json`;
}

function downloadTextFile({
  filename,
  mimeType,
  text,
}: {
  filename: string;
  mimeType: string;
  text: string;
}): void {
  const url = URL.createObjectURL(new Blob([text], { type: mimeType }));
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.click();
  URL.revokeObjectURL(url);
}
