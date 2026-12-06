import {
  CalendarClock,
  Cpu,
  ListChecks,
  MonitorPlay,
  Plus,
  Search,
  Server,
  Workflow,
} from "lucide-react";

import type {
  EnvironmentRecord,
  LabRunRecord,
  ScenarioMode,
  ScenarioRecord,
  UiScope,
} from "@testlab/contracts";
import type { LeftSectionId } from "./SideRail";

export interface LeftNavigationPanelProps {
  readonly activeSection: LeftSectionId;
  readonly scenarios: readonly ScenarioRecord[];
  readonly selectedScenarioId: string | null;
  readonly runs: readonly LabRunRecord[];
  readonly selectedRunId: string | null;
  readonly environments: readonly EnvironmentRecord[];
  readonly filterText: string;
  readonly onFilterChange: (value: string) => void;
  readonly onSelectScenario: (scenarioId: string) => void;
  readonly onSelectRun: (runId: string) => void;
  readonly onNewDraft: (mode: ScenarioMode, uiScope?: UiScope) => void;
}

function scopeLabel(scope: UiScope | null): string {
  if (scope === "interface_and_solver") return "UI + Solver";
  if (scope === "interface_only") return "Samo UI";
  return "Bez UI";
}

function statusLabel(status: string): string {
  switch (status) {
    case "draft":
      return "Szkic";
    case "pending_verification":
      return "Do weryfikacji";
    case "active":
      return "Aktywny";
    case "queued":
      return "W kolejce";
    case "running":
      return "W trakcie";
    case "reconciling":
      return "Uzgadnianie";
    case "completed":
      return "Zakończony";
    case "cancelled":
      return "Anulowany";
    default:
      return status;
  }
}

export function LeftNavigationPanel(props: LeftNavigationPanelProps) {
  const isCatalogSection =
    props.activeSection === "solver_headless" || props.activeSection === "ui";

  const sectionMeta: Record<LeftSectionId, { title: string; subtitle: string }> = {
    solver_headless: {
      title: "Solvery bez UI",
      subtitle: "Katalog scenariuszy uruchamianych bez przeglądarki przez adapter (scenario.py).",
    },
    ui: {
      title: "UI i solvery przez UI",
      subtitle: "Katalog scenariuszy Playwright (scenario.spec.ts): samo UI lub UI z solverem.",
    },
    suites: {
      title: "Zestawy i pipeline’y",
      subtitle: "Łączenie scenariuszy obu trybów w smoke, regresję i etapy zależne z bramkowaniem.",
    },
    runs: {
      title: "Uruchomienia",
      subtitle: "Pipeline etapów na żywo (SSE), podgląd Playwright i trwała historia w SQLite.",
    },
    schedules: {
      title: "Harmonogramy",
      subtitle: "Cykliczne wyzwalanie zestawów i pipeline’ów z ochroną przed duplikatami.",
    },
    environments: {
      title: "Środowiska",
      subtitle: "Zarejestrowane cele, checkouty Fullmag (Docker DEV) i wykonawcy.",
    },
  };

  const meta = sectionMeta[props.activeSection];
  const query = props.filterText.trim().toLowerCase();

  const filteredScenarios = props.scenarios.filter((s) => {
    if (isCatalogSection && s.mode !== props.activeSection) return false;
    if (!query) return true;
    return (
      s.scenario_id.toLowerCase().includes(query) ||
      s.title.toLowerCase().includes(query) ||
      s.goal.toLowerCase().includes(query)
    );
  });

  const filteredRuns = props.runs.filter((run) => {
    if (!query) return true;
    return (
      run.lab_run_id.toLowerCase().includes(query) ||
      run.scenario_id.toLowerCase().includes(query) ||
      run.version_id.toLowerCase().includes(query)
    );
  });

  return (
    <div className="fm-explorer" data-testid="left-navigation-panel" data-section={props.activeSection}>
      <div className="tl-nav-header">
        <div className="tl-nav-header__title">
          {props.activeSection === "solver_headless" ? (
            <Cpu size={16} aria-hidden="true" style={{ color: "var(--fm-hue-physics)" }} />
          ) : props.activeSection === "ui" ? (
            <MonitorPlay size={16} aria-hidden="true" style={{ color: "var(--fm-hue-geometry)" }} />
          ) : props.activeSection === "runs" ? (
            <ListChecks size={16} aria-hidden="true" />
          ) : props.activeSection === "environments" ? (
            <Server size={16} aria-hidden="true" />
          ) : props.activeSection === "schedules" ? (
            <CalendarClock size={16} aria-hidden="true" />
          ) : (
            <Workflow size={16} aria-hidden="true" />
          )}
          <span>{meta.title}</span>
        </div>

        {isCatalogSection ? (
          <button
            type="button"
            className="fm-button fm-button--secondary"
            style={{ paddingInline: 8, minHeight: 26, fontSize: 11 }}
            data-testid="left-panel-new-draft"
            onClick={() =>
              props.onNewDraft(
                props.activeSection as ScenarioMode,
                props.activeSection === "ui" ? "interface_only" : undefined,
              )
            }
          >
            <Plus size={12} aria-hidden="true" />
            <span>Szkic</span>
          </button>
        ) : null}
      </div>

      <p className="tl-nav-header__sub">{meta.subtitle}</p>

      {isCatalogSection || props.activeSection === "runs" ? (
        <div className="fm-explorer-filter">
          <Search size={13} className="fm-explorer-filter__search-icon" aria-hidden="true" />
          <input
            type="search"
            aria-label="Filtruj listę"
            placeholder={
              isCatalogSection ? "Filtruj scenariusze…" : "Filtruj uruchomienia…"
            }
            value={props.filterText}
            onChange={(e) => props.onFilterChange(e.target.value)}
          />
        </div>
      ) : null}

      <div className="tl-nav-list">
        {isCatalogSection ? (
          filteredScenarios.length === 0 ? (
            <div className="tl-surface-card" style={{ padding: 12 }}>
              <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)" }}>
                Brak zapisanych scenariuszy w trybie <strong>{meta.title}</strong>.
              </p>
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ marginTop: 10, width: "100%", paddingInline: 10 }}
                onClick={() =>
                  props.onNewDraft(
                    props.activeSection as ScenarioMode,
                    props.activeSection === "ui" ? "interface_only" : undefined,
                  )
                }
              >
                <Plus size={13} aria-hidden="true" />
                <span>Utwórz pierwszy szkic</span>
              </button>
            </div>
          ) : (
            filteredScenarios.map((scenario) => (
              <button
                key={scenario.scenario_id}
                type="button"
                className="tl-nav-card"
                data-selected={props.selectedScenarioId === scenario.scenario_id ? "true" : "false"}
                data-testid={`scenario-item-${scenario.scenario_id}`}
                onClick={() => props.onSelectScenario(scenario.scenario_id)}
              >
                <div className="tl-nav-card__top">
                  <span className="tl-nav-card__title">{scenario.title}</span>
                  <span className="tl-pill tl-pill--mono">v{scenario.latest_version_number}</span>
                </div>
                <span className="tl-nav-card__id">{scenario.scenario_id}</span>
                <div className="tl-nav-card__meta">
                  <span
                    className={`tl-pill ${
                      scenario.mode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"
                    }`}
                  >
                    {scopeLabel(scenario.ui_scope)}
                  </span>
                  <span className="tl-pill">{statusLabel(scenario.status)}</span>
                </div>
              </button>
            ))
          )
        ) : props.activeSection === "runs" ? (
          filteredRuns.length === 0 ? (
            <p style={{ padding: 10, margin: 0, fontSize: 12, color: "var(--fm-text-muted)" }}>
              Brak uruchomień w kolejce. Otwórz scenariusz i kliknij „Uruchom”.
            </p>
          ) : (
            filteredRuns.map((run) => (
              <button
                key={run.lab_run_id}
                type="button"
                className="tl-nav-card"
                data-selected={props.selectedRunId === run.lab_run_id ? "true" : "false"}
                onClick={() => props.onSelectRun(run.lab_run_id)}
              >
                <div className="tl-nav-card__top">
                  <span className="tl-nav-card__title">{run.scenario_id}</span>
                  <span className="tl-pill tl-pill--mono">{run.version_id.split("@")[1] ?? "v1"}</span>
                </div>
                <span className="tl-nav-card__id">{run.lab_run_id}</span>
                <div className="tl-nav-card__meta">
                  <span
                    className={`tl-pill ${
                      run.mode === "solver_headless" ? "tl-pill--solver" : "tl-pill--ui"
                    }`}
                  >
                    {run.mode === "solver_headless" ? "Solver" : scopeLabel(run.ui_scope)}
                  </span>
                  <span
                    className={`tl-pill ${
                      run.status === "completed"
                        ? "tl-pill--ok"
                        : run.status === "queued"
                          ? "tl-pill--warn"
                          : ""
                    }`}
                  >
                    {statusLabel(run.status)}
                  </span>
                </div>
              </button>
            ))
          )
        ) : props.activeSection === "environments" ? (
          props.environments.map((env) => (
            <div key={env.environment_id} className="tl-nav-card" style={{ cursor: "default" }}>
              <div className="tl-nav-card__top">
                <span className="tl-nav-card__title">{env.name}</span>
                <span className="tl-pill tl-pill--ok">{env.status}</span>
              </div>
              <span className="tl-nav-card__id">{env.environment_id}</span>
              <div className="tl-nav-card__meta">
                <span className="tl-pill tl-pill--mono">{env.target_key}</span>
                <span className="tl-pill tl-pill--mono">{env.default_profile}</span>
              </div>
            </div>
          ))
        ) : (
          <div className="tl-surface-card" style={{ padding: 12 }}>
            <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)", lineHeight: 1.5 }}>
              {props.activeSection === "suites"
                ? "Moduł zestawów (smoke/regresja) i pipeline’ów wieloetapowych zostanie podpięty w Etapie 4 na bazie wersji scenariuszy z Etapu 1."
                : "Harmonogramy z kluczem logicznego wystąpienia i strefą czasową zostaną aktywowane w Etapie 4."}
            </p>
          </div>
        )}
      </div>
    </div>
  );
}
