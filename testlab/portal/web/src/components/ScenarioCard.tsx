import {
  Check,
  CheckCircle2,
  Copy,
  FileCode2,
  FileDiff,
  FilePlus2,
  FolderGit2,
  Play,
  RotateCcw,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useEffect, useState } from "react";

import type {
  EnvironmentRecord,
  ProvisionerCheckoutInfo,
  ScenarioAssertion,
  ScenarioDetailRecord,
  ScenarioVersionDiffRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";

export interface ScenarioCardProps {
  readonly scenario: ScenarioDetailRecord;
  readonly selectedVersionId: string | null;
  readonly onSelectVersion: (versionId: string) => void;
  readonly onEditAsNewVersion: () => void;
  readonly onEnqueueRun: (versionId: string) => void;
  readonly onVerifyVersion?: (versionId: string) => void;
  readonly onActivateVersion?: (versionId: string, criteriaApproved: boolean) => void;
  readonly onRollbackVersion?: () => void;
  readonly onDeleteScenario?: (scenarioId: string) => void;
  readonly onOpenYamlTab: () => void;
  readonly queueing: boolean;
  readonly environments?: readonly EnvironmentRecord[];
  readonly selectedEnvironmentId?: string;
  readonly onSelectEnvironment?: (envId: string) => void;
  readonly checkouts?: readonly ProvisionerCheckoutInfo[];
  readonly selectedCheckout?: string;
  readonly onSelectCheckout?: (checkoutId: string) => void;
  readonly provisionMode?: "reuse_or_build" | "rebuild";
  readonly onSelectProvisionMode?: (mode: "reuse_or_build" | "rebuild") => void;
}

function qualificationLabel(status: ScenarioVersionRecord["qualification_status"]): string {
  switch (status) {
    case "qualified":
      return "Zakwalifikowana";
    case "pending_verification":
      return "Do weryfikacji";
    case "rejected":
      return "Odrzucona";
    default:
      return "Szkic";
  }
}

function summarizeAssertion(a: ScenarioAssertion): string {
  switch (a.kind) {
    case "ui.visible":
      return `${"test_id" in a.locator ? `test_id=${a.locator.test_id}` : `role=${a.locator.role}`} → widoczny: ${String(a.expected)}`;
    case "ui.text":
      return `${"test_id" in a.locator ? `test_id=${a.locator.test_id}` : `role=${a.locator.role}`} → tekst: "${a.expected}"`;
    case "ui.value":
      return `${"test_id" in a.locator ? `test_id=${a.locator.test_id}` : `role=${a.locator.role}`} → wartość: ${String(a.expected)}`;
    case "solver.completed":
      return `Wymagane potwierdzenie wykonania solvera${a.expected_profile ? ` (${a.expected_profile})` : ""}`;
    case "numeric.close":
      return `${a.actual.artifact}:${a.actual.field} vs ${a.reference.field} [${a.unit}] (atol=${a.atol}, rtol=${a.rtol})`;
  }
}

export function ScenarioCard(props: ScenarioCardProps) {
  const { scenario } = props;
  const version: ScenarioVersionRecord =
    scenario.versions.find((v) => v.version_id === props.selectedVersionId) ??
    scenario.latest_version;
  const [copiedYaml, setCopiedYaml] = useState(false);
  const [showDiff, setShowDiff] = useState(false);
  const [diff, setDiff] = useState<ScenarioVersionDiffRecord | null>(null);
  const [criteriaApproved, setCriteriaApproved] = useState(false);

  useEffect(() => {
    setDiff(null);
    setCriteriaApproved(false);
    if (!showDiff) return;
    let cancelled = false;
    void testlabApi
      .getVersionDiff(version.version_id)
      .then((res) => {
        if (!cancelled) setDiff(res);
      })
      .catch(() => {
        if (!cancelled) setDiff(null);
      });
    return () => {
      cancelled = true;
    };
  }, [showDiff, version.version_id]);

  const isActiveVersion = scenario.active_version_id === version.version_id;
  const hasExecutablePackage = (version.package_files ?? []).includes(version.entrypoint);
  const canRollback =
    scenario.active_version_id !== null &&
    scenario.versions.some(
      (v) =>
        v.version_id !== scenario.active_version_id && v.qualification_status === "qualified",
    );

  const handleCopyYaml = async () => {
    try {
      await navigator.clipboard.writeText(version.manifest_yaml);
      setCopiedYaml(true);
      setTimeout(() => setCopiedYaml(false), 1800);
    } catch {
      // Clipboard API may be unavailable in non-secure contexts.
    }
  };

  return (
    <div data-testid="scenario-card" data-scenario-id={scenario.scenario_id}>
      <div className="tl-surface-card">
        <div className="tl-surface-card__header">
          <div style={{ minWidth: 0 }}>
            <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
              <span
                className={`tl-pill ${
                  scenario.mode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"
                }`}
              >
                {scenario.mode === "solver_headless" ? "Solvery bez UI" : "UI i solvery przez UI"}
              </span>
              {version.ui_scope ? (
                <span className="tl-pill tl-pill--mono">{version.ui_scope}</span>
              ) : null}
              <span className="tl-pill tl-pill--mono" data-testid="scenario-card-version">
                {version.version_id}
              </span>
              <span
                className={`tl-pill ${
                  version.qualification_status === "qualified"
                    ? "tl-pill--ok"
                    : version.qualification_status === "rejected"
                      ? "tl-pill--danger"
                      : version.qualification_status === "pending_verification"
                        ? "tl-pill--warn"
                        : ""
                }`}
                data-testid="scenario-qualification-badge"
              >
                {qualificationLabel(version.qualification_status)}
              </span>
              {isActiveVersion ? (
                <span className="tl-pill tl-pill--ok" data-testid="scenario-active-badge">
                  Aktywna
                </span>
              ) : null}
            </div>

            <h2 className="tl-surface-card__title" style={{ marginTop: 8 }}>
              {version.manifest.title}
            </h2>
            <p className="tl-surface-card__subtitle">{version.goal}</p>
          </div>

          <div className="tl-card-toolbar">
            <div className="tl-card-target-row">
              {props.environments && props.onSelectEnvironment ? (
                <select
                  className="tl-select"
                  aria-label="Wybierz środowisko uruchomienia"
                  data-testid="card-env-select"
                  title={
                    props.environments.find((e) => e.environment_id === props.selectedEnvironmentId)
                      ?.name ?? "Środowisko uruchomienia"
                  }
                  value={props.selectedEnvironmentId ?? ""}
                  onChange={(e) => props.onSelectEnvironment?.(e.target.value)}
                >
                  {props.environments
                    .filter((e) => e.supported_modes.includes(scenario.mode))
                    .map((e) => (
                      <option key={e.environment_id} value={e.environment_id}>
                        {e.name}
                      </option>
                    ))}
                </select>
              ) : null}
              {props.environments?.find((e) => e.environment_id === props.selectedEnvironmentId)
                ?.capabilities.includes("fullmag-checkout-provision") &&
              props.onSelectCheckout ? (
                <>
                  <select
                    className="tl-select tl-input--mono"
                    aria-label="Wybierz checkout Fullmag"
                    data-testid="card-checkout-select"
                    title={
                      props.checkouts?.find((c) => c.checkout_id === props.selectedCheckout)
                        ?.label ?? "Checkout Fullmag"
                    }
                    value={props.selectedCheckout || "master"}
                    onChange={(e) => props.onSelectCheckout?.(e.target.value)}
                  >
                    {(props.checkouts && props.checkouts.length > 0
                      ? props.checkouts
                      : [{ checkout_id: "master", label: "master", running: false, healthy: false }]
                    ).map((c) => (
                      <option key={c.checkout_id} value={c.checkout_id}>
                        {c.checkout_id} {c.healthy ? "(online)" : "(zbuduje)"}
                      </option>
                    ))}
                  </select>
                  {props.onSelectProvisionMode ? (
                    <select
                      className="tl-select"
                      style={{ flex: "0 1 165px", minWidth: 145 }}
                      aria-label="Tryb przygotowania kontenera Fullmag"
                      value={props.provisionMode ?? "reuse_or_build"}
                      onChange={(e) =>
                        props.onSelectProvisionMode?.(
                          e.target.value as "reuse_or_build" | "rebuild",
                        )
                      }
                    >
                      <option value="reuse_or_build">Użyj lub zbuduj</option>
                      <option value="rebuild">Zawsze uruchom up</option>
                    </select>
                  ) : null}
                </>
              ) : null}
            </div>

            <div className="tl-card-actions-row">
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ paddingInline: 14 }}
                disabled={props.queueing}
                onClick={() => props.onEnqueueRun(version.version_id)}
                data-testid="card-enqueue-run-btn"
              >
                <Play size={14} aria-hidden="true" />
                <span>{props.queueing ? "Kolejkowanie…" : "Uruchom pipeline (RUN)"}</span>
              </button>
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ paddingInline: 12 }}
                onClick={props.onEditAsNewVersion}
                data-testid="card-new-version-btn"
              >
                <FilePlus2 size={14} aria-hidden="true" />
                <span>Nowa wersja</span>
              </button>
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ paddingInline: 10, fontSize: 12 }}
                onClick={() => setShowDiff((prev) => !prev)}
                data-testid="card-toggle-diff-btn"
              >
                <FileDiff size={13} aria-hidden="true" />
                <span>{showDiff ? "Ukryj Diff" : "Diff wersji"}</span>
              </button>

              {props.onVerifyVersion && hasExecutablePackage ? (
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ paddingInline: 10, fontSize: 12 }}
                  disabled={props.queueing}
                  onClick={() => props.onVerifyVersion?.(version.version_id)}
                  data-testid="card-verify-version-btn"
                >
                  <ShieldCheck size={13} aria-hidden="true" />
                  <span>Kwalifikuj (3×)</span>
                </button>
              ) : null}

              {props.onActivateVersion &&
              version.qualification_status === "qualified" &&
              !isActiveVersion ? (
                <button
                  type="button"
                  className="fm-button fm-button--primary"
                  style={{ paddingInline: 12, fontSize: 12 }}
                  disabled={props.queueing}
                  onClick={() => props.onActivateVersion?.(version.version_id, criteriaApproved)}
                  data-testid="card-activate-version-btn"
                >
                  <CheckCircle2 size={13} aria-hidden="true" />
                  <span>Aktywuj wersję</span>
                </button>
              ) : null}

              {props.onRollbackVersion && canRollback ? (
                <button
                  type="button"
                  className="fm-button fm-button--ghost"
                  style={{ paddingInline: 10, fontSize: 12 }}
                  disabled={props.queueing}
                  onClick={() => props.onRollbackVersion?.()}
                  data-testid="card-rollback-version-btn"
                >
                  <RotateCcw size={13} aria-hidden="true" />
                  <span>Cofnij</span>
                </button>
              ) : null}

              {props.onDeleteScenario ? (
                <button
                  type="button"
                  className="fm-button fm-button--ghost"
                  style={{
                    marginLeft: "auto",
                    paddingInline: 10,
                    color: "var(--fm-danger-text, #ef4444)",
                  }}
                  disabled={props.queueing}
                  title="Usuń scenariusz i jego historię uruchomień"
                  data-testid="card-delete-scenario-btn"
                  onClick={() => {
                    if (
                      window.confirm(
                        `Usunąć scenariusz '${scenario.scenario_id}' wraz z jego wersjami i uruchomieniami?`,
                      )
                    ) {
                      props.onDeleteScenario?.(scenario.scenario_id);
                    }
                  }}
                >
                  <Trash2 size={14} aria-hidden="true" />
                  <span>Usuń</span>
                </button>
              ) : null}
            </div>
          </div>
        </div>

        {/* Version switcher & Git layout */}
        <div className="tl-card-meta-grid">
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Wersja scenariusza</span>
            <select
              className="tl-select tl-input--mono"
              style={{ marginTop: 4, height: 28, fontSize: 12 }}
              aria-label="Wybierz wersję scenariusza"
              title={version.version_id}
              value={version.version_id}
              onChange={(e) => props.onSelectVersion(e.target.value)}
            >
              {scenario.versions.map((v) => (
                <option key={v.version_id} value={v.version_id}>
                  {v.version_id} ({v.qualification_status}
                  {scenario.active_version_id === v.version_id ? " · AKTYWNA" : ""})
                </option>
              ))}
            </select>
          </div>

          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Autor i skrót pakietu SHA-256</span>
            <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
              {version.created_by} · {version.package_sha256.slice(0, 16)}…
            </span>
          </div>

          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">
              <FolderGit2 size={11} style={{ verticalAlign: "-1px", marginRight: 4 }} aria-hidden="true" />
              Katalog testu (Git · testlab/v1)
            </span>
            <span
              className="tl-fact-tile__value"
              style={{ fontFamily: "var(--fm-font-mono)" }}
              title={`${version.layout.manifest_path} + ${version.layout.entrypoint_path}`}
            >
              {version.layout.directory}
            </span>
          </div>

          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Plik wykonawczy i wykonawca</span>
            <span className="tl-fact-tile__value" style={{ fontFamily: "var(--fm-font-mono)" }}>
              {version.entrypoint} · {version.layout.runner_service}
            </span>
          </div>
        </div>
      </div>

      {showDiff && diff ? (
        <div className="tl-surface-card" data-testid="version-diff-panel">
          <div className="tl-surface-card__header" style={{ marginBottom: 8 }}>
            <div>
              <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                Przegląd różnic: <code>{diff.base_version_id ?? "brak wersji bazowej"}</code> →{" "}
                <code>{diff.target_version_id}</code>
              </h3>
            </div>
            {diff.criteria_changed ? (
              <span className="tl-pill tl-pill--warn">Zmiana kryteriów / tolerancji</span>
            ) : (
              <span className="tl-pill tl-pill--ok">Kryteria bez zmian</span>
            )}
          </div>

          {diff.criteria_changed ? (
            <label
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                fontSize: 12,
                marginBottom: 10,
                padding: "8px 10px",
                borderRadius: 8,
                background: "var(--fm-bg-subtle)",
              }}
            >
              <input
                type="checkbox"
                checked={criteriaApproved}
                onChange={(e) => setCriteriaApproved(e.target.checked)}
                data-testid="diff-criteria-approve-checkbox"
              />
              <span>Zatwierdzam przegląd merytoryczny zmian kryteriów / wzorca przed aktywacją.</span>
            </label>
          ) : null}

          <pre className="tl-code-block" style={{ maxHeight: 240, overflowY: "auto" }}>
            {diff.yaml_diff
              .map((l) => `${l.type === "add" ? "+" : l.type === "remove" ? "-" : " "} ${l.line}`)
              .join("\n")}
          </pre>
        </div>
      ) : null}

      {/* Ordered Steps */}
      <div className="tl-surface-card">
        <h3 style={{ margin: "0 0 10px", fontSize: 14, fontWeight: 600 }}>
          Kroki procedury ({version.manifest.steps.length})
        </h3>
        <table className="tl-table">
          <thead>
            <tr>
              <th style={{ width: 96 }}>step_id</th>
              <th>Działanie</th>
            </tr>
          </thead>
          <tbody>
            {version.manifest.steps.map((step) => (
              <tr key={step.step_id}>
                <td style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
                  {step.step_id}
                </td>
                <td>{step.action}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {/* Expected Results / Assertions */}
      <div className="tl-surface-card">
        <h3 style={{ margin: "0 0 10px", fontSize: 14, fontWeight: 600 }}>
          Oczekiwane wyniki / Asercje ({version.manifest.assertions.length})
        </h3>
        <table className="tl-table">
          <thead>
            <tr>
              <th style={{ width: 90 }}>assertion_id</th>
              <th style={{ width: 80 }}>step_id</th>
              <th style={{ width: 150 }}>Rodzaj</th>
              <th>Kryterium</th>
            </tr>
          </thead>
          <tbody>
            {version.manifest.assertions.map((assertion) => (
              <tr key={assertion.assertion_id}>
                <td style={{ fontFamily: "var(--fm-font-mono)", fontWeight: 600 }}>
                  {assertion.assertion_id}
                </td>
                <td style={{ fontFamily: "var(--fm-font-mono)" }}>{assertion.step_id}</td>
                <td>
                  <span className="tl-pill tl-pill--mono">{assertion.kind}</span>
                </td>
                <td>{summarizeAssertion(assertion)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>

      {/* Quick manifest preview footer */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <FileCode2 size={15} aria-hidden="true" />
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Manifest <code>{version.layout.manifest_path}</code>
            </h3>
          </div>
          <div style={{ display: "flex", gap: 8 }}>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ paddingInline: 10 }}
              onClick={handleCopyYaml}
            >
              {copiedYaml ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
              <span>{copiedYaml ? "Skopiowano" : "Kopiuj YAML"}</span>
            </button>
            <button
              type="button"
              className="fm-button fm-button--ghost"
              style={{ paddingInline: 10 }}
              onClick={props.onOpenYamlTab}
            >
              Pełny podgląd YAML
            </button>
          </div>
        </div>
        <pre className="tl-code-block">{version.manifest_yaml}</pre>
      </div>
    </div>
  );
}
