import {
  AlertOctagon,
  CalendarClock,
  ChevronDown,
  ChevronRight,
  Cpu,
  LayoutGrid,
  ListChecks,
  MonitorPlay,
  Plus,
  Search,
  Server,
  Workflow,
} from "lucide-react";
import { useState } from "react";

import type {
  EnvironmentRecord,
  LabRunRecord,
  ProductArea,
  ScenarioMode,
  ScenarioRecord,
  ScheduleRecord,
  TestLevel,
  TestPipelineRecord,
  TestSuiteRecord,
  UiScope,
} from "@testlab/contracts";
import {
  filterScenariosV2,
  productAreaLabel,
  summarizeFreshnessCounts,
  testLevelLabel,
} from "../model/v2Helpers";
import { groupScenariosByFamily } from "../model/v3Helpers";
import { FreshnessBadge } from "./FreshnessBadge";
import type { LeftSectionId } from "./SideRail";

export interface LeftNavigationPanelProps {
  readonly activeSection: LeftSectionId;
  readonly scenarios: readonly ScenarioRecord[];
  readonly selectedScenarioId: string | null;
  readonly runs: readonly LabRunRecord[];
  readonly selectedRunId: string | null;
  readonly environments: readonly EnvironmentRecord[];
  readonly suites?: readonly TestSuiteRecord[];
  readonly pipelines?: readonly TestPipelineRecord[];
  readonly schedules?: readonly ScheduleRecord[];
  readonly filterText: string;
  readonly onFilterChange: (value: string) => void;
  readonly onSelectScenario: (scenarioId: string) => void;
  readonly onSelectRun: (runId: string) => void;
  readonly onNewDraft: (mode: ScenarioMode, uiScope?: UiScope) => void;
  readonly loading?: boolean;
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
  const [testLevelFilter, setTestLevelFilter] = useState<TestLevel | "">("");
  const [areaFilter, setAreaFilter] = useState<ProductArea | "">("");
  const [onlyImpacted, setOnlyImpacted] = useState(false);
  const [collapsedFamilies, setCollapsedFamilies] = useState<Record<string, boolean>>({});

  const toggleFamily = (family: string) => {
    setCollapsedFamilies((prev) => ({ ...prev, [family]: !prev[family] }));
  };

  const isCatalogSection =
    props.activeSection === "solver_headless" || props.activeSection === "ui";

  const sectionMeta: Record<LeftSectionId, { title: string; subtitle: string }> = {
    solver_headless: {
      title: "Solvery i testy bez UI",
      subtitle: "Testy jednostkowe, kontraktowe, fizyczne (FDM/FEM) i raporty CI.",
    },
    ui: {
      title: "UI i solvery przez UI",
      subtitle: "Katalog scenariuszy Playwright (scenario.spec.ts): Control Room UI i E2E.",
    },
    matrix: {
      title: "Macierz i świeżość",
      subtitle: "Monitorowanie zmian remote oraz lista testów wymagających powtórzenia.",
    },
    suites: {
      title: "Zestawy i pipeline’y",
      subtitle: "Łączenie scenariuszy obu trybów w kampanie z zamrożoną rewizją i bramkowaniem.",
    },
    runs: {
      title: "Uruchomienia",
      subtitle: "Pipeline etapów na żywo (SSE), podgląd Playwright i trwała historia w SQLite.",
    },
    schedules: {
      title: "Harmonogramy",
      subtitle: "Cykliczne wyzwalanie scenariuszy, zestawów i pipeline’ów na wskazanym remote.",
    },
    environments: {
      title: "Środowiska",
      subtitle: "Zarejestrowane cele, stacje robocze (nodes), checkouty Fullmag i wykonawcy.",
    },
  };

  const meta = sectionMeta[props.activeSection];
  const query = props.filterText.trim().toLowerCase();

  const modeScenarios = isCatalogSection
    ? props.scenarios.filter((s) => s.mode === props.activeSection)
    : props.scenarios;
  const modeFreshness = summarizeFreshnessCounts(modeScenarios);

  const filteredScenarios = filterScenariosV2(props.scenarios, {
    mode: isCatalogSection ? (props.activeSection as ScenarioMode) : "all",
    q: props.filterText,
    testLevel: testLevelFilter,
    productArea: areaFilter,
    onlyImpacted,
  });

  const impactedAllScenarios = props.scenarios.filter(
    (s) => s.freshness?.status === "needs_rerun",
  );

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
          ) : props.activeSection === "matrix" ? (
            <LayoutGrid size={16} aria-hidden="true" />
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
            className="fm-button fm-button--primary tl-nav-add-btn"
            aria-label={props.activeSection === "solver_headless" ? "Nowe badanie" : "Nowy szkic UI"}
            title={props.activeSection === "solver_headless" ? "Nowe badanie (Kreator)" : "Nowy szkic UI"}
            data-testid="left-panel-new-draft"
            onClick={() =>
              props.onNewDraft(
                props.activeSection as ScenarioMode,
                props.activeSection === "ui" ? "interface_only" : undefined,
              )
            }
          >
            <Plus size={14} aria-hidden="true" />
          </button>
        ) : null}
      </div>

      <p className="tl-nav-header__sub">{meta.subtitle}</p>

      {isCatalogSection || props.activeSection === "runs" ? (
        <search className="fm-explorer-filter" aria-label="Filtrowanie listy">
          <Search size={13} className="fm-explorer-filter__search-icon" aria-hidden="true" />
          <input
            type="search"
            aria-label="Filtruj listę"
            placeholder={
              isCatalogSection ? "Filtruj badania i testy…" : "Filtruj uruchomienia…"
            }
            value={props.filterText}
            onChange={(e) => props.onFilterChange(e.target.value)}
          />
        </search>
      ) : null}

      {isCatalogSection ? (
        <div className="tl-nav-taxonomy-filters">
          <div className="tl-nav-taxonomy-row">
            <select
              className="tl-select"
              style={{ height: 26, fontSize: 11 }}
              aria-label="Filtruj według poziomu testu"
              value={testLevelFilter}
              onChange={(e) => setTestLevelFilter(e.target.value as TestLevel | "")}
            >
              <option value="">Poziom (wszystkie)</option>
              <option value="unit">Jednostkowe</option>
              <option value="contract">Kontraktowe</option>
              <option value="integration">Integracyjne</option>
              <option value="physics_validation">Fizyka</option>
              <option value="ui_e2e">UI E2E</option>
              <option value="performance">Wydajność</option>
            </select>
            <select
              className="tl-select"
              style={{ height: 26, fontSize: 11 }}
              aria-label="Filtruj według obszaru produktu"
              value={areaFilter}
              onChange={(e) => setAreaFilter(e.target.value as ProductArea | "")}
            >
              <option value="">Obszar (wszystkie)</option>
              <option value="fdm">FDM</option>
              <option value="fem">FEM</option>
              <option value="mesh">Siatki</option>
              <option value="control_room">Control Room</option>
              <option value="api">API</option>
              <option value="python_dsl">Python DSL</option>
              <option value="storage_build">Storage & Build</option>
              <option value="docs_contracts">Kontrakty</option>
            </select>
          </div>
          <button
            type="button"
            className={`tl-nav-impact-toggle ${
              onlyImpacted ? "tl-nav-impact-toggle--active" : ""
            } ${modeFreshness.needs_rerun > 0 ? "tl-nav-impact-toggle--alert" : ""}`}
            aria-pressed={onlyImpacted}
            onClick={() => setOnlyImpacted((prev) => !prev)}
            data-testid="left-filter-impacted-btn"
          >
            <AlertOctagon size={12} aria-hidden="true" />
            <span>Wymagają powtórzenia ({modeFreshness.needs_rerun})</span>
          </button>
        </div>
      ) : null}

      <div className="tl-nav-list">
        {isCatalogSection ? (
          props.loading && props.scenarios.length === 0 ? (
            <div className="tl-nav-skeletons" aria-busy="true" aria-label="Wczytywanie katalogu badań">
              <div className="tl-skeleton tl-skeleton--card" />
              <div className="tl-skeleton tl-skeleton--card" />
              <div className="tl-skeleton tl-skeleton--card" />
              <div className="tl-skeleton tl-skeleton--card" />
            </div>
          ) : filteredScenarios.length === 0 ? (
            <div className="tl-surface-card" style={{ padding: 12 }}>
              <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)" }}>
                Brak scenariuszy spełniających kryteria w sekcji <strong>{meta.title}</strong>.
              </p>
              {onlyImpacted || testLevelFilter || areaFilter || query ? (
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ marginTop: 10, width: "100%", paddingInline: 10 }}
                  onClick={() => {
                    setOnlyImpacted(false);
                    setTestLevelFilter("");
                    setAreaFilter("");
                    props.onFilterChange("");
                  }}
                >
                  Wyczyść filtry
                </button>
              ) : (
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
              )}
            </div>
          ) : props.activeSection === "solver_headless" ? (
            groupScenariosByFamily(filteredScenarios).map((group) => {
              const isCollapsed = Boolean(collapsedFamilies[group.familyKey]);
              return (
                <div key={group.familyKey} className="tl-family-group">
                  <button
                    type="button"
                    className="tl-family-group__header"
                    aria-expanded={!isCollapsed}
                    onClick={() => toggleFamily(group.familyKey)}
                  >
                    {isCollapsed ? (
                      <ChevronRight size={13} aria-hidden="true" />
                    ) : (
                      <ChevronDown size={13} aria-hidden="true" />
                    )}
                    <span className="tl-family-group__title">{group.label}</span>
                    <span className="tl-family-group__counts">
                      {group.impactedCount > 0 ? (
                        <span className="tl-pill tl-pill--danger" style={{ height: 17, fontSize: 10 }}>
                          {group.impactedCount}!
                        </span>
                      ) : null}
                      <span className="tl-pill tl-pill--mono" style={{ height: 17, fontSize: 10 }}>
                        {group.items.length}
                      </span>
                    </span>
                  </button>
                  {!isCollapsed ? (
                    <div className="tl-family-group__items">
                      {group.items.map((scenario) => {
                        const isImpacted = scenario.freshness?.status === "needs_rerun";
                        return (
                          <button
                            key={scenario.scenario_id}
                            type="button"
                            className={`tl-nav-card ${isImpacted ? "tl-nav-card--impacted" : ""}`}
                            data-selected={
                              props.selectedScenarioId === scenario.scenario_id ? "true" : "false"
                            }
                            data-testid={`scenario-item-${scenario.scenario_id}`}
                            onClick={() => props.onSelectScenario(scenario.scenario_id)}
                          >
                            <div className="tl-nav-card__top">
                              <span className="tl-nav-card__title">{scenario.title}</span>
                              <span className="tl-pill tl-pill--mono">
                                v{scenario.latest_version_number}
                              </span>
                            </div>
                            <span className="tl-nav-card__id">{scenario.scenario_id}</span>
                            <div className="tl-nav-card__meta">
                              <FreshnessBadge freshness={scenario.freshness} variant="pill" />
                              {scenario.source_kind === "mx3" ? (
                                <span className="tl-pill tl-pill--solver tl-pill--mono">MX3</span>
                              ) : scenario.source_kind === "fullmag_python" ? (
                                <span className="tl-pill tl-pill--solver tl-pill--mono">PY</span>
                              ) : null}
                              <span className="tl-pill">{testLevelLabel(scenario.test_level)}</span>
                              <span className="tl-pill">{productAreaLabel(scenario.product_area)}</span>
                            </div>
                          </button>
                        );
                      })}
                    </div>
                  ) : null}
                </div>
              );
            })
          ) : (
            filteredScenarios.map((scenario) => {
              const isImpacted = scenario.freshness?.status === "needs_rerun";
              return (
                <button
                  key={scenario.scenario_id}
                  type="button"
                  className={`tl-nav-card ${isImpacted ? "tl-nav-card--impacted" : ""}`}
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
                    <FreshnessBadge freshness={scenario.freshness} variant="pill" />
                    <span className="tl-pill">{testLevelLabel(scenario.test_level)}</span>
                    <span className="tl-pill">{productAreaLabel(scenario.product_area)}</span>
                  </div>
                </button>
              );
            })
          )
        ) : props.activeSection === "matrix" ? (
          impactedAllScenarios.length === 0 ? (
            <div className="tl-surface-card" style={{ padding: 12 }}>
              <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)", lineHeight: 1.5 }}>
                Brak testów oznaczonych jako bezpośrednio dotknięte zmianami na <code>origin/master</code>.
              </p>
            </div>
          ) : (
            <>
              <div className="tl-section-kicker" style={{ padding: "2px 4px" }}>
                Do pilnego powtórzenia ({impactedAllScenarios.length})
              </div>
              {impactedAllScenarios.map((sc) => (
                <button
                  key={sc.scenario_id}
                  type="button"
                  className="tl-nav-card tl-nav-card--impacted"
                  data-selected={props.selectedScenarioId === sc.scenario_id ? "true" : "false"}
                  onClick={() => props.onSelectScenario(sc.scenario_id)}
                >
                  <div className="tl-nav-card__top">
                    <span className="tl-nav-card__title">{sc.title}</span>
                  </div>
                  <span className="tl-nav-card__id">{sc.scenario_id}</span>
                  <div className="tl-nav-card__meta">
                    <FreshnessBadge freshness={sc.freshness} variant="pill" />
                    <span className="tl-pill">{productAreaLabel(sc.product_area)}</span>
                  </div>
                </button>
              ))}
            </>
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
                      run.verdict === "passed"
                        ? "tl-pill--ok"
                        : run.verdict === "failed" || run.verdict === "infra_error"
                          ? "tl-pill--danger"
                          : run.status === "queued"
                            ? "tl-pill--warn"
                            : ""
                    }`}
                  >
                    {run.verdict ?? statusLabel(run.status)}
                  </span>
                  {run.target_commit ? (
                    <span className="tl-pill tl-pill--mono">{run.target_commit.slice(0, 7)}</span>
                  ) : null}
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
        ) : props.activeSection === "suites" ? (
          <>
            <div className="tl-section-kicker" style={{ padding: "2px 4px" }}>
              Zestawy ({(props.suites ?? []).length}) · Pipeline’y ({(props.pipelines ?? []).length})
            </div>
            {(props.suites ?? []).length === 0 && (props.pipelines ?? []).length === 0 ? (
              <div className="tl-surface-card" style={{ padding: 12 }}>
                <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)", lineHeight: 1.5 }}>
                  Brak zdefiniowanych zestawów lub pipeline’ów. Utwórz pierwszy zestaw w widoku po prawej.
                </p>
              </div>
            ) : (
              <>
                {(props.suites ?? []).map((suite) => (
                  <div key={suite.suite_id} className="tl-nav-card" style={{ cursor: "default" }}>
                    <div className="tl-nav-card__top">
                      <span className="tl-nav-card__title">{suite.name}</span>
                      <span className="tl-pill tl-pill--mono">{suite.scenario_ids.length} poz.</span>
                    </div>
                    <span className="tl-nav-card__id">{suite.suite_id}</span>
                  </div>
                ))}
                {(props.pipelines ?? []).map((pipe) => (
                  <div key={pipe.pipeline_id} className="tl-nav-card" style={{ cursor: "default" }}>
                    <div className="tl-nav-card__top">
                      <span className="tl-nav-card__title">{pipe.name}</span>
                      <span className="tl-pill tl-pill--solver tl-pill--mono">
                        {pipe.stages.length} etap.
                      </span>
                    </div>
                    <span className="tl-nav-card__id">{pipe.pipeline_id}</span>
                  </div>
                ))}
              </>
            )}
          </>
        ) : (
          <>
            <div className="tl-section-kicker" style={{ padding: "2px 4px" }}>
              Harmonogramy cykliczne ({(props.schedules ?? []).length})
            </div>
            {(props.schedules ?? []).length === 0 ? (
              <div className="tl-surface-card" style={{ padding: 12 }}>
                <p style={{ margin: 0, fontSize: 12, color: "var(--fm-text-secondary)", lineHeight: 1.5 }}>
                  Brak aktywnych harmonogramów. Skonfiguruj cykl cron w panelu po prawej.
                </p>
              </div>
            ) : (
              (props.schedules ?? []).map((sch) => (
                <div key={sch.schedule_id} className="tl-nav-card" style={{ cursor: "default" }}>
                  <div className="tl-nav-card__top">
                    <span className="tl-nav-card__title">{sch.name}</span>
                    <span className={`tl-pill ${sch.enabled ? "tl-pill--ok" : ""}`}>
                      {sch.enabled ? "Aktywny" : "Wstrzymany"}
                    </span>
                  </div>
                  <span className="tl-nav-card__id">
                    Co {sch.interval_minutes} min · {sch.timezone}
                  </span>
                </div>
              ))
            )}
          </>
        )}
      </div>
    </div>
  );
}
