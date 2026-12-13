import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  CheckCircle2,
  Eye,
  Layers,
  MousePointerClick,
  Plus,
  RotateCcw,
  ShieldAlert,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useState } from "react";

import type {
  GuardianCheckpointKind,
  GuardianReport,
  SemanticTargetLocator,
  StageBarrierSpec,
  UiActionSpec,
  UiRecorderBackgroundTracking,
  UiRecorderSealModifier,
  UiSeedSpec,
  UiStageSpec,
  VisualHygieneVerdict,
} from "@testlab/contracts";

export interface RailModelDriftAlert {
  readonly baselineSceneRevision: number;
  readonly observedSceneRevision: number;
  readonly hasActiveCheckpoint: boolean;
  readonly detectedAtIso: string;
}

export interface RailRecorderSessionSnapshot {
  readonly protocolVersion: "fullmagvalid/recorder-wire-v1";
  readonly status: "dirty_prep" | "recording" | "saving" | "closed" | "failed";
  readonly sealModifier: UiRecorderSealModifier;
  readonly backgroundTracking: UiRecorderBackgroundTracking;
  readonly autoSeedCaptured: boolean;
  readonly uiSeed: UiSeedSpec | null;
  readonly stages: readonly UiStageSpec[];
  readonly pendingSetupActions: readonly UiActionSpec[];
  readonly unresolvedExplorationDrift: boolean;
  readonly driftAlert: RailModelDriftAlert | null;
  readonly latestGuardianReports: Readonly<Record<string, GuardianReport>>;
  readonly generatedFixturePaths: readonly string[];
}

export type RailRecorderCommand =
  | {
      readonly type: "set_seal_modifier";
      readonly sealModifier: UiRecorderSealModifier;
    }
  | {
      readonly type: "set_background_tracking";
      readonly mode: UiRecorderBackgroundTracking;
    }
  | {
      readonly type: "seal_pending_stage_now";
      readonly title?: string;
      readonly barriers?: readonly StageBarrierSpec[];
      readonly guardianCheckpoint?: GuardianCheckpointKind;
    }
  | {
      readonly type: "rename_stage";
      readonly stageId: string;
      readonly title: string;
    }
  | {
      readonly type: "delete_stage";
      readonly stageId: string;
    }
  | {
      readonly type: "reorder_stages";
      readonly orderedStageIds: readonly string[];
    }
  | {
      readonly type: "clear_pending_setup_actions";
    }
  | {
      readonly type: "adopt_exploration_drift";
    }
  | {
      readonly type: "revert_exploration_drift";
    }
  | {
      readonly type: "request_snapshot";
    };

export interface StageRecorderRailProps {
  readonly snapshot: RailRecorderSessionSnapshot;
  readonly onCommand: (command: RailRecorderCommand) => void;
  readonly disabled?: boolean;
  readonly widthPx?: number;
}

function formatUiSeedBadgeLabel(seed: UiSeedSpec | null): string {
  if (!seed) return "Oczekuje na pierwszy gest pieczęci";
  switch (seed.kind) {
    case "empty_workspace":
      return "Pusty obszar roboczy (auto_seed.workspace.json)";
    case "python_script":
      return `Skrypt Python (${seed.script_path})`;
    case "fms_archive":
      return `Archiwum sesji .fms (${seed.archive_path})`;
  }
}

function locatorUsesCssFallback(locator: SemanticTargetLocator | undefined): boolean {
  return locator?.strategy === "css_fallback";
}

function stageUsesCssFallback(stage: UiStageSpec): boolean {
  if ("target" in stage.seal_action && locatorUsesCssFallback(stage.seal_action.target)) {
    return true;
  }
  for (const act of stage.setup_actions) {
    if ("target" in act && locatorUsesCssFallback(act.target)) {
      return true;
    }
  }
  return false;
}

function formatLocatorShort(locator: SemanticTargetLocator | undefined): string {
  if (!locator) return "brak celu";
  switch (locator.strategy) {
    case "action_id":
      return `action:${locator.action_id}`;
    case "command_id":
      return `cmd:${locator.command_id}`;
    case "scene_node":
      return `węzeł:${locator.label ?? locator.node_id ?? "obiekt"}`;
    case "scoped_testid":
      return `testid:${locator.testid}`;
    case "aria_role":
      return `rola:${locator.role}${locator.name ? `(${locator.name})` : ""}`;
    case "form_label":
      return `pole:${locator.label}`;
    case "css_fallback":
      return `css_fallback:${locator.selector}`;
  }
}

function describeUiActionPolish(action: UiActionSpec): string {
  switch (action.kind) {
    case "click":
      return `Klik (${formatLocatorShort(action.target)})`;
    case "double_click":
      return `Podwójny klik (${formatLocatorShort(action.target)})`;
    case "hover":
      return `Najazd kursorem (${formatLocatorShort(action.target)})`;
    case "press_key":
      return `Klawisz ${action.key}${action.target ? ` (${formatLocatorShort(action.target)})` : ""}`;
    case "inspector_apply":
      return `Zatwierdzenie Inspectora (${formatLocatorShort(action.target)})`;
    case "numeric_commit":
      return `Wartość liczbowa ${action.value} (${formatLocatorShort(action.target)})`;
    case "numeric_draft_typing":
      return `Szkic liczbowy ${action.partial} (${formatLocatorShort(action.target)})`;
    case "fill_text":
      return `Wpis tekstu „${action.value.slice(0, 24)}” (${formatLocatorShort(action.target)})`;
    case "select_option":
      return `Wybór opcji ${action.option_label ?? action.option_value ?? ""} (${formatLocatorShort(action.target)})`;
    case "toggle_switch":
      return `Przełącznik (${formatLocatorShort(action.target)})`;
    case "codemirror_set":
    case "codemirror_set_doc":
      return `Edycja skryptu CodeMirror (${action.slot ?? "script-editor"}, ${action.text.length} zn.)`;
    case "codemirror_replace_range":
      return `Zakres CodeMirror [${action.from}..${action.to}]`;
    case "viewport3d_pick":
      return `Wybór 3D UV (${action.uv[0].toFixed(2)}, ${action.uv[1].toFixed(2)})`;
    case "viewport3d_orbit":
      return "Obrót kamery 3D";
    case "file_upload":
      return `Załączenie pliku ${action.fixture_path}`;
    case "noop_seal":
      return "Ręczne zamknięcie etapu z szyny";
  }
}

export function formatVisualHygieneBadge(verdict: VisualHygieneVerdict | undefined): {
  readonly label: string;
  readonly pillClass: string;
} {
  switch (verdict) {
    case "clean":
      return { label: "Czysty", pillClass: "tl-pill tl-pill--ok" };
    case "warning":
      return { label: "Ostrzeżenie wizualne", pillClass: "tl-pill tl-pill--warn" };
    case "failed":
      return { label: "Błąd wizualny", pillClass: "tl-pill tl-pill--danger" };
    default:
      return { label: "Brak skanu", pillClass: "tl-pill" };
  }
}

/**
 * Shared 320 px Stage Recorder Rail used by Mode B inside the Portal and Mode A shell (Spec §3.1–3.2).
 */
export function StageRecorderRail(props: StageRecorderRailProps) {
  const { snapshot, onCommand, disabled = false, widthPx = 320 } = props;
  const [editingStageId, setEditingStageId] = useState<string | null>(null);
  const [editingTitle, setEditingTitle] = useState("");
  const sealGestureLabel = snapshot.sealModifier === "alt" ? "Alt + Klik" : "Ctrl + Klik";
  const hasDrift = snapshot.unresolvedExplorationDrift || snapshot.driftAlert !== null;

  const moveStage = (index: number, delta: -1 | 1) => {
    const targetIdx = index + delta;
    if (targetIdx < 0 || targetIdx >= snapshot.stages.length) return;
    const ids = snapshot.stages.map((s) => s.stage_id);
    const current = ids[index]!;
    ids[index] = ids[targetIdx]!;
    ids[targetIdx] = current;
    onCommand({ type: "reorder_stages", orderedStageIds: ids });
  };

  const commitRename = (stageId: string) => {
    const trimmed = editingTitle.trim();
    if (trimmed) {
      onCommand({ type: "rename_stage", stageId, title: trimmed });
    }
    setEditingStageId(null);
  };

  return (
    <aside
      className="tl-surface-card"
      data-testid="stage-recorder-rail"
      aria-label="Szyna rejestratora etapów UI"
      style={{
        width: widthPx,
        minWidth: Math.min(widthPx, 280),
        maxWidth: "100%",
        marginBottom: 0,
        display: "flex",
        flexDirection: "column",
        gap: 10,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <Layers size={15} aria-hidden="true" />
          <strong style={{ fontSize: 13 }}>Rejestrator Etapów UI</strong>
        </div>
        <span className="tl-pill tl-pill--mono">{snapshot.stages.length} etap.</span>
      </div>

      {/* Stage 0 Auto-Seed status banner */}
      {!snapshot.autoSeedCaptured ? (
        <div
          className="tl-alert tl-alert--info"
          role="status"
          data-testid="stage0-dirty-prep-banner"
          style={{ fontSize: 12, lineHeight: 1.45 }}
        >
          <strong>Stage 0 (Auto-Seed) · Przygotowanie sceny (na brudno)</strong>
          <div style={{ marginTop: 4 }}>
            Skonfiguruj Control Room, a następnie użyj <strong>{sealGestureLabel}</strong> na
            pierwszej akcji testowej, aby zapisać Stan 0 i utworzyć Etap 1.
          </div>
        </div>
      ) : (
        <div
          style={{
            padding: "8px 10px",
            borderRadius: 8,
            border: "1px solid var(--fm-border-subtle)",
            background: "var(--fm-section-bg)",
            fontSize: 12,
          }}
          data-testid="stage0-captured-badge"
        >
          <div style={{ display: "flex", alignItems: "center", gap: 6, fontWeight: 600 }}>
            <CheckCircle2 size={13} aria-hidden="true" />
            <span>Stage 0 (Auto-Seed) zapisany</span>
          </div>
          <div
            style={{
              marginTop: 4,
              fontFamily: "var(--fm-font-mono)",
              fontSize: 11,
              color: "var(--fm-text-secondary)",
            }}
          >
            {formatUiSeedBadgeLabel(snapshot.uiSeed)}
          </div>
        </div>
      )}

      {/* Seal Modifier Switch: [Ctrl+Klik | Alt+Klik] */}
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 6,
          padding: "8px 10px",
          borderRadius: 8,
          border: "1px solid var(--fm-border-subtle)",
          background: "var(--fm-section-bg)",
        }}
      >
        <span style={{ fontSize: 11, color: "var(--fm-text-secondary)", fontWeight: 600 }}>
          Pieczęć etapu (skrót Ctrl+Shift+M):
        </span>
        <div
          role="group"
          aria-label="Wybór klawisza pieczętowania etapu"
          style={{ display: "flex", gap: 6, flexWrap: "wrap" }}
        >
          <button
            type="button"
            className={`fm-button ${
              snapshot.sealModifier === "ctrl" ? "fm-button--primary" : "fm-button--secondary"
            }`}
            aria-pressed={snapshot.sealModifier === "ctrl"}
            disabled={disabled}
            data-testid="rail-seal-ctrl-btn"
            onClick={() => onCommand({ type: "set_seal_modifier", sealModifier: "ctrl" })}
          >
            <MousePointerClick size={13} aria-hidden="true" /> Ctrl+Klik
          </button>
          <button
            type="button"
            className={`fm-button ${
              snapshot.sealModifier === "alt" ? "fm-button--primary" : "fm-button--secondary"
            }`}
            aria-pressed={snapshot.sealModifier === "alt"}
            disabled={disabled}
            data-testid="rail-seal-alt-btn"
            onClick={() => onCommand({ type: "set_seal_modifier", sealModifier: "alt" })}
          >
            <MousePointerClick size={13} aria-hidden="true" /> Alt+Klik
          </button>
        </div>
      </div>

      {/* Background Tracking Switch: [Tło: Śledź | Eksploracja (ignoruj)] */}
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 6,
          padding: "8px 10px",
          borderRadius: 8,
          border: "1px solid var(--fm-border-subtle)",
          background: "var(--fm-section-bg)",
        }}
      >
        <span style={{ fontSize: 11, color: "var(--fm-text-secondary)", fontWeight: 600 }}>
          Rejestracja akcji przygotowawczych:
        </span>
        <div
          role="group"
          aria-label="Tryb śledzenia akcji w tle"
          style={{ display: "flex", gap: 6, flexWrap: "wrap" }}
        >
          <button
            type="button"
            className={`fm-button ${
              snapshot.backgroundTracking === "track"
                ? "fm-button--primary"
                : "fm-button--secondary"
            }`}
            aria-pressed={snapshot.backgroundTracking === "track"}
            disabled={disabled}
            data-testid="rail-bg-track-btn"
            onClick={() => onCommand({ type: "set_background_tracking", mode: "track" })}
          >
            Tło: Śledź
          </button>
          <button
            type="button"
            className={`fm-button ${
              snapshot.backgroundTracking === "ignore_explore"
                ? "fm-button--primary"
                : "fm-button--secondary"
            }`}
            aria-pressed={snapshot.backgroundTracking === "ignore_explore"}
            disabled={disabled}
            data-testid="rail-bg-explore-btn"
            onClick={() => onCommand({ type: "set_background_tracking", mode: "ignore_explore" })}
          >
            <Eye size={13} aria-hidden="true" /> Eksploracja (ignoruj)
          </button>
        </div>
      </div>

      {/* ModelDriftGuard Alert Banner */}
      {hasDrift ? (
        <div
          className="tl-alert tl-alert--warn"
          role="alert"
          data-testid="rail-model-drift-alert"
          style={{ display: "flex", flexDirection: "column", gap: 8, fontSize: 12 }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 6, fontWeight: 600 }}>
            <ShieldAlert size={14} aria-hidden="true" />
            <span>ModelDriftGuard: wykryto zmianę modelu podczas eksploracji</span>
          </div>
          {snapshot.driftAlert ? (
            <span style={{ fontFamily: "var(--fm-font-mono)", fontSize: 11 }}>
              scene_revision: {snapshot.driftAlert.baselineSceneRevision} →{" "}
              {snapshot.driftAlert.observedSceneRevision}
            </span>
          ) : null}
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <button
              type="button"
              className="fm-button fm-button--primary"
              disabled={disabled}
              data-testid="rail-adopt-drift-btn"
              onClick={() => onCommand({ type: "adopt_exploration_drift" })}
            >
              Dołącz tę zmianę do akcji tła
            </button>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              disabled={disabled}
              data-testid="rail-revert-drift-btn"
              onClick={() => onCommand({ type: "revert_exploration_drift" })}
            >
              <RotateCcw size={13} aria-hidden="true" /> Cofnij zmianę w sesji
            </button>
          </div>
        </div>
      ) : null}

      {/* Pending setup_actions buffer & [+ Zamknij etap teraz] */}
      <div
        style={{
          padding: "8px 10px",
          borderRadius: 8,
          border: "1px solid var(--fm-border-subtle)",
          background: "var(--fm-section-bg)",
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span style={{ fontSize: 12, fontWeight: 600 }}>
            Akcje przygotowawcze ({snapshot.pendingSetupActions.length})
          </span>
          {snapshot.pendingSetupActions.length > 0 ? (
            <button
              type="button"
              className="fm-button fm-button--ghost"
              disabled={disabled}
              aria-label="Wyczyść bufor akcji przygotowawczych"
              onClick={() => onCommand({ type: "clear_pending_setup_actions" })}
            >
              Wyczyść
            </button>
          ) : null}
        </div>
        {snapshot.pendingSetupActions.length > 0 ? (
          <ul
            style={{
              margin: 0,
              paddingLeft: 16,
              fontSize: 11,
              color: "var(--fm-text-secondary)",
              maxHeight: 96,
              overflowY: "auto",
            }}
          >
            {snapshot.pendingSetupActions.map((act, idx) => (
              <li key={idx}>{describeUiActionPolish(act)}</li>
            ))}
          </ul>
        ) : (
          <span style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
            Brak oczekujących akcji przed kolejną pieczęcią.
          </span>
        )}
        <button
          type="button"
          className="fm-button fm-button--secondary"
          disabled={disabled || hasDrift}
          data-testid="rail-seal-stage-now-btn"
          onClick={() => onCommand({ type: "seal_pending_stage_now" })}
        >
          <Plus size={14} aria-hidden="true" /> + Zamknij etap teraz
        </button>
      </div>

      {/* Ordered Stage List */}
      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 8,
          maxHeight: 420,
          overflowY: "auto",
        }}
        role="list"
        aria-label="Nagrane etapy testu UI"
      >
        {snapshot.stages.length === 0 ? (
          <div
            style={{
              padding: "12px 10px",
              fontSize: 12,
              color: "var(--fm-text-muted)",
              textAlign: "center",
              border: "1px dashed var(--fm-border-subtle)",
              borderRadius: 8,
            }}
          >
            Brak zapisanych etapów. Wykonaj {sealGestureLabel} na kontrolce w Control Room.
          </div>
        ) : (
          snapshot.stages.map((stage, idx) => {
            const report = snapshot.latestGuardianReports[stage.stage_id];
            const hygiene = formatVisualHygieneBadge(report?.visual_hygiene ?? report?.status);
            const hasCssFallback = stageUsesCssFallback(stage);
            const isEditing = editingStageId === stage.stage_id;

            return (
              <div
                key={stage.stage_id}
                role="listitem"
                data-testid={`rail-stage-item-${stage.stage_id}`}
                style={{
                  padding: "8px 10px",
                  borderRadius: 8,
                  border: hasCssFallback
                    ? "1px solid var(--fm-warning)"
                    : "1px solid var(--fm-border-subtle)",
                  background: "var(--fm-raised-bg)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 6,
                  }}
                >
                  <code className="tl-pill tl-pill--mono">
                    #{idx + 1} · {stage.stage_id}
                  </code>
                  <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                    <button
                      type="button"
                      className="fm-button fm-button--ghost"
                      aria-label={`Przesuń etap ${stage.stage_id} w górę`}
                      title="Przesuń etap w górę"
                      disabled={disabled || idx === 0}
                      onClick={() => moveStage(idx, -1)}
                    >
                      <ArrowUp size={13} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      className="fm-button fm-button--ghost"
                      aria-label={`Przesuń etap ${stage.stage_id} w dół`}
                      title="Przesuń etap w dół"
                      disabled={disabled || idx === snapshot.stages.length - 1}
                      onClick={() => moveStage(idx, 1)}
                    >
                      <ArrowDown size={13} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      className="fm-button fm-button--ghost"
                      aria-label={`Usuń etap ${stage.stage_id}`}
                      title="Usuń etap"
                      disabled={disabled}
                      onClick={() => onCommand({ type: "delete_stage", stageId: stage.stage_id })}
                    >
                      <Trash2 size={13} aria-hidden="true" />
                    </button>
                  </div>
                </div>

                {isEditing ? (
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      type="text"
                      className="tl-input"
                      aria-label={`Tytuł etapu ${stage.stage_id}`}
                      value={editingTitle}
                      onChange={(e) => setEditingTitle(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") commitRename(stage.stage_id);
                        if (e.key === "Escape") setEditingStageId(null);
                      }}
                    />
                    <button
                      type="button"
                      className="fm-button fm-button--primary"
                      onClick={() => commitRename(stage.stage_id)}
                    >
                      Zapisz
                    </button>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ justifyContent: "flex-start", textAlign: "left", fontWeight: 600 }}
                    aria-label={`Zmień tytuł etapu ${stage.title}`}
                    disabled={disabled}
                    onClick={() => {
                      setEditingStageId(stage.stage_id);
                      setEditingTitle(stage.title);
                    }}
                  >
                    {stage.title}
                  </button>
                )}

                <div style={{ fontSize: 11, color: "var(--fm-text-secondary)" }}>
                  Pieczęć: {describeUiActionPolish(stage.seal_action)} · Akcje tła:{" "}
                  {stage.setup_actions.length} · Bariery: {stage.barriers.length}
                </div>

                <div style={{ display: "flex", flexWrap: "wrap", gap: 4, alignItems: "center" }}>
                  <span className="tl-pill tl-pill--mono">
                    <ShieldCheck size={11} aria-hidden="true" /> Guardian:{" "}
                    {stage.guardian_checkpoint}
                  </span>
                  {report ? (
                    <span className={hygiene.pillClass} data-testid={`rail-hygiene-${stage.stage_id}`}>
                      {hygiene.label}
                      {report.findings.length > 0 ? ` (${report.findings.length})` : ""}
                    </span>
                  ) : null}
                  {hasCssFallback ? (
                    <span className="tl-pill tl-pill--warn">
                      <AlertTriangle size={11} aria-hidden="true" /> css_fallback — dodaj testid/rolę
                    </span>
                  ) : null}
                </div>
              </div>
            );
          })
        )}
      </div>
    </aside>
  );
}
