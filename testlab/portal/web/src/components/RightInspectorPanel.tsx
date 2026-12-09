import {
  Activity,
  Check,
  ChevronRight,
  Copy,
  Cpu,
  FileCode2,
  GitBranch,
  MonitorPlay,
} from "lucide-react";
import { useState } from "react";

import type {
  EnvironmentRecord,
  LabRunRecord,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import type { RightSectionId } from "./SideRail";

export interface RightInspectorPanelProps {
  readonly activeTab: RightSectionId;
  readonly scenario: ScenarioDetailRecord | null;
  readonly selectedVersionId: string | null;
  readonly selectedRun: LabRunRecord | null;
  readonly runVersion?: ScenarioVersionRecord | null;
  readonly environments: readonly EnvironmentRecord[];
  readonly onSelectVersion: (versionId: string) => void;
}

export function RightInspectorPanel(props: RightInspectorPanelProps) {
  const [copiedId, setCopiedId] = useState(false);

  const focusRun = props.selectedRun;
  // When inspecting a run, resolve requirements & contract from exact run.version_id, never another scenario.
  const version: ScenarioVersionRecord | null = focusRun
    ? (props.runVersion && props.runVersion.version_id === focusRun.version_id
        ? props.runVersion
        : (props.scenario?.versions.find((v) => v.version_id === focusRun.version_id) ?? null))
    : props.scenario
      ? (props.scenario.versions.find((v) => v.version_id === props.selectedVersionId) ??
        props.scenario.latest_version)
      : null;

  const domain =
    (props.selectedRun?.mode ?? props.scenario?.mode) === "solver_headless"
      ? "physics"
      : "geometry";

  const copyId = async (value: string) => {
    try {
      await navigator.clipboard.writeText(value);
      setCopiedId(true);
      setTimeout(() => setCopiedId(false), 1500);
    } catch {
      // Ignore clipboard failures.
    }
  };

  if (!props.scenario && !props.selectedRun) {
    return (
      <div className="fm-inspector fm-inspector--empty" data-domain="geometry">
        <div className="fm-inspector__header">
          <div className="fm-inspector__path-bar">
            <span style={{ fontSize: 12, color: "var(--fm-text-muted)" }}>
              FullMagValid / Szczegóły
            </span>
          </div>
          <div className="tl-inspector-identity">
            <span className="tl-inspector-icon" aria-hidden="true">
              <FileCode2 size={16} />
            </span>
            <div>
              <strong style={{ fontSize: 13 }}>Brak zaznaczonego obiektu</strong>
              <div style={{ fontSize: 11, color: "var(--fm-text-muted)" }}>
                Wybierz scenariusz lub uruchomienie, aby zobaczyć wersję, wymagania i kontrakt.
              </div>
            </div>
          </div>
        </div>
      </div>
    );
  }

  const focusAttempt = focusRun?.attempts[focusRun.attempts.length - 1] ?? null;
  const focusEnv = props.environments.find(
    (e) => e.environment_id === (focusRun?.environment_id ?? ""),
  );

  const entityId = focusRun ? focusRun.lab_run_id : (version?.version_id ?? props.scenario!.scenario_id);
  const entityTitle = focusRun ? `Uruchomienie ${focusRun.scenario_id}` : props.scenario!.title;
  const entityStatus = focusRun ? focusRun.status : (props.scenario!.status === "draft" ? "Szkic" : props.scenario!.status);

  return (
    <div
      className="fm-inspector"
      data-slot="inspector-root"
      data-domain={domain}
      data-testid="right-inspector-panel"
    >
      {/* Slots 1–3: Sticky Control Room Inspector Header */}
      <div className="fm-inspector__header">
        <div className="fm-inspector__path-bar">
          <nav className="fm-inspector__breadcrumbs" aria-label="Ścieżka inspektora">
            <ol className="fm-inspector__breadcrumb-list">
              <li className="fm-inspector__breadcrumb-item">FullMagValid</li>
              <li className="fm-inspector__breadcrumb-separator" aria-hidden="true">
                <ChevronRight size={12} />
              </li>
              <li className="fm-inspector__breadcrumb-item">
                {focusRun
                  ? "Uruchomienia"
                  : props.scenario?.mode === "solver_headless"
                    ? "Solvery bez UI"
                    : "UI i solvery"}
              </li>
              <li className="fm-inspector__breadcrumb-separator" aria-hidden="true">
                <ChevronRight size={12} />
              </li>
              <li className="fm-inspector__breadcrumb-item" style={{ fontFamily: "var(--fm-font-mono)" }}>
                {entityId}
              </li>
            </ol>
          </nav>

          <button
            type="button"
            className="fm-button fm-button--ghost"
            style={{ minWidth: 26, minHeight: 26, padding: 0 }}
            title="Kopiuj identyfikator"
            aria-label="Kopiuj identyfikator"
            onClick={() => copyId(entityId)}
          >
            {copiedId ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
          </button>
        </div>

        <div className="tl-inspector-identity">
          <span className="tl-inspector-icon" aria-hidden="true">
            {domain === "physics" ? <Cpu size={17} /> : <MonitorPlay size={17} />}
          </span>
          <div style={{ minWidth: 0, flex: 1 }}>
            <div
              style={{
                fontSize: 13,
                fontWeight: 600,
                color: "var(--fm-text-primary)",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {entityTitle}
            </div>
            <div style={{ display: "flex", alignItems: "center", gap: 6, marginTop: 2 }}>
              <span
                style={{
                  fontFamily: "var(--fm-font-mono)",
                  fontSize: 11,
                  color: "var(--fm-text-muted)",
                }}
              >
                {entityId}
              </span>
              <span className="tl-pill">{entityStatus}</span>
            </div>
          </div>
        </div>

        {/* Slot 3: Key Facts (max 4 tiles, exact Control Room Inspector rule) */}
        <div className="tl-inspector-facts">
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Tryb</span>
            <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
              {focusRun?.mode ?? props.scenario?.mode}
            </span>
          </div>
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Zakres / Wersja</span>
            <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
              {focusRun
                ? focusRun.version_id.split("@")[1] ?? "v1"
                : (version?.ui_scope ?? `v${version?.version_number ?? 1}`)}
            </span>
          </div>
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Profil</span>
            <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
              {focusRun?.requested_profile ?? version?.profile ?? "—"}
            </span>
          </div>
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">
              {focusRun ? "Środowisko" : "Limit czasu"}
            </span>
            <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
              {focusRun ? focusRun.environment_id : `${version?.timeout_s ?? 0} s`}
            </span>
          </div>
        </div>
      </div>

      {/* Scrollable Inspector Sections */}
      <div className="tl-inspector-body">
        {props.activeTab === "details" ? (
          <>
            {focusRun ? (
              <details className="tl-inspector-section" open>
                <summary>
                  <span>Wykonanie i środowisko</span>
                  <span className="tl-pill tl-pill--mono">{focusRun.status}</span>
                </summary>
                <dl className="tl-inspector-section__content" style={{ margin: 0 }}>
                  <div className="tl-kv-row">
                    <dt>lab_run_id</dt>
                    <dd>{focusRun.lab_run_id}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>attempt_id</dt>
                    <dd>{focusAttempt?.attempt_id ?? "—"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Przypięta wersja</dt>
                    <dd>{focusRun.version_id}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Środowisko</dt>
                    <dd>{focusEnv?.name ?? focusRun.environment_id}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Żądana rewizja</dt>
                    <dd>
                      {focusRun.requested_ref ?? focusRun.target_checkout ?? "—"}
                      {focusRun.requested_commit_sha ? ` (${focusRun.requested_commit_sha.slice(0, 8)})` : ""}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Wykonany SHA</dt>
                    <dd>
                      {focusRun.executed_commit_sha
                        ? focusRun.executed_commit_sha.slice(0, 12)
                        : focusRun.target_commit
                          ? focusRun.target_commit.slice(0, 12)
                          : "oczekuje"}
                      {focusRun.commit_mismatch ? " (MISMATCH!)" : ""}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Tor CPU/GPU</dt>
                    <dd>{focusRun.resolved_lane ?? focusRun.requested_lane ?? "—"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Proweniencja</dt>
                    <dd>{focusRun.provenance_completeness ?? "legacy"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Wersja badanego SW</dt>
                    <dd>{focusAttempt?.target_software_version ?? "oczekuje na wykonawcę"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>target_execution_id</dt>
                    <dd>{focusAttempt?.target_execution_id ?? "nieprzypisane"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Generacja dzierżawy</dt>
                    <dd>{focusAttempt?.lease_generation ?? 0}</dd>
                  </div>
                </dl>
              </details>
            ) : null}

            {version ? (
              <details className="tl-inspector-section" open>
                <summary>
                  <span>Wymagania scenariusza</span>
                  <span className="tl-pill tl-pill--mono">v{version.version_number}</span>
                </summary>
                <dl className="tl-inspector-section__content" style={{ margin: 0 }}>
                  <div className="tl-kv-row">
                    <dt>target</dt>
                    <dd>{version.target}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>profile</dt>
                    <dd>{version.profile}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>entrypoint</dt>
                    <dd>{version.entrypoint}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Poziom / Obszar</dt>
                    <dd>
                      {version.test_level} · {version.product_area}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Poziom dowodu</dt>
                    <dd>{version.evidence_tier}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Adapter / Tor</dt>
                    <dd>
                      {version.execution_adapter}
                      {version.requested_lane ? ` · ${version.requested_lane}` : ""}
                    </dd>
                  </div>
                  {version.watch_paths && version.watch_paths.length > 0 ? (
                    <div className="tl-kv-row">
                      <dt>Śledzone ścieżki</dt>
                      <dd>{version.watch_paths.join(", ")}</dd>
                    </div>
                  ) : null}
                  <div className="tl-kv-row">
                    <dt>Kroki / Asercje</dt>
                    <dd>
                      {version.manifest.steps.length} / {version.manifest.assertions.length}
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Wymagane zasoby</dt>
                    <dd>
                      {version.mode === "solver_headless"
                        ? "solver_compute"
                        : version.ui_scope === "interface_and_solver"
                          ? "browser_session + solver_compute"
                          : "browser_session"}
                    </dd>
                  </div>
                </dl>
              </details>
            ) : null}
          </>
        ) : props.activeTab === "versions" && props.scenario ? (
          <details className="tl-inspector-section" open>
            <summary>
              <span>
                <GitBranch size={12} style={{ verticalAlign: "-1px", marginRight: 5 }} aria-hidden="true" />
                Historia wersji ({props.scenario.versions.length})
              </span>
            </summary>
            <div className="tl-inspector-section__content">
              {props.scenario.versions.map((v) => (
                <button
                  key={v.version_id}
                  type="button"
                  className="tl-nav-card"
                  data-selected={v.version_id === version?.version_id ? "true" : "false"}
                  onClick={() => props.onSelectVersion(v.version_id)}
                >
                  <div className="tl-nav-card__top">
                    <span className="tl-nav-card__title" style={{ fontFamily: "var(--fm-font-mono)" }}>
                      {v.version_id}
                    </span>
                    <span className="tl-pill">{v.qualification_status}</span>
                  </div>
                  <span className="tl-nav-card__id">sha256: {v.package_sha256.slice(0, 20)}…</span>
                  <span className="tl-nav-card__id">
                    {v.created_by} · {new Date(v.created_at).toLocaleString("pl-PL")}
                  </span>
                </button>
              ))}
            </div>
          </details>
        ) : props.activeTab === "contract" && version ? (
          <details className="tl-inspector-section" open>
            <summary>
              <span>Kontrakt repozytorium testlab/v1</span>
            </summary>
            <dl className="tl-inspector-section__content" style={{ margin: 0 }}>
              <div className="tl-kv-row">
                <dt>schema_version</dt>
                <dd>{version.schema_version}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Manifest</dt>
                <dd>{version.layout.manifest_path}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Kod testu</dt>
                <dd>{version.layout.entrypoint_path}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Fixtures</dt>
                <dd>{version.layout.fixtures_dir}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>Usługa runnera</dt>
                <dd>{version.layout.runner_service}</dd>
              </div>
              <div className="tl-kv-row">
                <dt>SHA-256 pakietu</dt>
                <dd>{version.package_sha256}</dd>
              </div>
            </dl>
          </details>
        ) : (
          <details className="tl-inspector-section" open>
            <summary>
              <span>
                <Activity size={12} style={{ verticalAlign: "-1px", marginRight: 5 }} aria-hidden="true" />
                Gotowość telemetrii CPU/GPU i wzorców
              </span>
            </summary>
            <div className="tl-inspector-section__content">
              <p style={{ margin: 0, lineHeight: 1.45 }}>
                Model SQLite przechowuje powiązanie <code>version_id</code> → <code>attempt_id</code> →{" "}
                <code>target_execution_id</code>, <code>reference_artifacts</code>,{" "}
                <code>attempt_evidence</code> oraz <code>attempt_telemetry_summary</code> (CPU, RAM, GPU, VRAM i <code>telemetry.jsonl</code>).
              </p>
              {focusAttempt?.telemetry ? (
                <dl style={{ margin: 0 }}>
                  <div className="tl-kv-row">
                    <dt>Profil telemetrii</dt>
                    <dd>{focusAttempt.telemetry.telemetry_profile_version}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>Kompletność</dt>
                    <dd>{focusAttempt.telemetry.telemetry_complete ? "kompletna" : "niekompletna"}</dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>CPU czas / szczyt</dt>
                    <dd>
                      {focusAttempt.telemetry.cpu_time_s ?? "—"} s /{" "}
                      {focusAttempt.telemetry.cpu_peak_pct ?? "—"}%
                    </dd>
                  </div>
                  <div className="tl-kv-row">
                    <dt>RAM szczyt</dt>
                    <dd>{focusAttempt.telemetry.ram_peak_bytes ?? "—"} B</dd>
                  </div>
                  {focusAttempt.telemetry.gpu_device_id ||
                  focusAttempt.telemetry.missing_required_metrics.length > 0 ? (
                    <>
                      <div className="tl-kv-row">
                        <dt>GPU / VRAM</dt>
                        <dd>
                          {focusAttempt.telemetry.gpu_avg_util_pct !== null
                            ? `${focusAttempt.telemetry.gpu_avg_util_pct}% / ${focusAttempt.telemetry.vram_peak_bytes ?? "—"} B`
                            : "brak odczytu"}
                        </dd>
                      </div>
                      {focusAttempt.telemetry.missing_required_metrics.length > 0 ? (
                        <div className="tl-kv-row">
                          <dt>Brakujące metryki</dt>
                          <dd>{focusAttempt.telemetry.missing_required_metrics.join(", ")}</dd>
                        </div>
                      ) : null}
                    </>
                  ) : null}
                </dl>
              ) : (
                <p style={{ margin: 0, color: "var(--fm-text-muted)" }}>
                  Wybierz zakończone uruchomienie solvera, aby wyświetlić próbki CPU/RAM/GPU i link do <code>telemetry.jsonl</code>.
                </p>
              )}
            </div>
          </details>
        )}
      </div>
    </div>
  );
}
