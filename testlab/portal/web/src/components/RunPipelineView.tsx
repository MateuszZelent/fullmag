import {
  AlertTriangle,
  ArrowLeft,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Download,
  ExternalLink,
  Eye,
  Film,
  Flag,
  GitBranch,
  Image,
  Loader2,
  MonitorPlay,
  RotateCcw,
  ShieldCheck,
  SkipForward,
  Square,
  Terminal,
  XCircle,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import type {
  AttemptLogEntry,
  AttemptStageKey,
  AttemptStageRecord,
  AttemptStageStatus,
  LabRunRecord,
  LiveFrameRecord,
  PortalStreamMessage,
  TelemetrySampleRow,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { queueStatus } from "../model/runQueue";

export interface RunPipelineViewProps {
  readonly run: LabRunRecord;
  readonly onCancelRun: (runId: string) => void;
  readonly onRerun?: (run: LabRunRecord) => void;
  readonly rerunBusy?: boolean;
  readonly onRunUpdated: (run: LabRunRecord) => void;
  readonly onBackToStudy?: () => void;
}

function formatDurationMs(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms)) return "—";
  if (ms < 1000) return `${Math.round(ms)} ms`;
  const totalSec = ms / 1000;
  if (totalSec < 60) return `${totalSec.toFixed(1)} s`;
  const mins = Math.floor(totalSec / 60);
  const secs = Math.floor(totalSec % 60);
  return `${mins}m ${String(secs).padStart(2, "0")}s`;
}

function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined) return "—";
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${bytes} B`;
}

function formatLogTime(iso: string): string {
  try {
    const d = new Date(iso);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}:${String(d.getSeconds()).padStart(2, "0")}.${String(d.getMilliseconds()).padStart(3, "0")}`;
  } catch {
    return iso;
  }
}

function formatCompactJson(value: unknown): string {
  if (value === null || value === undefined) return "—";
  if (typeof value === "string" || typeof value === "number" || typeof value === "boolean") {
    return String(value);
  }
  return JSON.stringify(value);
}

function StageStatusIcon({ status }: { readonly status: AttemptStageStatus }) {
  switch (status) {
    case "completed":
      return <CheckCircle2 size={15} className="tl-stage-icon tl-stage-icon--ok" aria-hidden="true" />;
    case "running":
      return <Loader2 size={15} className="tl-stage-icon tl-stage-icon--running" aria-hidden="true" />;
    case "failed":
      return <XCircle size={15} className="tl-stage-icon tl-stage-icon--fail" aria-hidden="true" />;
    case "skipped":
      return <SkipForward size={15} className="tl-stage-icon tl-stage-icon--muted" aria-hidden="true" />;
    case "cancelled":
      return <AlertTriangle size={15} className="tl-stage-icon tl-stage-icon--warn" aria-hidden="true" />;
    default:
      return <Clock size={15} className="tl-stage-icon tl-stage-icon--muted" aria-hidden="true" />;
  }
}

function TelemetrySparkline({
  title,
  unit,
  points,
  color,
}: {
  readonly title: string;
  readonly unit: string;
  readonly points: readonly { tMs: number; value: number }[];
  readonly color: string;
}) {
  if (points.length === 0) return null;
  const maxVal = Math.max(...points.map((p) => p.value), 1e-6);
  const minT = points[0]!.tMs;
  const maxT = Math.max(points[points.length - 1]!.tMs, minT + 1);
  const width = 260;
  const height = 64;
  const coords = points.map((p, idx) => {
    const x =
      points.length === 1
        ? width / 2
        : ((p.tMs - minT) / (maxT - minT)) * (width - 12) + 6;
    const y = height - 8 - (p.value / maxVal) * (height - 18);
    return `${idx === 0 ? "M" : "L"}${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const latest = points[points.length - 1]!.value;
  return (
    <div className="tl-spark-card">
      <div className="tl-spark-card__head">
        <span>{title}</span>
        <strong>
          szczyt: {maxVal.toFixed(1)} {unit} · ost.: {latest.toFixed(1)} {unit}
        </strong>
      </div>
      <svg viewBox={`0 0 ${width} ${height}`} className="tl-spark-svg" role="img" aria-label={title}>
        <path d={coords.join(" ")} fill="none" stroke={color} strokeWidth="2" strokeLinecap="round" />
      </svg>
    </div>
  );
}

export function RunPipelineView(props: RunPipelineViewProps) {
  const readOnly = usePortalReadOnly();
  const [liveRun, setLiveRun] = useState<LabRunRecord>(props.run);
  const [logs, setLogs] = useState<AttemptLogEntry[]>([]);
  const [liveFrame, setLiveFrame] = useState<LiveFrameRecord | null>(null);
  const [streamConnected, setStreamConnected] = useState(false);
  const [selectedStage, setSelectedStage] = useState<AttemptStageKey | "all">("all");
  const [collapsedStages, setCollapsedStages] = useState<Record<string, boolean>>({});
  const [logSearch, setLogSearch] = useState("");
  const [autoScroll, setAutoScroll] = useState(true);
  const [copiedLogs, setCopiedLogs] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);
  const [nowTick, setNowTick] = useState(() => Date.now());
  const [reconcilingBusy, setReconcilingBusy] = useState(false);
  const [ghIssueBusy, setGhIssueBusy] = useState(false);
  const [ghIssueError, setGhIssueError] = useState<string | null>(null);

  // Inline artifact viewer & telemetry charts state
  const [monitorView, setMonitorView] = useState<"video" | "snapshot">("video");
  const [videoLoadFailed, setVideoLoadFailed] = useState(false);
  const [previewArtifact, setPreviewArtifact] = useState<{
    path: string;
    contentType: string;
    text?: string;
    loading: boolean;
  } | null>(null);
  const previewReqSeqRef = useRef(0);
  const [telemetryRows, setTelemetryRows] = useState<TelemetrySampleRow[]>([]);

  const logEndRef = useRef<HTMLDivElement | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
    };
  }, []);

  useEffect(() => {
    setLiveRun(props.run);
  }, [props.run]);

  const attempt = liveRun.attempts[liveRun.attempts.length - 1] ?? null;
  const gpu = attempt ?? liveRun;
  const telemetryGpu = attempt?.telemetry?.gpu_devices?.find(
    (device) => device.device_id === attempt?.telemetry?.gpu_device_id,
  );
  const attemptId = attempt?.attempt_id ?? null;
  const isActive =
    liveRun.status === "queued" || liveRun.status === "running" || liveRun.status === "reconciling";

  // Smooth elapsed-time ticker while run is active
  useEffect(() => {
    if (!isActive) return;
    const timer = setInterval(() => setNowTick(Date.now()), 300);
    return () => clearInterval(timer);
  }, [isActive]);

  // Dedicated run-scoped SSE stream for instant stages, live logs, and live Chromium frames
  useEffect(() => {
    setLogs([]);
    setLiveFrame(null);
    setPreviewArtifact(null);
    setTelemetryRows([]);

    const es = new EventSource(`/api/runs/${encodeURIComponent(props.run.lab_run_id)}/stream`);
    es.onopen = () => setStreamConnected(true);
    es.onerror = () => setStreamConnected(false);

    const handleSnapshot = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const payload = msg.payload as {
          run?: LabRunRecord | null;
          logs?: AttemptLogEntry[];
          live_frame?: LiveFrameRecord | null;
        };
        if (payload.run) {
          setLiveRun(payload.run);
          props.onRunUpdated(payload.run);
        }
        if (Array.isArray(payload.logs)) {
          setLogs(payload.logs);
        }
        if (payload.live_frame) {
          setLiveFrame(payload.live_frame);
        }
      } catch {
        // Ignore malformed SSE snapshot.
      }
    };

    const handleRunUpdated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const payload = msg.payload as { run?: LabRunRecord };
        if (payload.run) {
          setLiveRun(payload.run);
          props.onRunUpdated(payload.run);
        }
      } catch {
        // Ignore malformed SSE message.
      }
    };

    const handleStageUpdated = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const payload = msg.payload as { stage?: AttemptStageRecord };
        if (!payload.stage) return;
        const stage = payload.stage;
        setLiveRun((prev) => ({
          ...prev,
          attempts: prev.attempts.map((a) => {
            if (a.attempt_id !== stage.attempt_id) return a;
            const exists = a.stages.some((s) => s.stage_key === stage.stage_key);
            const nextStages = exists
              ? a.stages.map((s) => (s.stage_key === stage.stage_key ? stage : s))
              : [...a.stages, stage].sort((x, y) => x.position - y.position);
            return { ...a, stages: nextStages };
          }),
        }));
      } catch {
        // Ignore.
      }
    };

    const handleLogAppended = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const payload = msg.payload as { entries?: AttemptLogEntry[] };
        if (!Array.isArray(payload.entries) || payload.entries.length === 0) return;
        setLogs((prev) => {
          const seen = new Set(prev.map((l) => l.log_id));
          const merged = [...prev];
          for (const item of payload.entries!) {
            if (!seen.has(item.log_id)) merged.push(item);
          }
          return merged.slice(-2000);
        });
      } catch {
        // Ignore.
      }
    };

    const handleLiveFrame = (ev: MessageEvent) => {
      try {
        const msg = JSON.parse(ev.data) as PortalStreamMessage;
        const payload = msg.payload as { frame?: LiveFrameRecord };
        if (payload.frame) {
          setLiveFrame(payload.frame);
        }
      } catch {
        // Ignore.
      }
    };

    es.addEventListener("snapshot", handleSnapshot as EventListener);
    es.addEventListener("run.updated", handleRunUpdated as EventListener);
    es.addEventListener("stage.updated", handleStageUpdated as EventListener);
    es.addEventListener("log.appended", handleLogAppended as EventListener);
    es.addEventListener("live_frame.updated", handleLiveFrame as EventListener);

    return () => {
      es.close();
      setStreamConnected(false);
    };
  }, [props.run.lab_run_id]);

  // Follow output inside the console without pulling the whole page down.
  useEffect(() => {
    const scroller = logEndRef.current?.parentElement;
    if (autoScroll && scroller) scroller.scrollTop = scroller.scrollHeight;
  }, [logs.length, autoScroll]);

  // Load telemetry.jsonl once uploaded for inline CPU/RAM/GPU sparkline charts
  const hasTelemetryArtifact = Boolean(
    attempt?.artifacts.some((a) => a.relative_path === "telemetry.jsonl"),
  );
  useEffect(() => {
    if (!attemptId || !hasTelemetryArtifact) return;
    let cancelled = false;
    void testlabApi
      .readArtifactText(attemptId, "telemetry.jsonl")
      .then((text) => {
        if (cancelled) return;
        const parsed: TelemetrySampleRow[] = [];
        for (const line of text.split(/\r?\n/)) {
          const t = line.trim();
          if (!t) continue;
          try {
            parsed.push(JSON.parse(t) as TelemetrySampleRow);
          } catch {
            // Skip invalid line.
          }
        }
        setTelemetryRows(parsed);
      })
      .catch(() => {
        // Ignore telemetry fetch error.
      });
    return () => {
      cancelled = true;
    };
  }, [attemptId, hasTelemetryArtifact]);

  const stages: readonly AttemptStageRecord[] = attempt?.stages ?? [];
  const filteredLogs = useMemo(() => {
    const q = logSearch.trim().toLowerCase();
    return logs.filter((entry) => {
      if (selectedStage !== "all" && entry.stage_key !== selectedStage) return false;
      if (q && !entry.line.toLowerCase().includes(q) && !entry.stage_key.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [logs, logSearch, selectedStage]);

  const logsByStage = useMemo(() => {
    const map = new Map<string, AttemptLogEntry[]>();
    for (const entry of filteredLogs) {
      const list = map.get(entry.stage_key) ?? [];
      list.push(entry);
      map.set(entry.stage_key, list);
    }
    return map;
  }, [filteredLogs]);

  const elapsedMs = useMemo(() => {
    if (!attempt) return null;
    const startMs = Date.parse(attempt.started_at ?? attempt.queued_at);
    const endMs = attempt.finished_at ? Date.parse(attempt.finished_at) : nowTick;
    if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return null;
    return Math.max(0, endMs - startMs);
  }, [attempt, nowTick]);

  const finalViewportArtifact = attempt?.artifacts.find(
    (a) =>
      a.relative_path === "final-viewport.jpg" ||
      a.relative_path.startsWith("screenshots/"),
  );
  const videoArtifact =
    attempt?.artifacts.find((a) => a.relative_path === "recording.webm") ??
    attempt?.artifacts.find(
      (a) => a.relative_path.toLowerCase().endsWith(".webm") || a.content_type.startsWith("video/"),
    );
  const traceArtifact = attempt?.artifacts.find((a) => a.relative_path === "trace.zip");

  useEffect(() => {
    setMonitorView("video");
    setVideoLoadFailed(false);
    previewReqSeqRef.current += 1;
    setPreviewArtifact(null);
  }, [attemptId]);

  const finalViewportUrl =
    finalViewportArtifact && attemptId
      ? testlabApi.artifactDownloadUrl(attemptId, finalViewportArtifact.relative_path)
      : null;
  const videoSrc =
    videoArtifact && attemptId
      ? testlabApi.artifactDownloadUrl(attemptId, videoArtifact.relative_path)
      : null;
  const showVideoMonitor = !isActive && Boolean(videoSrc) && monitorView === "video";

  const previewImgSrc = liveFrame
    ? testlabApi.liveFrameUrl(liveFrame.attempt_id, liveFrame.seq)
    : finalViewportUrl;

  const cpuSeries = useMemo(
    () =>
      telemetryRows
        .filter((r) => r.metric === "cpu_util_pct" && typeof r.value === "number")
        .map((r) => ({ tMs: r.t_ms, value: r.value as number })),
    [telemetryRows],
  );
  const ramSeries = useMemo(
    () =>
      telemetryRows
        .filter((r) => r.metric === "ram_rss_bytes" && typeof r.value === "number")
        .map((r) => ({ tMs: r.t_ms, value: (r.value as number) / (1024 * 1024) })),
    [telemetryRows],
  );
  const gpuSeries = useMemo(
    () =>
      telemetryRows
        .filter((r) => r.metric === "gpu_util_pct" && typeof r.value === "number")
        .map((r) => ({ tMs: r.t_ms, value: r.value as number })),
    [telemetryRows],
  );

  const handleOpenArtifactPreview = async (relativePath: string, contentType: string) => {
    if (!attemptId) return;
    const reqSeq = ++previewReqSeqRef.current;
    if (contentType.startsWith("image/") || contentType.startsWith("video/")) {
      setPreviewArtifact({ path: relativePath, contentType, loading: false });
      return;
    }
    setPreviewArtifact({ path: relativePath, contentType, loading: true });
    try {
      const text = await testlabApi.readArtifactText(attemptId, relativePath);
      if (previewReqSeqRef.current !== reqSeq) return;
      setPreviewArtifact({ path: relativePath, contentType, text, loading: false });
    } catch (err) {
      if (previewReqSeqRef.current !== reqSeq) return;
      setPreviewArtifact({
        path: relativePath,
        contentType,
        text: `Nie udało się wczytać pliku: ${err instanceof Error ? err.message : String(err)}`,
        loading: false,
      });
    }
  };

  const handleCopyLogs = async () => {
    setCopyFailed(false);
    const raw = filteredLogs
      .map((l) => `[${formatLogTime(l.created_at)}] [${l.stage_key}/${l.stream}] ${l.line}`)
      .join("\n");
    try {
      await navigator.clipboard.writeText(raw);
      setCopiedLogs(true);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopiedLogs(false), 1600);
    } catch {
      setCopyFailed(true);
    }
  };

  const handleReconcile = async (state: "stopped" | "failed") => {
    if (!attemptId || reconcilingBusy) return;
    setReconcilingBusy(true);
    try {
      const updated = await testlabApi.reconcileAttempt(attemptId, {
        confirmed_target_state: state,
        actor: "operator",
        note: "Potwierdzone z widoku pipeline w portalu FullMagValid.",
      });
      setLiveRun(updated);
      props.onRunUpdated(updated);
    } finally {
      setReconcilingBusy(false);
    }
  };

  const handleReportGitHubIssue = async () => {
    if (ghIssueBusy) return;
    setGhIssueBusy(true);
    setGhIssueError(null);
    try {
      const res = await testlabApi.reportRunGitHubIssue(liveRun.lab_run_id);
      if (res.run) {
        setLiveRun(res.run);
        props.onRunUpdated(res.run);
      }
    } catch (err) {
      setGhIssueError(
        err instanceof Error ? err.message : "Nie udało się zgłosić GitHub Issue.",
      );
    } finally {
      setGhIssueBusy(false);
    }
  };

  const runState = queueStatus(liveRun);
  const cancelable = liveRun.status === "queued" || liveRun.status === "running";
  const safeIssueUrl =
    liveRun.github_issue_url && liveRun.github_issue_url.startsWith("https://github.com/")
      ? liveRun.github_issue_url
      : null;
  const canManualReportIssue =
    !isActive &&
    (liveRun.verdict === "failed" ||
      liveRun.verdict === "timed_out" ||
      liveRun.verdict === "infra_error");

  return (
    <div className="tl-pipeline-shell" data-testid="run-pipeline-view" data-run-id={liveRun.lab_run_id}>
      {/* GitHub Actions-style Run Header */}
      <div className="tl-surface-card tl-pipeline-header">
        <div className="tl-pipeline-header__top">
          <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0, flexWrap: "wrap" }}>
            {props.onBackToStudy ? (
              <button
                type="button"
                className="fm-button fm-button--secondary"
                onClick={props.onBackToStudy}
                data-testid="pipeline-back-to-study-btn"
              >
                <ArrowLeft size={14} aria-hidden="true" />
                <span>Wróć do badania</span>
              </button>
            ) : null}
            <span
              className={`tl-run-state-badge tl-run-state-badge--${
                runState.tone === "danger" ? "fail" : runState.tone === "active" ? "running" : runState.tone
              }`}
              data-testid="pipeline-verdict-badge"
            >
              {isActive ? (
                <Loader2 size={14} className="tl-spin" aria-hidden="true" />
              ) : liveRun.verdict === "passed" ? (
                <CheckCircle2 size={14} aria-hidden="true" />
              ) : liveRun.verdict === "incomplete" ? (
                <AlertTriangle size={14} aria-hidden="true" />
              ) : (
                <XCircle size={14} aria-hidden="true" />
              )}
              <span>
                {runState.label}
              </span>
            </span>

            <h2 className="tl-surface-card__title" style={{ margin: 0 }}>
              {liveRun.scenario_id} <code style={{ fontSize: 12 }}>{liveRun.version_id.split("@")[1]}</code>
            </h2>

            <span className={`tl-pill ${liveRun.mode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"}`}>
              {liveRun.mode === "solver_headless" ? "Solver" : liveRun.ui_scope === "interface_and_solver" ? "Interfejs i solver" : "Interfejs"}
            </span>

            {liveRun.target_dirty ? (
              <span
                className="tl-pill tl-pill--warn"
                title="Uruchomienie z lokalnymi niezatwierdzonymi zmianami — wynik nie zasila wspólnego cache commitów"
                data-testid="pipeline-dirty-badge"
              >
                Zmiany lokalne
              </span>
            ) : null}

            {liveRun.github_issue_number && safeIssueUrl ? (
              <a
                href={safeIssueUrl}
                target="_blank"
                rel="noreferrer"
                className="tl-pill tl-pill--mono"
                style={{ textDecoration: "none", display: "inline-flex", alignItems: "center", gap: 4 }}
                data-testid="pipeline-github-issue-link"
              >
                <span>GitHub #{liveRun.github_issue_number}</span>
                <ExternalLink size={11} aria-hidden="true" />
              </a>
            ) : null}

            {streamConnected ? (
              <span className="tl-live-dot-pill" data-testid="sse-live-indicator">
                <span className="tl-live-dot" aria-hidden="true" />
                <span>Na żywo</span>
              </span>
            ) : null}
          </div>

          <div className="tl-pipeline-actions">
            <span className="tl-pill tl-pill--mono" title="Czas trwania próby">
              <Clock size={12} aria-hidden="true" />
              {formatDurationMs(elapsedMs)}
            </span>
            {!readOnly && cancelable ? (
              <button
                type="button"
                className="fm-button fm-button--danger"
                style={{ paddingInline: 10, fontSize: 12 }}
                onClick={() => props.onCancelRun(liveRun.lab_run_id)}
              >
                <Square size={12} aria-hidden="true" />
                <span>Anuluj</span>
              </button>
            ) : null}
            {!readOnly && !isActive && props.onRerun ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ paddingInline: 10, fontSize: 12 }}
                disabled={props.rerunBusy}
                onClick={() => props.onRerun?.(liveRun)}
                data-testid="pipeline-rerun-button"
                title="Sprawdź wersję i ustawienia przed ponownym uruchomieniem"
              >
                <RotateCcw size={13} aria-hidden="true" />
                <span>{props.rerunBusy ? "Kolejkowanie..." : "Uruchom ponownie"}</span>
              </button>
            ) : null}
            {!readOnly && canManualReportIssue ? (
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ paddingInline: 10, fontSize: 12 }}
                disabled={ghIssueBusy}
                onClick={() => void handleReportGitHubIssue()}
                data-testid="pipeline-github-issue-button"
                title="Utwórz lub zaktualizuj zgłoszenie regresji w repozytorium GitHub"
              >
                <Flag size={13} aria-hidden="true" />
                <span>
                  {ghIssueBusy
                    ? "Zgłaszanie..."
                    : liveRun.github_issue_number
                      ? `Dopisz do #${liveRun.github_issue_number}`
                      : "Zgłoś GitHub Issue"}
                </span>
              </button>
            ) : null}
            {!readOnly && liveRun.status === "reconciling" ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ paddingInline: 10, fontSize: 12 }}
                disabled={reconcilingBusy}
                onClick={() => void handleReconcile("stopped")}
              >
                <ShieldCheck size={13} aria-hidden="true" />
                <span>Potwierdź zatrzymanie i zwolnij zasób</span>
              </button>
            ) : null}
          </div>
        </div>

        <div className="tl-pipeline-meta-strip">
          <span>
            ID <code>{liveRun.lab_run_id}</code>
          </span>
          <span>
            Próba: <code>{attempt?.attempt_id ?? "—"}</code>
          </span>
          <span>
            Środowisko: <code>{liveRun.environment_id}</code>
          </span>
          {liveRun.target_checkout || liveRun.requested_ref ? (
            <span>
              <GitBranch size={12} style={{ verticalAlign: "-2px", marginRight: 3 }} aria-hidden="true" />
              Źródło <code>{liveRun.target_checkout ?? liveRun.requested_ref}</code>
            </span>
          ) : null}
          {liveRun.target_commit || liveRun.requested_commit_sha ? (
            <span>Docelowy SHA <code>{(liveRun.target_commit ?? liveRun.requested_commit_sha)?.slice(0, 10)}</code></span>
          ) : null}
          {liveRun.executed_commit_sha && (
            <span>Wykonany SHA <code>{liveRun.executed_commit_sha.slice(0, 10)}</code>
              {liveRun.commit_mismatch && <span className="tl-pill tl-pill--danger">Niezgodność</span>}
            </span>
          )}
          <span>
            Wersja celu: <code>{attempt?.target_software_version ?? "—"}</code>
          </span>
          <span>
            {attempt?.resolved_profile ? "Wybrany profil" : "Żądany profil"} <code>{attempt?.resolved_profile ?? liveRun.requested_profile}</code>
          </span>
          <span>
            Zlecił: <code>{liveRun.requested_by}</code>
          </span>
          {(attempt?.allocated_node_id ?? liveRun.allocated_node_id ?? liveRun.machine_id) ? (
            <span>
              Host: <code>{attempt?.allocated_node_id ?? liveRun.allocated_node_id ?? liveRun.machine_id}</code>
            </span>
          ) : null}
          {gpu.confirmed_gpu_uuid || gpu.confirmed_gpu_model ? (
            <span>GPU potwierdzone przez solver <code>{[gpu.confirmed_gpu_model, gpu.confirmed_gpu_uuid].filter(Boolean).join(" · ")}</code></span>
          ) : null}
          {gpu.allocated_gpu_uuid && gpu.allocated_gpu_uuid !== gpu.confirmed_gpu_uuid ? (
            <span>Przydział GPU <code>{[gpu.allocated_gpu_model, gpu.allocated_gpu_uuid].filter(Boolean).join(" · ")}</code></span>
          ) : null}
        </div>

        {ghIssueError ? (
          <div role="alert" className="tl-alert tl-alert--danger" style={{ marginTop: 10 }}>
            <strong>GitHub Issue:</strong> {ghIssueError}
          </div>
        ) : null}

        {attempt?.wait_reason ? (
          <div className="tl-alert tl-alert--warn" style={{ marginTop: 10 }}>
            <strong>Powód oczekiwania:</strong> {attempt.wait_reason}
          </div>
        ) : null}

        {attempt?.result && attempt.result.verification_reasons.length > 0 ? (
          <div className="tl-alert tl-alert--warn" style={{ marginTop: 10 }}>
            <strong>Werdykt weryfikatora portalu:</strong>{" "}
            <code>{attempt.result.verification_reasons.join(", ")}</code>
          </div>
        ) : null}
      </div>

      {/* Horizontal GitHub Actions Pipeline Stepper */}
      <div className="tl-pipeline-stepper" data-testid="pipeline-stages-list">
        {stages.map((st) => {
          const active = selectedStage === st.stage_key;
          const liveDur =
            st.duration_ms !== null
              ? st.duration_ms
              : st.status === "running" && st.started_at
                ? Math.max(0, nowTick - Date.parse(st.started_at))
                : null;
          return (
            <button
              key={st.stage_id}
              type="button"
              className={`tl-stage-card tl-stage-card--${st.status}`}
              aria-pressed={active}
              data-selected={active ? "true" : "false"}
              data-stage-key={st.stage_key}
              data-stage-status={st.status}
              onClick={() =>
                setSelectedStage((prev) => (prev === st.stage_key ? "all" : st.stage_key))
              }
            >
              <div className="tl-stage-card__head">
                <StageStatusIcon status={st.status} />
                <span className="tl-stage-card__title">{st.title}</span>
                <span className="tl-stage-card__dur">{formatDurationMs(liveDur)}</span>
              </div>
              {st.summary ? <div className="tl-stage-card__summary">{st.summary}</div> : null}
            </button>
          );
        })}
      </div>

      {/* Main split: Live Playwright Monitor (UI mode) + GitHub Actions Collapsible Logs */}
      <div className={`tl-pipeline-workspace ${liveRun.mode === "ui" ? "tl-pipeline-workspace--with-monitor" : ""}`}>
        {liveRun.mode === "ui" ? (
          <div className="tl-surface-card tl-browser-monitor" data-testid="playwright-live-monitor">
            <div className="tl-browser-monitor__chrome">
              <div className="tl-browser-dots" aria-hidden="true">
                <span />
                <span />
                <span />
              </div>
              <div className="tl-browser-url" title={liveFrame?.url ?? ""}>
                <MonitorPlay size={12} aria-hidden="true" />
                <span>{liveFrame?.url ?? (isActive ? "Chromium · oczekiwanie…" : "Chromium")}</span>
              </div>
              {isActive && liveFrame ? (
                <span className="tl-live-dot-pill">
                  <span className="tl-live-dot" aria-hidden="true" />
                  <span>Na żywo</span>
                </span>
              ) : !isActive && videoSrc && previewImgSrc ? (
                <div className="tl-browser-mode-toggle" role="group" aria-label="Tryb podglądu przeglądarki">
                  <button
                    type="button"
                    className={`tl-browser-mode-toggle__btn ${monitorView === "video" ? "is-active" : ""}`}
                    onClick={() => {
                      setVideoLoadFailed(false);
                      setMonitorView("video");
                    }}
                    aria-pressed={monitorView === "video"}
                    data-testid="playwright-monitor-tab-video"
                  >
                    <Film size={11} aria-hidden="true" />
                    <span>Nagranie</span>
                  </button>
                  <button
                    type="button"
                    className={`tl-browser-mode-toggle__btn ${monitorView === "snapshot" ? "is-active" : ""}`}
                    onClick={() => setMonitorView("snapshot")}
                    aria-pressed={monitorView === "snapshot"}
                    data-testid="playwright-monitor-tab-snapshot"
                  >
                    <Image size={11} aria-hidden="true" />
                    <span>Klatka</span>
                  </button>
                </div>
              ) : !isActive && videoSrc ? (
                <span className="tl-pill tl-pill--mono">Nagranie</span>
              ) : (
                <span className="tl-pill tl-pill--mono">Playwright</span>
              )}
            </div>

            {liveFrame?.active_action ? (
              <div className="tl-browser-action-bar" data-testid="playwright-active-action">
                {liveFrame.active_step ? <code>{liveFrame.active_step}</code> : null}
                <span>{liveFrame.active_action}</span>
              </div>
            ) : null}

            <div className="tl-browser-screen">
              {showVideoMonitor && videoSrc && !videoLoadFailed ? (
                <video
                  key={`${attemptId}:${videoArtifact?.relative_path ?? "recording.webm"}`}
                  src={videoSrc}
                  poster={finalViewportUrl ?? undefined}
                  controls
                  playsInline
                  preload="metadata"
                  width={960}
                  height={540}
                  aria-label="Nagranie wideo przebiegu testu Playwright"
                  onError={() => setVideoLoadFailed(true)}
                  className="tl-browser-screen__video"
                  data-testid="playwright-recording-video"
                />
              ) : showVideoMonitor && videoLoadFailed ? (
                <div className="tl-browser-screen__empty">
                  <Film size={28} aria-hidden="true" />
                  <p>
                    Nie udało się odtworzyć nagrania w przeglądarce — skorzystaj z przycisku pobierania poniżej.
                  </p>
                </div>
              ) : previewImgSrc ? (
                <img
                  src={previewImgSrc}
                  alt={
                    isActive
                      ? "Podgląd przeglądarki Playwright na żywo"
                      : "Zapisana klatka widoku przeglądarki Playwright"
                  }
                  className="tl-browser-screen__img"
                  data-testid="playwright-live-frame-img"
                />
              ) : (
                <div className="tl-browser-screen__empty">
                  <MonitorPlay size={28} aria-hidden="true" />
                  <p>
                    {isActive
                      ? "Oczekiwanie na pierwszy obraz z przeglądarki."
                      : "Brak zapisanego podglądu ekranu dla tej próby."}
                  </p>
                </div>
              )}
            </div>

            {(videoArtifact || traceArtifact) && attemptId ? (
              <div className="tl-browser-monitor__footer">
                <span style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                  {videoArtifact
                    ? "Nagranie wideo testu Playwright:"
                    : "Pełny ślad interakcji i sieci Playwright:"}
                </span>
                <div style={{ display: "inline-flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                  {videoArtifact ? (
                    <a
                      href={testlabApi.artifactDownloadUrl(attemptId, videoArtifact.relative_path)}
                      download={videoArtifact.relative_path.split("/").pop() ?? "recording.webm"}
                      className="fm-button fm-button--secondary"
                      style={{ minHeight: 26, paddingInline: 10, fontSize: 11, textDecoration: "none" }}
                      data-testid="playwright-recording-download"
                    >
                      <Film size={12} aria-hidden="true" />
                      <span>Pobierz wideo ({formatBytes(videoArtifact.size_bytes)})</span>
                    </a>
                  ) : null}
                  {traceArtifact ? (
                    <a
                      href={testlabApi.artifactDownloadUrl(attemptId, traceArtifact.relative_path)}
                      className="fm-button fm-button--secondary"
                      style={{ minHeight: 26, paddingInline: 10, fontSize: 11, textDecoration: "none" }}
                    >
                      <Download size={12} aria-hidden="true" />
                      <span>Pobierz trace.zip ({formatBytes(traceArtifact.size_bytes)})</span>
                    </a>
                  ) : null}
                </div>
              </div>
            ) : null}
          </div>
        ) : null}

        {/* GitHub Actions-style Collapsible Log Viewer */}
        <div className="tl-surface-card tl-log-console-card" data-testid="pipeline-logs-panel">
          <div className="tl-log-console__toolbar">
            <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
              <Terminal size={14} aria-hidden="true" />
              <strong style={{ fontSize: 13 }}>
                Dziennik próby ({filteredLogs.length})
              </strong>
              {selectedStage !== "all" ? (
                <button
                  type="button"
                  className="tl-pill"
                  style={{ cursor: "pointer" }}
                  onClick={() => setSelectedStage("all")}
                >
                  Etap: {selectedStage} ×
                </button>
              ) : null}
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
              <input
                type="search"
                className="tl-input"
                style={{ width: 172, maxWidth: "100%", fontSize: 12 }}
                placeholder="Filtruj logi…"
                aria-label="Filtruj dziennik próby"
                value={logSearch}
                onChange={(e) => setLogSearch(e.target.value)}
              />
              <label style={{ display: "inline-flex", alignItems: "center", gap: 4, fontSize: 11, color: "var(--fm-text-muted)" }}>
                <input
                  type="checkbox"
                  checked={autoScroll}
                  onChange={(e) => setAutoScroll(e.target.checked)}
                />
                Przewijaj automatycznie
              </label>
              <button
                type="button"
                className="fm-button fm-button--ghost"
                style={{ minHeight: 26, paddingInline: 8, fontSize: 11 }}
                disabled={!filteredLogs.length}
                onClick={() => void handleCopyLogs()}
              >
                {copiedLogs ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
                <span>{copiedLogs ? "Skopiowano" : "Kopiuj"}</span>
              </button>
            </div>
          </div>

          {copyFailed && <p className="tl-log-copy-error" role="alert">Brak dostępu do schowka. Zaznacz i skopiuj wybrane wiersze dziennika.</p>}
          <div className="tl-log-console__body" data-testid="pipeline-logs-stream" role="region" aria-label="Dziennik próby" tabIndex={0}>
            {stages.length === 0 && filteredLogs.length === 0 ? (
              <div className="tl-log-empty">Brak logów dla tej próby.</div>
            ) : (
              (selectedStage === "all" ? stages : stages.filter((s) => s.stage_key === selectedStage)).map(
                (st) => {
                  const stageLines = logsByStage.get(st.stage_key) ?? [];
                  const isCollapsed = collapsedStages[st.stage_key] ?? (st.status === "pending" && stageLines.length === 0);
                  return (
                    <div key={st.stage_id} className="tl-log-group">
                      <button
                        type="button"
                        className="tl-log-group__head"
                        aria-expanded={!isCollapsed}
                        onClick={() =>
                          setCollapsedStages((prev) => ({
                            ...prev,
                            [st.stage_key]: !isCollapsed,
                          }))
                        }
                      >
                        {isCollapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
                        <StageStatusIcon status={st.status} />
                        <span className="tl-log-group__title">{st.title}</span>
                        <span className="tl-log-group__meta">
                          {stageLines.length} wierszy · {formatDurationMs(st.duration_ms)}
                        </span>
                      </button>
                      {!isCollapsed ? (
                        <div className="tl-log-group__lines">
                          {stageLines.length === 0 ? (
                            <div className="tl-log-line tl-log-line--muted">
                              <span className="tl-log-line__no">—</span>
                              <span className="tl-log-line__ts" />
                              <span className="tl-log-badge tl-log-badge--muted">INFO</span>
                              <span className="tl-log-line__text">
                                {st.summary ?? "Brak wpisów w tym etapie."}
                              </span>
                            </div>
                          ) : (
                            stageLines.map((entry, idx) => (
                              <div
                                key={entry.log_id}
                                className={`tl-log-line tl-log-line--${entry.stream}`}
                              >
                                <span className="tl-log-line__no">{idx + 1}</span>
                                <span className="tl-log-line__ts">{formatLogTime(entry.created_at)}</span>
                                <span className={`tl-log-badge tl-log-badge--${entry.stream}`}>
                                  {entry.stream.toUpperCase()}
                                </span>
                                <span className="tl-log-line__text">{entry.line}</span>
                              </div>
                            ))
                          )}
                        </div>
                      ) : null}
                    </div>
                  );
                },
              )
            )}
            <div ref={logEndRef} />
          </div>
        </div>
      </div>

      {/* Certified Assertions, Telemetry Charts & Inline Artifacts */}
      {attempt ? (
        <div className="tl-surface-card" data-testid="attempt-report-card">
          <h3 className="tl-surface-card__title" style={{ marginBottom: 10 }}>
            Raport próby, telemetria i pliki ({attempt.attempt_id})
          </h3>

          <h4 className="tl-section-kicker">Dowody asercji ({attempt.evidence.length})</h4>
          {attempt.evidence.length === 0 ? (
            <p style={{ margin: "0 0 14px", fontSize: 12, color: "var(--fm-text-muted)" }}>
              Brak zarejestrowanych dowodów asercji dla tej próby.
            </p>
          ) : (
            <div className="tl-table-wrap" role="region" aria-label="Dowody asercji" tabIndex={0}>
            <table className="tl-table" style={{ marginBottom: 14 }}>
              <thead>
                <tr>
                  <th>Kryterium</th>
                  <th>Typ</th>
                  <th>Producent</th>
                  <th>Oczekiwane</th>
                  <th>Zaobserwowane</th>
                  <th>Odchylenie / powód</th>
                  <th>Wynik</th>
                </tr>
              </thead>
              <tbody>
                {attempt.evidence.map((ev) => (
                  <tr key={ev.evidence_id}>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>{ev.assertion_id}</td>
                    <td><code>{ev.kind}</code></td>
                    <td><code>{ev.producer_id}</code></td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{formatCompactJson(ev.expected)}</td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{formatCompactJson(ev.observed)}</td>
                    <td style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>{formatCompactJson(ev.deviation)}</td>
                    <td>
                      <span className={`tl-pill ${ev.passed ? "tl-pill--ok" : "tl-pill--danger"}`}>
                        {ev.passed ? "OK" : "BŁĄD"}
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            </div>
          )}

          {attempt.telemetry ? (
            <div style={{ marginBottom: 16 }}>
              <h4 className="tl-section-kicker">
                Telemetria obliczenia ({attempt.telemetry.telemetry_profile_version}) · wykonanie{" "}
                <code>{attempt.target_execution_id ?? "—"}</code>
              </h4>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8, marginBottom: 10 }}>
                <span className={`tl-pill ${attempt.telemetry.telemetry_complete ? "tl-pill--ok" : "tl-pill--warn"}`}>
                  Kompletność: {attempt.telemetry.telemetry_complete ? "kompletna" : "niekompletna"}
                </span>
                <span className="tl-pill">
                  Czas solvera: {attempt.solver_duration_ms !== null ? `${attempt.solver_duration_ms} ms` : "—"}
                </span>
                <span className="tl-pill">CPU: {attempt.telemetry.cpu_time_s ?? "—"} s</span>
                <span className="tl-pill">RAM szczyt: {formatBytes(attempt.telemetry.ram_peak_bytes)}</span>
                {attempt.telemetry.gpu_device_id ? (
                  <span className="tl-pill">
                    Pomiar GPU ({telemetryGpu?.model ?? "CUDA"} ·{" "}
                    {attempt.telemetry.gpu_device_id}): śr. {attempt.telemetry.gpu_avg_util_pct ?? "—"}% · VRAM:{" "}
                    {formatBytes(attempt.telemetry.vram_peak_bytes)}
                  </span>
                ) : null}
                {attempt.telemetry.missing_required_metrics.length > 0 ? (
                  <span className="tl-pill tl-pill--danger">
                    Brakujące metryki: {attempt.telemetry.missing_required_metrics.join(", ")}
                  </span>
                ) : null}
              </div>

              {cpuSeries.length > 0 || ramSeries.length > 0 || gpuSeries.length > 0 ? (
                <div className="tl-spark-grid" data-testid="telemetry-charts">
                  <TelemetrySparkline title="Zużycie CPU" unit="%" points={cpuSeries} color="var(--fm-accent-text)" />
                  <TelemetrySparkline title="Pamięć RAM (RSS)" unit="MiB" points={ramSeries} color="var(--fm-mauve-text)" />
                  <TelemetrySparkline title="Zajętość GPU" unit="%" points={gpuSeries} color="var(--fm-success-text)" />
                </div>
              ) : null}
            </div>
          ) : null}

          <h4 className="tl-section-kicker">Artefakty i logi końcowe ({attempt.artifacts.length})</h4>
          {attempt.artifacts.length === 0 ? (
            <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
              Brak przesłanych artefaktów dla tej próby.
            </p>
          ) : (
            <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
              {attempt.artifacts.map((art) => {
                const previewable =
                  art.content_type.startsWith("text/") ||
                  art.content_type.includes("json") ||
                  art.content_type.startsWith("image/") ||
                  art.content_type.startsWith("video/");
                return (
                  <div key={art.artifact_id} style={{ display: "inline-flex", gap: 4 }}>
                    {previewable ? (
                      <button
                        type="button"
                        className="fm-button fm-button--secondary"
                        style={{ paddingInline: 10, fontSize: 11 }}
                        onClick={() => void handleOpenArtifactPreview(art.relative_path, art.content_type)}
                      >
                        <Eye size={12} aria-hidden="true" />
                        <span>{art.relative_path}</span>
                        <span style={{ color: "var(--fm-text-muted)" }}>({formatBytes(art.size_bytes)})</span>
                      </button>
                    ) : null}
                    <a
                      href={testlabApi.artifactDownloadUrl(attempt.attempt_id, art.relative_path)}
                      download={art.relative_path.split("/").pop() ?? "artifact"}
                      target="_blank"
                      rel="noreferrer"
                      className="fm-button fm-button--ghost"
                      style={{ paddingInline: 8, textDecoration: "none", fontSize: 11 }}
                      title={`Pobierz ${art.relative_path}`}
                    >
                      <Download size={12} aria-hidden="true" />
                      {!previewable ? (
                        <span>
                          {art.relative_path} ({formatBytes(art.size_bytes)})
                        </span>
                      ) : null}
                    </a>
                  </div>
                );
              })}
            </div>
          )}

          {previewArtifact && attemptId ? (
            <div className="tl-artifact-preview" data-testid="inline-artifact-preview">
              <div className="tl-artifact-preview__head">
                <code>{previewArtifact.path}</code>
                <button
                  type="button"
                  className="fm-button fm-button--ghost"
                  style={{ minHeight: 22, paddingInline: 8, fontSize: 11 }}
                  onClick={() => {
                    previewReqSeqRef.current += 1;
                    setPreviewArtifact(null);
                  }}
                >
                  Zamknij
                </button>
              </div>
              {previewArtifact.contentType.startsWith("image/") ? (
                <img
                  src={testlabApi.artifactDownloadUrl(attemptId, previewArtifact.path)}
                  alt={previewArtifact.path}
                  style={{ maxWidth: "100%", borderRadius: 6 }}
                />
              ) : previewArtifact.contentType.startsWith("video/") ? (
                <video
                  key={`${attemptId}:${previewArtifact.path}`}
                  src={testlabApi.artifactDownloadUrl(attemptId, previewArtifact.path)}
                  controls
                  playsInline
                  preload="metadata"
                  width={960}
                  height={540}
                  aria-label={`Podgląd nagrania wideo ${previewArtifact.path}`}
                  className="tl-artifact-preview__video"
                  data-testid="inline-artifact-preview-video"
                />
              ) : (
                <pre className="tl-artifact-preview__code">
                  {previewArtifact.loading ? "Wczytywanie..." : previewArtifact.text || "(pusty plik)"}
                </pre>
              )}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
