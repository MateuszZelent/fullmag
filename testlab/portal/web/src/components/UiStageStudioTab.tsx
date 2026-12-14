import {
  Check,
  Copy,
  FileCode2,
  Image as ImageIcon,
  Layers,
  MonitorPlay,
  Save,
  ShieldCheck,
  Terminal,
  Video,
  XCircle,
} from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState } from "react";

import type {
  AttemptArtifactRecord,
  GuardianReport,
  ScenarioDetailRecord,
  ScenarioDraftInput,
  ScenarioVersionRecord,
  UiRecorderSessionRecord,
  UiStageSpec,
  WebGlProfile,
} from "@testlab/contracts";
import { ApiClientError, testlabApi } from "../api/client";
import { detectEditorLanguageForPath } from "../editor/cmLanguages";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { createSubmissionKey } from "../model/draftFormModel";
import { ConfirmDialog } from "./ConfirmDialog";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import { RemoteRecorderCanvas, type RemoteCanvasInputEvent } from "./RemoteRecorderCanvas";
import {
  formatVisualHygieneBadge,
  StageRecorderRail,
  type RailRecorderCommand,
  type RailRecorderSessionSnapshot,
} from "./StageRecorderRail";
import type { StudyRuns } from "./StudyRunPages";

export interface ScreencastFrameEnvelope {
  readonly seq: number;
  readonly data: string;
}

export function nextScreencastFrameEnvelope(
  prev: ScreencastFrameEnvelope | null,
  data: string,
): ScreencastFrameEnvelope {
  return {
    seq: (prev?.seq ?? 0) + 1,
    data,
  };
}

export function buildModeACliRecordCommand(scenarioId: string, hubOrigin: string): string {
  const cleanOrigin = hubOrigin.trim().replace(/\/+$/, "") || "http://127.0.0.1:4180";
  return `npx testlab ui record ${scenarioId} --hub ${cleanOrigin}`;
}

export function extractGuardianHeatmapArtifacts(
  artifacts: readonly AttemptArtifactRecord[],
): AttemptArtifactRecord[] {
  return artifacts.filter((art) => {
    const lower = art.relative_path.replace(/\\/g, "/").toLowerCase();
    const base = lower.split("/").pop() ?? lower;
    return base.startsWith("guardian-") && base.endsWith(".png");
  });
}

export function findGuardianReportArtifact(
  artifacts: readonly AttemptArtifactRecord[],
): AttemptArtifactRecord | null {
  return (
    artifacts.find((art) => {
      const lower = art.relative_path.replace(/\\/g, "/").toLowerCase();
      return lower === "guardian-report.json" || lower.endsWith("/guardian-report.json");
    }) ?? null
  );
}

function createInitialRailSnapshot(version: ScenarioVersionRecord): RailRecorderSessionSnapshot {
  const stages = version.ui_stages ?? version.manifest.ui_stages ?? [];
  const seed = version.ui_seed ?? version.manifest.ui_seed ?? null;
  return {
    protocolVersion: "fullmagvalid/recorder-wire-v1",
    status: seed ? "recording" : "dirty_prep",
    sealModifier: "ctrl",
    backgroundTracking: "track",
    autoSeedCaptured: seed !== null,
    uiSeed: seed,
    stages,
    pendingSetupActions: [],
    unresolvedExplorationDrift: false,
    driftAlert: null,
    latestGuardianReports: {},
    generatedFixturePaths: [],
  };
}

export interface UiStageStudioTabProps {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly studyRuns: StudyRuns;
  readonly targetCommitSha?: string | null;
  readonly selectedNodeId?: string | null;
  readonly selectedEnvironmentId?: string | null;
  readonly onDirtyChange?: (dirty: boolean) => void;
  readonly onBusyChange?: (busy: boolean) => void;
  readonly onVersionCreated: (updated: ScenarioDetailRecord, newVersionId: string) => void;
}

/**
 * Dedicated `UI Stage Studio` tab mounted for all `scenario.mode === "ui"` scenarios (`B-03`).
 * Hides `.mx3` / `numeric.close` physics widgets, providing:
 * - Mode B in-portal remote recorder (`<RemoteRecorderCanvas />` + `<StageRecorderRail />`)
 * - Mode A 60 FPS local CLI launcher (`npx testlab ui record ...`)
 * - Stage 0 (`ui_seed`) & ordered `ui_stages[]` inspector
 * - CodeMirror 6 TypeScript editor for `scenario.spec.ts` (zero Python `fm.*` completions)
 * - `GuardianSuite` PNG defect heatmap preview from recent UI attempts
 */
export function UiStageStudioTab(props: UiStageStudioTabProps) {
  const readOnly = usePortalReadOnly();
  const { scenario, version } = props;
  const controlId = useId();

  const stages: readonly UiStageSpec[] = useMemo(
    () => version.ui_stages ?? version.manifest.ui_stages ?? [],
    [version.manifest.ui_stages, version.ui_stages],
  );
  const uiSeed = version.ui_seed ?? version.manifest.ui_seed ?? null;
  const [selectedWebglProfile, setSelectedWebglProfile] = useState<WebGlProfile>(
    version.webgl_profile ?? version.manifest.webgl_profile ?? "swiftshader",
  );

  // Package file & TypeScript scenario.spec.ts editor state
  const packageFiles = useMemo(() => {
    const raw = version.package_files ?? ["scenario.yaml", "scenario.spec.ts"];
    return raw.includes("scenario.spec.ts") ? raw : ["scenario.spec.ts", ...raw];
  }, [version.package_files]);
  const [hydratedVersionId, setHydratedVersionId] = useState<string>(version.version_id);
  const [activeFile, setActiveFile] = useState<string>("scenario.spec.ts");
  const [fileContents, setFileContents] = useState<Record<string, string>>({});
  const [dirtyFiles, setDirtyFiles] = useState<Record<string, boolean>>({});
  const [loadingFile, setLoadingFile] = useState(false);
  const [savingSpec, setSavingSpec] = useState(false);
  const originalFilesRef = useRef(new Map<string, string>());
  const submissionKey = useMemo(() => createSubmissionKey(), [version.version_id]);

  // Mode A CLI helper state
  const [showModeAPanel, setShowModeAPanel] = useState(false);
  const [copiedModeACmd, setCopiedModeACmd] = useState(false);

  // Mode B live WSS session state
  const [activeSession, setActiveSession] = useState<UiRecorderSessionRecord | null>(null);
  const [startingModeB, setStartingModeB] = useState(false);
  const [wsConnected, setWsConnected] = useState(false);
  const [screencastFrame, setScreencastFrame] = useState<ScreencastFrameEnvelope | null>(null);
  const [railSnapshot, setRailSnapshot] = useState<RailRecorderSessionSnapshot>(() =>
    createInitialRailSnapshot(version),
  );
  const [orphanedBlockConfirm, setOrphanedBlockConfirm] = useState<string | null>(null);
  const [savingRecordedVersion, setSavingRecordedVersion] = useState(false);
  const wsRef = useRef<WebSocket | null>(null);

  // Guardian heatmap preview state
  const [heatmapArtifacts, setHeatmapArtifacts] = useState<AttemptArtifactRecord[]>([]);
  const [guardianReport, setGuardianReport] = useState<GuardianReport | null>(null);
  const [selectedHeatmapPath, setSelectedHeatmapPath] = useState<string | null>(null);

  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const isSameVersion = hydratedVersionId === version.version_id;
  const effectiveFileContents = isSameVersion ? fileContents : {};
  const effectiveDirtyFiles = isSameVersion ? dirtyFiles : {};

  const anyDirty = Object.values(effectiveDirtyFiles).some(Boolean);
  useEffect(() => {
    props.onDirtyChange?.(anyDirty);
  }, [anyDirty, props.onDirtyChange]);

  useEffect(() => {
    props.onBusyChange?.(startingModeB || savingSpec || savingRecordedVersion);
  }, [props.onBusyChange, savingRecordedVersion, savingSpec, startingModeB]);

  // Reset per-version editor state when version.version_id changes
  useEffect(() => {
    if (hydratedVersionId === version.version_id) return;
    originalFilesRef.current.clear();
    setHydratedVersionId(version.version_id);
    setActiveFile("scenario.spec.ts");
    setFileContents({});
    setDirtyFiles({});
    setSelectedWebglProfile(
      version.webgl_profile ?? version.manifest.webgl_profile ?? "swiftshader",
    );
    setRailSnapshot(createInitialRailSnapshot(version));
  }, [hydratedVersionId, version, version.version_id]);

  // Hydrate active package file (skipping binary .fms archives in text editor)
  useEffect(() => {
    if (typeof window === "undefined") return;
    if (hydratedVersionId !== version.version_id) return;
    if (activeFile.toLowerCase().endsWith(".fms")) {
      setLoadingFile(false);
      return;
    }
    if (Object.prototype.hasOwnProperty.call(fileContents, activeFile)) {
      setLoadingFile(false);
      return;
    }
    if (activeFile === "scenario.yaml") {
      originalFilesRef.current.set("scenario.yaml", version.manifest_yaml);
      setFileContents((prev) => ({ ...prev, "scenario.yaml": version.manifest_yaml }));
      setLoadingFile(false);
      return;
    }

    let cancelled = false;
    setLoadingFile(true);
    void testlabApi
      .readVersionFile(version.version_id, activeFile)
      .then((res) => {
        if (!cancelled) {
          originalFilesRef.current.set(activeFile, res.content);
          setFileContents((prev) => ({ ...prev, [activeFile]: res.content }));
        }
      })
      .catch(() => {
        if (!cancelled && activeFile === "scenario.spec.ts") {
          const fallbackSpec =
            'import { test } from "@playwright/test";\n\ntest("ui stage scenario", async ({ page }) => {\n  await page.goto("/workspace");\n});\n';
          originalFilesRef.current.set("scenario.spec.ts", fallbackSpec);
          setFileContents((prev) => ({
            ...prev,
            "scenario.spec.ts": fallbackSpec,
          }));
        }
      })
      .finally(() => {
        if (!cancelled) setLoadingFile(false);
      });

    return () => {
      cancelled = true;
    };
  }, [activeFile, fileContents, hydratedVersionId, version.manifest_yaml, version.version_id]);

  // Load GuardianSuite PNG heatmaps & guardian-report.json from latest attempt
  const latestAttemptId = useMemo(() => {
    for (const run of props.studyRuns.runs) {
      const att = run.attempts?.[run.attempts.length - 1];
      if (att?.attempt_id) return att.attempt_id;
    }
    return null;
  }, [props.studyRuns.runs]);

  useEffect(() => {
    if (typeof window === "undefined" || !latestAttemptId) {
      setHeatmapArtifacts([]);
      setGuardianReport(null);
      setSelectedHeatmapPath(null);
      return;
    }
    let cancelled = false;
    void testlabApi
      .listAttemptArtifacts(latestAttemptId)
      .then(async (arts) => {
        if (cancelled) return;
        const pngs = extractGuardianHeatmapArtifacts(arts);
        setHeatmapArtifacts(pngs);
        setSelectedHeatmapPath(pngs[0]?.relative_path ?? null);

        const reportArt = findGuardianReportArtifact(arts);
        if (reportArt) {
          const text = await testlabApi.readArtifactText(latestAttemptId, reportArt.relative_path);
          if (!cancelled) {
            setGuardianReport(JSON.parse(text) as GuardianReport);
          }
        }
      })
      .catch(() => {
        if (!cancelled) {
          setHeatmapArtifacts([]);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [latestAttemptId]);

  // Clean up WebSocket on unmount
  useEffect(() => {
    return () => {
      wsRef.current?.close();
      wsRef.current = null;
    };
  }, []);

  const hubOrigin =
    typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:4180";
  const modeACommand = buildModeACliRecordCommand(scenario.scenario_id, hubOrigin);

  const handleStartModeB = async () => {
    setErrorMessage(null);
    setStatusMessage(null);
    setStartingModeB(true);
    try {
      const { session, ws_client_path } = await testlabApi.createUiRecorderSession({
        scenario_id: scenario.scenario_id,
        base_version_id: version.version_id,
        mode: "remote_stream",
        node_id: props.selectedNodeId ?? undefined,
        environment_id: props.selectedEnvironmentId ?? undefined,
        target_commit_sha: props.targetCommitSha ?? undefined,
        webgl_profile: selectedWebglProfile,
      });
      setActiveSession(session);
      setScreencastFrame(null);

      if (typeof window !== "undefined" && typeof WebSocket !== "undefined") {
        wsRef.current?.close();
        const wsProto = window.location.protocol === "https:" ? "wss:" : "ws:";
        const ws = new WebSocket(`${wsProto}//${window.location.host}${ws_client_path}`);
        wsRef.current = ws;
        ws.onopen = () => {
          setWsConnected(true);
          ws.send(
            JSON.stringify({
              type: "recorder_command",
              command: { type: "request_snapshot" },
            }),
          );
        };
        ws.onmessage = (ev) => {
          if (typeof ev.data !== "string") return;
          try {
            const msg = JSON.parse(ev.data) as Record<string, unknown>;
            if (msg.type === "screencast_frame" && typeof msg.data === "string") {
              setScreencastFrame((prev) => nextScreencastFrameEnvelope(prev, msg.data as string));
              return;
            }
            if (
              (msg.type === "session_snapshot" ||
                msg.type === "stage_sealed" ||
                msg.type === "drift_detected") &&
              msg.snapshot &&
              typeof msg.snapshot === "object"
            ) {
              setRailSnapshot(msg.snapshot as RailRecorderSessionSnapshot);
              return;
            }
            if (msg.type === "recorder_error" && typeof msg.message === "string") {
              setErrorMessage(msg.message);
            }
          } catch {
            // Ignore malformed WS message
          }
        };
        ws.onclose = () => {
          setWsConnected(false);
        };
      }
    } catch (err) {
      setErrorMessage(
        err instanceof Error ? err.message : "Nie udało się uruchomić sesji Mode B.",
      );
    } finally {
      setStartingModeB(false);
    }
  };

  const handleSendRailCommand = (command: RailRecorderCommand) => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({ type: "recorder_command", command }));
    }
  };

  const handleSendCanvasInput = (event: RemoteCanvasInputEvent) => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({ type: "cdp_input", event }));
    }
  };

  const handleAckFrame = () => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({ type: "frame_ack" }));
    }
  };

  const handleSaveRecordedSession = async (allowDropCustomBlocks = false) => {
    if (!activeSession) return;
    setErrorMessage(null);
    setSavingRecordedVersion(true);
    try {
      const saved = await testlabApi.saveUiRecorderSessionVersion(
        activeSession.recorder_session_id,
        {
          webgl_profile: selectedWebglProfile,
          allow_drop_custom_blocks: allowDropCustomBlocks,
        },
      );
      wsRef.current?.close();
      wsRef.current = null;
      setActiveSession(null);
      setOrphanedBlockConfirm(null);
      setStatusMessage(
        `Zapisano i skompilowano nową wersję ${saved.version.version_id} (${saved.preserved_block_ids.length} zachowanych bloków custom).`,
      );
      props.onVersionCreated(saved.scenario, saved.version.version_id);
    } catch (err) {
      if (err instanceof ApiClientError && err.code === "CUSTOM_BLOCK_ORPHANED") {
        setOrphanedBlockConfirm(err.message);
      } else {
        setErrorMessage(
          err instanceof Error ? err.message : "Nie udało się zapisać nagranej wersji.",
        );
      }
    } finally {
      setSavingRecordedVersion(false);
    }
  };

  const handleCloseModeBSession = async () => {
    if (!activeSession) return;
    wsRef.current?.close();
    wsRef.current = null;
    try {
      await testlabApi.closeUiRecorderSession(activeSession.recorder_session_id);
    } catch {
      // Ignore already-closed errors
    }
    setActiveSession(null);
    setWsConnected(false);
  };

  const handleSaveManualSpecEdit = async () => {
    const nextSpec = effectiveFileContents["scenario.spec.ts"];
    if (typeof nextSpec !== "string") return;
    setErrorMessage(null);
    setStatusMessage(null);
    setSavingSpec(true);
    try {
      const extraEdited: Record<string, string> = {};
      for (const [rel, isDirty] of Object.entries(effectiveDirtyFiles)) {
        if (isDirty && rel !== "scenario.spec.ts" && rel !== "scenario.yaml") {
          const val = effectiveFileContents[rel];
          if (typeof val === "string") extraEdited[rel] = val;
        }
      }
      const payload: Omit<ScenarioDraftInput, "scenario_id"> = {
        base_version_id: version.version_id,
        title: version.manifest.title,
        goal: version.goal,
        mode: "ui",
        ui_scope: version.ui_scope ?? scenario.ui_scope ?? "interface_only",
        target: version.target,
        profile: version.profile,
        timeout_s: version.timeout_s,
        webgl_profile: selectedWebglProfile,
        ui_seed: uiSeed,
        ...(stages.length > 0 ? { ui_stages: stages } : {}),
        ui_guardian_policy: version.ui_guardian_policy ?? version.manifest.ui_guardian_policy,
        steps: version.manifest.steps,
        assertions: version.manifest.assertions,
        entrypoint_source: nextSpec,
        ...(Object.keys(extraEdited).length > 0 ? { package_files: extraEdited } : {}),
      };
      const saved = await testlabApi.createScenarioVersion(
        scenario.scenario_id,
        payload,
        submissionKey(payload),
      );
      for (const [rel, val] of Object.entries(effectiveFileContents)) {
        originalFilesRef.current.set(rel, val);
      }
      setDirtyFiles({});
      setStatusMessage(`Zapisano wersję ${saved.version.version_id}.`);
      props.onVersionCreated(saved.scenario, saved.version.version_id);
    } catch (err) {
      setErrorMessage(
        err instanceof Error ? err.message : "Nie udało się zapisać nowej wersji scenario.spec.ts.",
      );
    } finally {
      setSavingSpec(false);
    }
  };

  const activeLanguage = detectEditorLanguageForPath(activeFile);
  const isBinaryFmsFile = activeFile.toLowerCase().endsWith(".fms");
  const isActiveFileHydrated =
    isBinaryFmsFile ||
    (isSameVersion && Object.prototype.hasOwnProperty.call(fileContents, activeFile));
  const editorReadOnly =
    readOnly || activeFile === "scenario.yaml" || loadingFile || !isActiveFileHydrated;

  return (
    <div
      className="tl-definition-workspace"
      data-testid="ui-stage-studio-tab"
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 12,
        minWidth: 0,
        maxWidth: "100%",
      }}
    >
      {/* Top Studio Launcher Bar: Mode B + Mode A + WebGL Profile */}
      <section className="tl-surface-card" aria-label="Sterowanie nagrywaniem etapów UI">
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            minWidth: 0,
            maxWidth: "100%",
          }}
        >
          <div style={{ minWidth: 0, maxWidth: "100%" }}>
            <h2 style={{ margin: 0, fontSize: 15, fontWeight: 600 }}>
              UI Stage Studio · Rejestrator Etapów Control Room i Strażnik Wizualny
            </h2>
            <p style={{ margin: "4px 0 0", fontSize: 12, color: "var(--fm-text-secondary)" }}>
              Nagrywaj deterministyczne etapy <code>Ctrl + Klik</code> z automatycznym zrzutem{" "}
              <code>Stage 0 (Auto-Seed)</code>, barierami OpenAPI v2 i pięciosilnikowym{" "}
              <code>GuardianSuite</code>.
            </p>
          </div>

          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: 8,
              minWidth: 0,
              maxWidth: "100%",
            }}
          >
            <label
              htmlFor={`${controlId}-webgl-profile`}
              style={{ fontSize: 12, color: "var(--fm-text-secondary)" }}
            >
              Profil WebGL:
            </label>
            <select
              id={`${controlId}-webgl-profile`}
              className="tl-select"
              aria-label="Profil renderowania WebGL dla sesji UI"
              value={selectedWebglProfile}
              disabled={readOnly || Boolean(activeSession)}
              onChange={(e) =>
                setSelectedWebglProfile(
                  e.target.value === "nvidia_egl" ? "nvidia_egl" : "swiftshader",
                )
              }
              style={{ minWidth: 0, maxWidth: "100%" }}
              data-testid="ui-studio-webgl-select"
            >
              <option value="swiftshader">SwiftShader CPU (deterministyczny)</option>
              <option value="nvidia_egl">NVIDIA EGL GPU (wyłączna karta GPU)</option>
            </select>

            {!readOnly ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                disabled={startingModeB || Boolean(activeSession)}
                onClick={() => void handleStartModeB()}
                data-testid="ui-studio-start-mode-b-btn"
              >
                <Video size={14} aria-hidden="true" />{" "}
                {startingModeB ? "Uruchamianie Mode B…" : "Nagrywaj tutaj (Mode B)"}
              </button>
            ) : null}

            <button
              type="button"
              className="fm-button fm-button--secondary"
              aria-expanded={showModeAPanel}
              onClick={() => setShowModeAPanel((v) => !v)}
              data-testid="ui-studio-toggle-mode-a-btn"
            >
              <MonitorPlay size={14} aria-hidden="true" /> Nagrywaj lokalnie 60 FPS (Mode A)
            </button>
          </div>
        </div>

        {showModeAPanel ? (
          <div
            data-testid="ui-studio-mode-a-panel"
            style={{
              marginTop: 12,
              padding: "10px 12px",
              borderRadius: 8,
              border: "1px solid var(--fm-border-subtle)",
              background: "var(--fm-section-bg)",
              display: "flex",
              flexDirection: "column",
              gap: 8,
            }}
          >
            <div
              style={{
                display: "flex",
                flexWrap: "wrap",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
                minWidth: 0,
                maxWidth: "100%",
              }}
            >
              <span style={{ fontSize: 12, fontWeight: 600 }}>
                <Terminal size={13} style={{ verticalAlign: "-2px", marginRight: 6 }} aria-hidden="true" />
                Lokalny rejestrator 60 FPS z multiplekserem Same-Origin (zgodny z CSP{" "}
                <code>frame-ancestors &apos;self&apos;</code>):
              </span>
              <button
                type="button"
                className="fm-button fm-button--secondary"
                onClick={() => {
                  void navigator.clipboard?.writeText(modeACommand).then(() => {
                    setCopiedModeACmd(true);
                    setTimeout(() => setCopiedModeACmd(false), 1800);
                  });
                }}
              >
                {copiedModeACmd ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
                <span>{copiedModeACmd ? "Skopiowano" : "Kopiuj polecenie"}</span>
              </button>
            </div>
            <code
              style={{
                padding: "8px 10px",
                borderRadius: 6,
                background: "var(--fm-field-bg)",
                fontFamily: "var(--fm-font-mono)",
                fontSize: 12,
                overflowX: "auto",
              }}
            >
              {modeACommand}
            </code>
          </div>
        ) : null}

        {statusMessage ? (
          <div className="tl-alert tl-alert--info" role="status" style={{ marginTop: 10 }}>
            {statusMessage}
          </div>
        ) : null}
        {errorMessage ? (
          <div className="tl-alert tl-alert--danger" role="alert" style={{ marginTop: 10 }}>
            {errorMessage}
          </div>
        ) : null}
      </section>

      {/* Active Mode B Live Remote Canvas + 320px StageRecorderRail */}
      {activeSession ? (
        <section
          aria-label="Aktywna sesja nagrywania Mode B"
          data-testid="ui-studio-mode-b-workspace"
          style={{ display: "flex", flexDirection: "column", gap: 10 }}
        >
          <div
            className="tl-surface-card"
            style={{
              marginBottom: 0,
              padding: "10px 14px",
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 10,
            }}
          >
            <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8, fontSize: 12 }}>
              <strong>Sesja Mode B:</strong>
              <code className="tl-pill tl-pill--mono">{activeSession.recorder_session_id}</code>
              <span className="tl-pill tl-pill--mono">węzeł: {activeSession.node_id}</span>
              <span className="tl-pill tl-pill--mono">WebGL: {activeSession.webgl_profile}</span>
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              <button
                type="button"
                className="fm-button fm-button--primary"
                disabled={savingRecordedVersion || railSnapshot.stages.length === 0}
                onClick={() => void handleSaveRecordedSession(false)}
                data-testid="mode-b-save-version-btn"
              >
                <Save size={14} aria-hidden="true" />{" "}
                {savingRecordedVersion ? "Kompilowanie wersji…" : "Skompiluj i zapisz wersję"}
              </button>
              <button
                type="button"
                className="fm-button fm-button--secondary"
                disabled={savingRecordedVersion}
                onClick={() => void handleCloseModeBSession()}
                data-testid="mode-b-close-session-btn"
              >
                <XCircle size={14} aria-hidden="true" /> Zakończ sesję
              </button>
            </div>
          </div>

          <div style={{ display: "flex", flexWrap: "wrap", gap: 12, alignItems: "flex-start" }}>
            <RemoteRecorderCanvas
              frameBase64Jpeg={screencastFrame?.data ?? null}
              frameSeq={screencastFrame?.seq}
              connected={wsConnected}
              remoteWidth={1440}
              remoteHeight={900}
              onSendInput={handleSendCanvasInput}
              onAckFrame={handleAckFrame}
            />
            <StageRecorderRail
              snapshot={railSnapshot}
              onCommand={handleSendRailCommand}
              disabled={!wsConnected}
              widthPx={320}
            />
          </div>
        </section>
      ) : null}

      {/* Authored ui_seed + Ordered ui_stages[] Summary */}
      <section className="tl-surface-card" aria-label="Zadeklarowane etapy ui_stages">
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            marginBottom: 10,
            minWidth: 0,
            maxWidth: "100%",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0, maxWidth: "100%" }}>
            <Layers size={15} aria-hidden="true" style={{ flexShrink: 0 }} />
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Zadeklarowane etapy UI ({stages.length}) oraz Stage 0 (Auto-Seed)
            </h3>
          </div>
          <div style={{ display: "flex", flexWrap: "wrap", gap: 6, minWidth: 0, maxWidth: "100%" }}>
            <span className="tl-pill tl-pill--mono">
              Stage 0:{" "}
              {uiSeed
                ? uiSeed.kind === "fms_archive"
                  ? `fms_archive (${uiSeed.archive_path})`
                  : uiSeed.kind === "python_script"
                    ? `python_script (${uiSeed.script_path})`
                    : "empty_workspace"
                : "brak (ręczny spec Playwright)"}
            </span>
            <span className="tl-pill tl-pill--mono">
              WebGL: {version.webgl_profile ?? version.manifest.webgl_profile ?? "swiftshader"}
            </span>
          </div>
        </div>

        {stages.length === 0 ? (
          <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)" }}>
            Ta wersja używa bezpośredniego skryptu Playwright <code>scenario.spec.ts</code>. Użyj{" "}
            <strong>Nagrywaj tutaj (Mode B)</strong> lub <strong>Mode A</strong>, aby nagrać
            strukturalne etapy <code>ui_stages[]</code>.
          </p>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {stages.map((st, idx) => (
              <div
                key={st.stage_id}
                data-testid={`studio-stage-row-${st.stage_id}`}
                style={{
                  padding: "8px 12px",
                  borderRadius: 8,
                  border: "1px solid var(--fm-border-subtle)",
                  background: "var(--fm-section-bg)",
                  display: "flex",
                  flexWrap: "wrap",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  minWidth: 0,
                  maxWidth: "100%",
                }}
              >
                <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8, minWidth: 0, maxWidth: "100%" }}>
                  <code className="tl-pill tl-pill--mono">
                    #{idx + 1} · {st.stage_id}
                  </code>
                  <strong style={{ fontSize: 13 }}>{st.title}</strong>
                </div>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 6, minWidth: 0, maxWidth: "100%" }}>
                  <span className="tl-pill tl-pill--mono">
                    akcje tła: {st.setup_actions.length}
                  </span>
                  <span className="tl-pill tl-pill--mono">pieczęć: {st.seal_action.kind}</span>
                  <span className="tl-pill tl-pill--mono">bariery: {st.barriers.length}</span>
                  <span className="tl-pill tl-pill--mono">
                    <ShieldCheck size={11} aria-hidden="true" /> Guardian: {st.guardian_checkpoint}
                  </span>
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* TypeScript CodeMirror 6 Editor (scenario.spec.ts + fixtures) */}
      <section className="tl-surface-card" aria-label="Edytor TypeScript scenario.spec.ts">
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            marginBottom: 10,
            minWidth: 0,
            maxWidth: "100%",
          }}
        >
          <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 6, minWidth: 0, maxWidth: "100%" }}>
            <FileCode2 size={15} aria-hidden="true" style={{ flexShrink: 0 }} />
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Pakiet testu UI (TypeScript · bez dopełnień Pythona <code>fm.*</code>)
            </h3>
          </div>
          {!readOnly && anyDirty ? (
            <button
              type="button"
              className="fm-button fm-button--primary"
              disabled={savingSpec}
              onClick={() => void handleSaveManualSpecEdit()}
              data-testid="definition-save-new-version-btn"
            >
              <Save size={14} aria-hidden="true" />{" "}
              {savingSpec ? "Zapisywanie…" : "Zapisz nową wersję"}
            </button>
          ) : null}
        </div>

        <div
          role="tablist"
          aria-label="Pliki pakietu scenariusza UI"
          style={{ display: "flex", flexWrap: "wrap", gap: 6, marginBottom: 10, minWidth: 0, maxWidth: "100%" }}
        >
          {packageFiles.map((file) => (
            <button
              key={file}
              type="button"
              role="tab"
              aria-selected={activeFile === file}
              className={`fm-button ${
                activeFile === file ? "fm-button--primary" : "fm-button--secondary"
              }`}
              onClick={() => setActiveFile(file)}
              data-testid={`ui-studio-file-tab-${file}`}
            >
              {file}
              {effectiveDirtyFiles[file] ? " *" : ""}
            </button>
          ))}
        </div>

        {isBinaryFmsFile ? (
          <div
            className="tl-alert tl-alert--info"
            role="status"
            data-testid="ui-studio-binary-fms-notice"
          >
            Plik <code>{activeFile}</code> jest binarnym archiwum sesji Fullmaga (
            <code>base64:</code>, limit 64 MiB) odtwarzanym przed <code>Stage 1</code> przez{" "}
            <code>POST /v2/sessions/current/persistence/imports</code>.
          </div>
        ) : (
          <FullmagCodeEditor
            language={activeLanguage}
            fileLabel={activeFile}
            ariaLabel={`Edytor pliku ${activeFile}`}
            readOnly={editorReadOnly}
            statusBadge={effectiveDirtyFiles[activeFile] ? "zmodyfikowano" : null}
            minHeight={360}
            maxHeight={620}
            value={effectiveFileContents[activeFile] ?? ""}
            onChange={(nextVal) => {
              if (editorReadOnly || savingSpec) return;
              setStatusMessage(null);
              setFileContents((prev) => ({ ...prev, [activeFile]: nextVal }));
              const isDirty = originalFilesRef.current.get(activeFile) !== nextVal;
              setDirtyFiles((prev) => ({ ...prev, [activeFile]: isDirty }));
            }}
            testId="ui-studio-code-editor"
          />
        )}
      </section>

      {/* GuardianSuite Defect Heatmap PNG Preview */}
      <section className="tl-surface-card" aria-label="Podgląd mapy ciepła GuardianSuite">
        <div
          style={{
            display: "flex",
            flexWrap: "wrap",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            marginBottom: 10,
            minWidth: 0,
            maxWidth: "100%",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0, maxWidth: "100%" }}>
            <ImageIcon size={15} aria-hidden="true" style={{ flexShrink: 0 }} />
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Strażnik Jakości Wizualnej (GuardianSuite · Mapy ciepła PNG)
            </h3>
          </div>
          {guardianReport ? (
            <span
              className={
                formatVisualHygieneBadge(
                  guardianReport.visual_hygiene ?? guardianReport.status,
                ).pillClass
              }
            >
              {
                formatVisualHygieneBadge(
                  guardianReport.visual_hygiene ?? guardianReport.status,
                ).label
              }{" "}
              ({guardianReport.findings.length})
            </span>
          ) : null}
        </div>

        {heatmapArtifacts.length === 0 || !latestAttemptId ? (
          <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)" }}>
            Brak zapisanych map ciepła defektów PNG w ostatnim przebiegu (w przypadku werdyktu{" "}
            <code>clean</code> strażnik nie duplikuje zrzutów ekranu na dysku).
          </p>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
              {heatmapArtifacts.map((art) => (
                <button
                  key={art.relative_path}
                  type="button"
                  className={`fm-button ${
                    selectedHeatmapPath === art.relative_path
                      ? "fm-button--primary"
                      : "fm-button--secondary"
                  }`}
                  onClick={() => setSelectedHeatmapPath(art.relative_path)}
                >
                  {art.relative_path.split("/").pop()}
                </button>
              ))}
            </div>
            {selectedHeatmapPath ? (
              <div
                style={{
                  borderRadius: 8,
                  border: "1px solid var(--fm-border-subtle)",
                  overflow: "hidden",
                  background: "var(--fm-section-bg)",
                }}
              >
                <img
                  src={testlabApi.artifactDownloadUrl(latestAttemptId, selectedHeatmapPath)}
                  alt={`Mapa ciepła GuardianSuite: ${selectedHeatmapPath}`}
                  style={{ maxWidth: "100%", height: "auto", display: "block" }}
                />
              </div>
            ) : null}
          </div>
        )}
      </section>

      <ConfirmDialog
        open={orphanedBlockConfirm !== null}
        title="Usunąć etap z ręcznym kodem custom?"
        message={`Usunięty etap zawiera niepusty blok // @testlab-custom-start (${orphanedBlockConfirm ?? ""}). Czy chcesz trwale odrzucić ten blok i skompilować nową wersję?`}
        confirmLabel="Odrzuć blok i zapisz"
        cancelLabel="Anuluj"
        destructive
        onCancel={() => setOrphanedBlockConfirm(null)}
        onConfirm={() => void handleSaveRecordedSession(true)}
      />
    </div>
  );
}
