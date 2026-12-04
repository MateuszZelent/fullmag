import {
  Check,
  Copy,
  FileCode2,
  FilePlus2,
  FolderGit2,
  Play,
} from "lucide-react";
import { useState } from "react";

import type {
  ScenarioAssertion,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";

export interface ScenarioCardProps {
  readonly scenario: ScenarioDetailRecord;
  readonly selectedVersionId: string | null;
  readonly onSelectVersion: (versionId: string) => void;
  readonly onEditAsNewVersion: () => void;
  readonly onEnqueueRun: (versionId: string) => void;
  readonly onOpenYamlTab: () => void;
  readonly queueing: boolean;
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
              <span className="tl-pill">{scenario.status === "draft" ? "Szkic" : scenario.status}</span>
            </div>

            <h2 className="tl-surface-card__title" style={{ marginTop: 8 }}>
              {version.manifest.title}
            </h2>
            <p className="tl-surface-card__subtitle">{version.goal}</p>
          </div>

          <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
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
              className="fm-button fm-button--primary"
              style={{ paddingInline: 14 }}
              disabled={props.queueing}
              onClick={() => props.onEnqueueRun(version.version_id)}
              data-testid="card-enqueue-run-btn"
            >
              <Play size={14} aria-hidden="true" />
              <span>{props.queueing ? "Kolejkowanie…" : "Dodaj do kolejki (RUN)"}</span>
            </button>
          </div>
        </div>

        {/* Version switcher & Git layout */}
        <div className="tl-form-grid" style={{ marginTop: 8 }}>
          <div className="tl-fact-tile">
            <span className="tl-fact-tile__label">Wersja scenariusza</span>
            <select
              className="tl-select tl-input--mono"
              style={{ marginTop: 4, height: 28, fontSize: 12 }}
              aria-label="Wybierz wersję scenariusza"
              value={version.version_id}
              onChange={(e) => props.onSelectVersion(e.target.value)}
            >
              {scenario.versions.map((v) => (
                <option key={v.version_id} value={v.version_id}>
                  {v.version_id} ({v.qualification_status})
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
