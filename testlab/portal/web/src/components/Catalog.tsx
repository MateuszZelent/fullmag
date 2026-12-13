import {
  Activity, Box, ChevronDown, ChevronRight, CircuitBoard, FileCheck2, FlaskConical, FolderSearch,
  MonitorPlay, Plus, Search, SearchX, X,
} from "lucide-react";
import { memo, useMemo } from "react";
import type { ProductArea, ScenarioFreshnessStatus, ScenarioMode, ScenarioRecord, TestLevel } from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { filterScenariosV2, productAreaLabel, testLevelLabel } from "../model/v2Helpers";
import { groupScenariosByFamily } from "../model/v3Helpers";
import { routeSearch } from "../model/portalRoutes";
import { FreshnessBadge } from "./FreshnessBadge";

export interface CatalogFilters {
  q?: string;
  testLevel?: TestLevel | "";
  productArea?: ProductArea | "";
  status?: ScenarioFreshnessStatus | "";
}

interface CatalogProps {
  mode: ScenarioMode;
  scenarios: readonly ScenarioRecord[];
  loading: boolean;
  filters: CatalogFilters;
  onFilter: (filters: CatalogFilters) => void;
  onOpen: (scenario: string) => void;
  onNew: (mode: ScenarioMode) => void;
}

const statuses: readonly [ScenarioFreshnessStatus, string][] = [
  ["needs_rerun", "Do powtórzenia"], ["current", "Aktualne"], ["never_run", "Bez testu"],
  ["stale_unrelated", "Zmiany poza zakresem"], ["unknown", "Brak porównania"],
];

const CatalogRow = memo(function CatalogRow({ item, onOpen }: {
  item: ScenarioRecord; onOpen: (scenario: string) => void;
}) {
  const Icon = item.mode === "ui" ? MonitorPlay : item.product_area === "fem" ? Box
    : item.product_area === "fdm" ? Activity : item.test_level === "physics_validation" ? FlaskConical
    : item.test_level === "unit" ? CircuitBoard : FileCheck2;
  return (
    <li>
      <a className="tl-catalog-row" data-testid={"catalog-card-" + item.scenario_id}
        href={routeSearch({ view: "scenario", scenario: item.scenario_id })}
        onClick={event => {
          if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey || event.button !== 0) return;
          event.preventDefault();
          onOpen(item.scenario_id);
        }}>
        <span className="tl-catalog-symbol" data-area={item.product_area} aria-hidden="true"><Icon size={19} /></span>
        <span className="tl-catalog-name">
          <strong>{item.title}</strong>
          <code>{item.scenario_id}</code>
        </span>
        <span className="tl-catalog-area">
          <span>{productAreaLabel(item.product_area)}</span>
          <small>{testLevelLabel(item.test_level)}</small>
        </span>
        <span className="tl-catalog-version">v{item.latest_version_number}</span>
        <FreshnessBadge freshness={item.freshness} />
        <ChevronRight className="tl-catalog-next" size={17} aria-hidden="true" />
      </a>
    </li>
  );
});

export function Catalog({ mode, scenarios, loading, filters, onFilter, onOpen, onNew }: CatalogProps) {
  const readOnly = usePortalReadOnly();
  const solver = mode === "solver_headless";
  const { q = "", productArea = "", testLevel = "", status = "" } = filters;
  const page = useMemo(() => scenarios.filter(item => item.mode === mode), [scenarios, mode]);
  const levels = [...new Set(page.map(item => item.test_level))];
  const areas = [...new Set(page.map(item => item.product_area))];
  const visible = useMemo(() => filterScenariosV2(page, { q, productArea, testLevel }).filter(
    item => !status || (item.freshness?.status ?? "never_run") === status,
  ), [page, q, productArea, testLevel, status]);
  const groups = useMemo(() => groupScenariosByFamily(visible), [visible]);
  const filtered = Boolean(q || productArea || testLevel || status);

  if (loading) return (
    <section className="tl-catalog-loading" aria-busy="true" data-testid="catalog-loading-skeleton">
      <p role="status">Wczytywanie katalogu…</p>
      {[0, 1, 2, 3].map(key => <div key={key} className="tl-skeleton" />)}
    </section>
  );
  return (
    <section className="tl-catalog" data-testid="catalog-hub-dashboard" aria-labelledby="catalog-title">
      <div className="tl-catalog-heading">
        <h1 id="catalog-title">{solver ? "Badania i testy" : "Testy interfejsu"}</h1>
        {readOnly ? (
          <span className="tl-pill">Tylko do odczytu</span>
        ) : (
          <button type="button" className="fm-button fm-button--primary"
            data-testid="catalog-hub-new-study-btn" onClick={() => onNew(mode)}>
            <Plus size={17} aria-hidden="true" />{solver ? "Nowe badanie" : "Nowy test UI"}
          </button>
        )}
      </div>
      {page.length > 0 ? (
        <div className="tl-catalog-filter" role="search" aria-label="Filtry katalogu">
          <label className="tl-search">
            <Search size={17} aria-hidden="true" />
            <input type="search" value={q} aria-label="Szukaj w katalogu" placeholder="Nazwa, identyfikator lub cel"
              onChange={event => onFilter({ ...filters, q: event.target.value })} />
          </label>
          <select className="tl-select" aria-label="Poziom testu" value={testLevel}
            onChange={event => onFilter({ ...filters, testLevel: event.target.value as TestLevel | "" })}>
            <option value="">Wszystkie poziomy</option>
            {levels.map(key => <option key={key} value={key}>{testLevelLabel(key)}</option>)}
          </select>
          <select className="tl-select" aria-label="Obszar produktu" value={productArea}
            onChange={event => onFilter({ ...filters, productArea: event.target.value as ProductArea | "" })}>
            <option value="">Wszystkie obszary</option>
            {areas.map(key => <option key={key} value={key}>{productAreaLabel(key)}</option>)}
          </select>
          <select className="tl-select" aria-label="Aktualność wyniku" value={status}
            onChange={event => onFilter({ ...filters, status: event.target.value as ScenarioFreshnessStatus | "" })}>
            <option value="">Wszystkie stany</option>
            {statuses.map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </select>
          <div className="tl-filter-result" role="status" aria-atomic="true">
            <span>{filtered ? "Pasujące" : "W katalogu"}</span>
            <strong>{visible.length}{filtered ? " z " + page.length : ""}</strong>
            {filtered && (
              <button type="button" className="tl-clear" onClick={() => onFilter({})}>
                <X size={14} aria-hidden="true" />Wyczyść filtry
              </button>
            )}
          </div>
        </div>
      ) : (
        <div className="tl-empty-state" data-testid="empty-workspace-card">
          <FolderSearch size={28} aria-hidden="true" />
          <h2>{solver ? "Brak badań w katalogu" : "Brak testów interfejsu"}</h2>
          <p>{solver ? "Utwórz badanie z pliku MuMax3 lub skryptu Fullmag."
            : "Utwórz test Playwright. Możesz dołączyć sprawdzenie wyniku solvera."}</p>
        </div>
      )}
      {!visible.length && page.length > 0 && (
        <div className="tl-empty-state">
          <SearchX size={28} aria-hidden="true" />
          <h2>Brak pasujących scenariuszy</h2>
          <p>Zmień zapytanie lub wyczyść filtry.</p>
        </div>
      )}
      {groups.map(group => (
        <details key={group.familyKey + (filtered ? "/filtered" : "")} open className="tl-family">
          <summary>
            <ChevronDown size={16} aria-hidden="true" />
            <span>{group.label}</span>
            <span className="tl-count">{group.items.length}</span>
            {group.impactedCount > 0 && <span className="tl-family-warning">Do powtórzenia · {group.impactedCount}</span>}
          </summary>
          <ul>{group.items.map(item => <CatalogRow key={item.scenario_id} item={item} onOpen={onOpen} />)}</ul>
        </details>
      ))}
    </section>
  );
}
