import {
  Activity,
  Box,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  CircuitBoard,
  FileCheck2,
  FlaskConical,
  FolderSearch,
  Layers,
  MonitorPlay,
  Play,
  Plus,
  Search,
  SearchX,
  Square,
  X,
} from "lucide-react";
import { memo, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import type {
  BatchRunRequest,
  EnvironmentRecord,
  NodeBuildInventorySnapshot,
  ProductArea,
  ProvisionSlotRecord,
  ScenarioFreshnessStatus,
  ScenarioMode,
  ScenarioRecord,
  TestLevel,
} from "@testlab/contracts";
import type { RemoteStatusResponse } from "../api/client";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import {
  buildSelectableBuildTargets,
  evaluateBuildReadiness,
  formatBytesCompact,
  type SelectableBuildTargetOption,
} from "../model/buildReadiness";
import {
  filterScenariosV2,
  isValidCommitSha,
  productAreaLabel,
  shortSha,
  testLevelLabel,
} from "../model/v2Helpers";
import { groupScenariosByFamily } from "../model/v3Helpers";
import { formatPolishCount } from "../model/studyStudioModel";
import { routeSearch } from "../model/portalRoutes";
import { BuildReadinessPill } from "./BuildReadinessPill";
import { ConfirmDialog } from "./ConfirmDialog";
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
  remoteStatus?: RemoteStatusResponse | null;
  provisionSlots?: readonly ProvisionSlotRecord[];
  buildInventories?: readonly NodeBuildInventorySnapshot[];
  environments?: readonly EnvironmentRecord[];
  selectedEnvironmentId?: string;
  batchQueueing?: boolean;
  onRunBatch?: (request: BatchRunRequest) => Promise<void> | void;
}

const statuses: readonly [ScenarioFreshnessStatus, string][] = [
  ["needs_rerun", "Do powtórzenia"],
  ["current", "Aktualne"],
  ["never_run", "Bez testu"],
  ["stale_unrelated", "Zmiany poza zakresem"],
  ["unknown", "Brak porównania"],
];

const CatalogRow = memo(function CatalogRow({
  item,
  onOpen,
  selectable,
  selected,
  onToggleSelect,
}: {
  item: ScenarioRecord;
  onOpen: (scenario: string) => void;
  selectable: boolean;
  selected: boolean;
  onToggleSelect: (scenarioId: string) => void;
}) {
  const Icon =
    item.mode === "ui"
      ? MonitorPlay
      : item.product_area === "fem"
        ? Box
        : item.product_area === "fdm"
          ? Activity
          : item.test_level === "physics_validation"
            ? FlaskConical
            : item.test_level === "unit"
              ? CircuitBoard
              : FileCheck2;
  return (
    <li className={selected ? "tl-catalog-item tl-catalog-item--selected" : "tl-catalog-item"}>
      {selectable ? (
        <label className="tl-catalog-check">
          <input
            type="checkbox"
            checked={selected}
            aria-label={`Zaznacz scenariusz ${item.title}`}
            data-testid={`catalog-select-${item.scenario_id}`}
            onChange={() => onToggleSelect(item.scenario_id)}
          />
        </label>
      ) : null}
      <a
        className="tl-catalog-row"
        data-testid={"catalog-card-" + item.scenario_id}
        href={routeSearch({ view: "scenario", scenario: item.scenario_id })}
        onClick={(event) => {
          if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey || event.button !== 0) return;
          event.preventDefault();
          onOpen(item.scenario_id);
        }}
      >
        <span className="tl-catalog-symbol" data-area={item.product_area} aria-hidden="true">
          <Icon size={19} />
        </span>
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

export function Catalog({
  mode,
  scenarios,
  loading,
  filters,
  onFilter,
  onOpen,
  onNew,
  remoteStatus = null,
  provisionSlots = [],
  buildInventories = [],
  environments = [],
  selectedEnvironmentId = "",
  batchQueueing = false,
  onRunBatch,
}: CatalogProps) {
  const readOnly = usePortalReadOnly();
  const solver = mode === "solver_headless";
  const batchEnabled = !readOnly && typeof onRunBatch === "function";
  const { q = "", productArea = "", testLevel = "", status = "" } = filters;
  const page = useMemo(() => scenarios.filter((item) => item.mode === mode), [scenarios, mode]);
  const levels = [...new Set(page.map((item) => item.test_level))];
  const areas = [...new Set(page.map((item) => item.product_area))];
  const visible = useMemo(
    () =>
      filterScenariosV2(page, { q, productArea, testLevel }).filter(
        (item) => !status || (item.freshness?.status ?? "never_run") === status,
      ),
    [page, q, productArea, testLevel, status],
  );
  const groups = useMemo(() => groupScenariosByFamily(visible), [visible]);
  const filtered = Boolean(q || productArea || testLevel || status);

  const [selectedIds, setSelectedIds] = useState<ReadonlySet<string>>(() => new Set());
  const [selectedTargetId, setSelectedTargetId] = useState<string>("");
  const [customSha, setCustomSha] = useState<string>("");
  const [batchEnvId, setBatchEnvId] = useState<string>("");
  const [confirmOpen, setConfirmOpen] = useState(false);
  const batchHeadingId = useId();
  const customShaId = useId();
  const radioRefs = useRef<Map<string, HTMLButtonElement | null>>(new Map());

  // Reset selection when switching between Solver and UI catalogs
  useEffect(() => {
    setSelectedIds(new Set());
  }, [mode]);

  const modeEnvs = useMemo(
    () => environments.filter((env) => env.supported_modes.includes(mode)),
    [environments, mode],
  );

  const effectiveBatchEnvId = useMemo(() => {
    if (batchEnvId && modeEnvs.some((e) => e.environment_id === batchEnvId)) return batchEnvId;
    if (selectedEnvironmentId && modeEnvs.some((e) => e.environment_id === selectedEnvironmentId)) {
      return selectedEnvironmentId;
    }
    return modeEnvs[0]?.environment_id ?? "";
  }, [batchEnvId, modeEnvs, selectedEnvironmentId]);

  const targetOptions = useMemo(
    () =>
      buildSelectableBuildTargets(provisionSlots, buildInventories, remoteStatus, {
        needsUi: mode === "ui",
      }),
    [provisionSlots, buildInventories, remoteStatus, mode],
  );

  const radioIds = useMemo(() => {
    const ids = targetOptions.map((opt) => opt.id);
    if (ids.length === 0) {
      ids.push("__latest_master__");
    }
    ids.push("__custom__");
    return ids;
  }, [targetOptions]);

  const effectiveSelectedTargetId = useMemo(() => {
    if (selectedTargetId && radioIds.includes(selectedTargetId)) return selectedTargetId;
    return radioIds[0] ?? "__custom__";
  }, [selectedTargetId, radioIds]);

  const activeTarget: SelectableBuildTargetOption | null = useMemo(() => {
    if (effectiveSelectedTargetId === "__custom__" || effectiveSelectedTargetId === "__latest_master__") {
      return null;
    }
    return targetOptions.find((t) => t.id === effectiveSelectedTargetId) ?? null;
  }, [effectiveSelectedTargetId, targetOptions]);

  const isCustomMode = effectiveSelectedTargetId === "__custom__";
  const isFallbackMasterMode = effectiveSelectedTargetId === "__latest_master__";
  const customShaClean = customSha.trim().toLowerCase();
  const customShaValid = isValidCommitSha(customShaClean);
  const effectiveReadiness = useMemo(() => {
    if (isCustomMode) {
      return evaluateBuildReadiness(customShaValid ? customShaClean : null, provisionSlots, buildInventories, {
        needsUi: mode === "ui",
      });
    }
    return (
      activeTarget?.readiness ??
      evaluateBuildReadiness(remoteStatus?.master?.commit_sha ?? null, provisionSlots, buildInventories, {
        needsUi: mode === "ui",
      })
    );
  }, [isCustomMode, customShaValid, customShaClean, provisionSlots, buildInventories, mode, activeTarget, remoteStatus]);

  const handleRadioKeyDown = (event: KeyboardEvent<HTMLButtonElement>, currentId: string) => {
    const idx = radioIds.indexOf(currentId);
    if (idx < 0 || radioIds.length <= 1) return;
    let nextIdx = -1;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      nextIdx = (idx + 1) % radioIds.length;
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      nextIdx = (idx - 1 + radioIds.length) % radioIds.length;
    } else if (event.key === "Home") {
      nextIdx = 0;
    } else if (event.key === "End") {
      nextIdx = radioIds.length - 1;
    }
    if (nextIdx < 0) return;
    event.preventDefault();
    const nextId = radioIds[nextIdx]!;
    setSelectedTargetId(nextId);
    radioRefs.current.get(nextId)?.focus();
  };

  const selectedVisibleIds = useMemo(
    () => visible.filter((s) => selectedIds.has(s.scenario_id)).map((s) => s.scenario_id),
    [visible, selectedIds],
  );
  const allVisibleSelected =
    visible.length > 0 && visible.every((item) => selectedIds.has(item.scenario_id));

  const toggleScenario = (scenarioId: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(scenarioId)) next.delete(scenarioId);
      else next.add(scenarioId);
      return next;
    });
  };

  const toggleAllVisible = () => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (allVisibleSelected) {
        for (const item of visible) next.delete(item.scenario_id);
      } else {
        for (const item of visible) next.add(item.scenario_id);
      }
      return next;
    });
  };

  const canLaunchBatch =
    selectedVisibleIds.length > 0 &&
    !batchQueueing &&
    (!isCustomMode || customShaValid);

  const buildBatchPayload = (): BatchRunRequest => {
    if (isCustomMode && customShaValid) {
      return {
        scenario_ids: selectedVisibleIds,
        environment_id: effectiveBatchEnvId || null,
        target_ref_kind: "commit_sha",
        target_commit: customShaClean,
        provision_mode: "reuse_or_build",
      };
    }
    if (activeTarget) {
      return {
        scenario_ids: selectedVisibleIds,
        environment_id: effectiveBatchEnvId || null,
        target_ref_kind: activeTarget.targetRefKind,
        target_ref: activeTarget.refName ?? null,
        target_commit: activeTarget.commitSha,
        provision_mode: "reuse_or_build",
      };
    }
    return {
      scenario_ids: selectedVisibleIds,
      environment_id: effectiveBatchEnvId || null,
      target_ref_kind: "latest_remote_master",
      provision_mode: "reuse_or_build",
    };
  };

  const executeBatchLaunch = async () => {
    if (!onRunBatch || !canLaunchBatch) return;
    setConfirmOpen(false);
    await onRunBatch(buildBatchPayload());
    setSelectedIds(new Set());
  };

  const handleBatchSubmitClick = () => {
    if (!canLaunchBatch) return;
    if (
      effectiveReadiness.status === "needs_build" ||
      effectiveReadiness.status === "cached_other_profile" ||
      selectedVisibleIds.length >= 3
    ) {
      setConfirmOpen(true);
      return;
    }
    void executeBatchLaunch();
  };

  const sharedBuildSummary = useMemo(() => {
    const count = selectedVisibleIds.length;
    const rest = Math.max(0, count - 1);
    const shaLabel = effectiveReadiness.commitSha ? shortSha(effectiveReadiness.commitSha) : "origin/master";
    if (effectiveReadiness.status === "warm_slot") {
      return `Wspólny build dla całej serii: wszystkie ${count} testów użyje rozgrzanego slotu ${effectiveReadiness.slotId ?? ""} (${effectiveReadiness.estimatedTimeLabel}/start), zero kompilacji.`;
    }
    if (effectiveReadiness.status === "cached_package") {
      return rest > 0
        ? `Wspólny build dla całej serii: test #1 odtworzy gotowy pakiet ${shaLabel} z cache (~30 s, bez kompilacji), a pozostałe ${rest} użyją tego samego rozgrzanego slotu.`
        : `Test odtworzy gotowy pakiet ${shaLabel} z cache (~30 s, bez kompilacji).`;
    }
    if (effectiveReadiness.status === "needs_build" || effectiveReadiness.status === "cached_other_profile") {
      return rest > 0
        ? `Wspólny build dla całej serii: wyłącznie test #1 zbuduje wersję ${shaLabel} (1× kompilacja), a pozostałe ${rest} użyją tego samego rozgrzanego slotu (bez kolejnych buildów).`
        : `Wybrana wersja ${shaLabel} wymaga pełnego zbudowania (~90 min).`;
    }
    return `Wszystkie ${count} zaznaczonych testów zostanie przypiętych do jednego zamrożonego commita i wspólnego slotu.`;
  }, [selectedVisibleIds.length, effectiveReadiness]);

  if (loading)
    return (
      <section className="tl-catalog-loading" aria-busy="true" data-testid="catalog-loading-skeleton">
        <p role="status">Wczytywanie katalogu…</p>
        {[0, 1, 2, 3].map((key) => (
          <div key={key} className="tl-skeleton" />
        ))}
      </section>
    );

  return (
    <section className="tl-catalog" data-testid="catalog-hub-dashboard" aria-labelledby="catalog-title">
      <div className="tl-catalog-heading">
        <h1 id="catalog-title">{solver ? "Badania i testy" : "Testy interfejsu"}</h1>
        {readOnly ? (
          <span className="tl-pill">Tylko do odczytu</span>
        ) : (
          <button
            type="button"
            className="fm-button fm-button--primary"
            data-testid="catalog-hub-new-study-btn"
            onClick={() => onNew(mode)}
          >
            <Plus size={17} aria-hidden="true" />
            {solver ? "Nowe badanie" : "Nowy test UI"}
          </button>
        )}
      </div>
      {page.length > 0 ? (
        <div className="tl-catalog-filter" role="search" aria-label="Filtry katalogu">
          <label className="tl-search">
            <Search size={17} aria-hidden="true" />
            <input
              type="search"
              value={q}
              aria-label="Szukaj w katalogu"
              placeholder="Nazwa, identyfikator lub cel"
              onChange={(event) => onFilter({ ...filters, q: event.target.value })}
            />
          </label>
          <select
            className="tl-select"
            aria-label="Poziom testu"
            value={testLevel}
            onChange={(event) => onFilter({ ...filters, testLevel: event.target.value as TestLevel | "" })}
          >
            <option value="">Wszystkie poziomy</option>
            {levels.map((key) => (
              <option key={key} value={key}>
                {testLevelLabel(key)}
              </option>
            ))}
          </select>
          <select
            className="tl-select"
            aria-label="Obszar produktu"
            value={productArea}
            onChange={(event) =>
              onFilter({ ...filters, productArea: event.target.value as ProductArea | "" })
            }
          >
            <option value="">Wszystkie obszary</option>
            {areas.map((key) => (
              <option key={key} value={key}>
                {productAreaLabel(key)}
              </option>
            ))}
          </select>
          <select
            className="tl-select"
            aria-label="Aktualność wyniku"
            value={status}
            onChange={(event) =>
              onFilter({ ...filters, status: event.target.value as ScenarioFreshnessStatus | "" })
            }
          >
            <option value="">Wszystkie stany</option>
            {statuses.map(([key, label]) => (
              <option key={key} value={key}>
                {label}
              </option>
            ))}
          </select>
          <div className="tl-filter-result" role="status" aria-atomic="true">
            <span>{filtered ? "Pasujące" : "W katalogu"}</span>
            <strong>
              {visible.length}
              {filtered ? " z " + page.length : ""}
            </strong>
            {batchEnabled && visible.length > 0 && (
              <button
                type="button"
                className="fm-button fm-button--ghost tl-select-all-btn"
                data-testid="catalog-select-all-visible"
                onClick={toggleAllVisible}
              >
                {allVisibleSelected ? (
                  <CheckSquare size={14} aria-hidden="true" />
                ) : (
                  <Square size={14} aria-hidden="true" />
                )}
                <span>
                  {allVisibleSelected
                    ? "Odznacz widoczne"
                    : `Zaznacz wszystkie widoczne (${visible.length})`}
                </span>
              </button>
            )}
            {filtered && (
              <button type="button" className="tl-clear" onClick={() => onFilter({})}>
                <X size={14} aria-hidden="true" />
                Wyczyść filtry
              </button>
            )}
          </div>
        </div>
      ) : (
        <div className="tl-empty-state" data-testid="empty-workspace-card">
          <FolderSearch size={28} aria-hidden="true" />
          <h2>{solver ? "Brak badań w katalogu" : "Brak testów interfejsu"}</h2>
          <p>
            {solver
              ? "Utwórz badanie z pliku MuMax3 lub skryptu Fullmag."
              : "Utwórz test Playwright. Możesz dołączyć sprawdzenie wyniku solvera."}
          </p>
        </div>
      )}

      {batchEnabled && selectedVisibleIds.length > 0 && (
        <section
          className="tl-batch-panel"
          aria-labelledby={batchHeadingId}
          data-testid="catalog-batch-panel"
        >
          <div className="tl-batch-panel__head">
            <div className="tl-batch-panel__title">
              <Layers size={17} aria-hidden="true" />
              <h2 id={batchHeadingId}>
                Zlecenie zbiorcze · Zaznaczono{" "}
                {formatPolishCount(selectedVisibleIds.length, ["test", "testy", "testów"])}
              </h2>
            </div>
            <div className="tl-batch-panel__head-actions">
              {modeEnvs.length > 0 && (
                <label className="tl-inline-control">
                  <span>Środowisko:</span>
                  <select
                    className="tl-select"
                    aria-label="Środowisko dla zlecenia zbiorczego"
                    value={effectiveBatchEnvId}
                    onChange={(e) => setBatchEnvId(e.target.value)}
                  >
                    {modeEnvs.map((env) => (
                      <option key={env.environment_id} value={env.environment_id}>
                        {env.name}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <button
                type="button"
                className="fm-button fm-button--ghost"
                onClick={() => setSelectedIds(new Set())}
              >
                <X size={14} aria-hidden="true" /> Wyczyść wybór
              </button>
            </div>
          </div>

          <div
            className="tl-batch-targets"
            role="radiogroup"
            aria-label="Wybierz wersję Fullmaga do uruchomienia serii"
            data-testid="batch-build-target-list"
          >
            {targetOptions.map((opt) => {
              const checked = effectiveSelectedTargetId === opt.id;
              const statusTone =
                opt.readiness.status === "warm_slot"
                  ? "warm"
                  : opt.readiness.status === "cached_package"
                    ? "cached"
                    : "needs-build";
              return (
                <button
                  key={opt.id}
                  ref={(el) => {
                    if (el) radioRefs.current.set(opt.id, el);
                    else radioRefs.current.delete(opt.id);
                  }}
                  type="button"
                  role="radio"
                  aria-checked={checked}
                  tabIndex={checked ? 0 : -1}
                  className={`tl-batch-target-card tl-batch-target-card--${statusTone}`}
                  data-testid={`batch-target-${shortSha(opt.commitSha)}`}
                  data-readiness={opt.readiness.status}
                  onClick={() => setSelectedTargetId(opt.id)}
                  onKeyDown={(e) => handleRadioKeyDown(e, opt.id)}
                >
                  <div className="tl-batch-target-card__top">
                    <span className="tl-batch-target-card__label">{opt.label}</span>
                    <BuildReadinessPill readiness={opt.readiness} compact showEstimate />
                  </div>
                  {opt.subtitle ? (
                    <span className="tl-batch-target-card__sub" title={opt.subtitle}>
                      {opt.subtitle}
                    </span>
                  ) : null}
                  {opt.sizeBytes ? (
                    <span className="tl-batch-target-card__meta">
                      Pakiet: {formatBytesCompact(opt.sizeBytes)}
                    </span>
                  ) : null}
                </button>
              );
            })}
            {targetOptions.length === 0 && (
              <button
                ref={(el) => {
                  if (el) radioRefs.current.set("__latest_master__", el);
                  else radioRefs.current.delete("__latest_master__");
                }}
                type="button"
                role="radio"
                aria-checked={isFallbackMasterMode}
                tabIndex={isFallbackMasterMode ? 0 : -1}
                className="tl-batch-target-card tl-batch-target-card--needs-build"
                data-testid="batch-target-latest-master"
                onClick={() => setSelectedTargetId("__latest_master__")}
                onKeyDown={(e) => handleRadioKeyDown(e, "__latest_master__")}
              >
                <div className="tl-batch-target-card__top">
                  <span className="tl-batch-target-card__label">Najnowszy origin/master</span>
                  <BuildReadinessPill readiness={effectiveReadiness} compact showEstimate />
                </div>
                <span className="tl-batch-target-card__sub">
                  Zostanie przypięty do jednego SHA przy zakolejkowaniu serii
                </span>
              </button>
            )}
            <button
              ref={(el) => {
                if (el) radioRefs.current.set("__custom__", el);
                else radioRefs.current.delete("__custom__");
              }}
              type="button"
              role="radio"
              aria-checked={isCustomMode}
              tabIndex={isCustomMode ? 0 : -1}
              className="tl-batch-target-card tl-batch-target-card--custom"
              data-testid="batch-target-custom-sha"
              onClick={() => setSelectedTargetId("__custom__")}
              onKeyDown={(e) => handleRadioKeyDown(e, "__custom__")}
            >
              <div className="tl-batch-target-card__top">
                <span className="tl-batch-target-card__label">Inny dokładny SHA…</span>
              </div>
              <span className="tl-batch-target-card__sub">Wpisz dowolny 40-znakowy hash commita</span>
            </button>
          </div>

          {isCustomMode && (
            <div className="tl-batch-custom-sha">
              <label htmlFor={customShaId}>Dokładny SHA commita (40 znaków hex):</label>
              <div className="tl-batch-custom-sha__row">
                <input
                  id={customShaId}
                  type="text"
                  className="tl-input tl-input--mono"
                  placeholder="np. 3523d8ef9620d087af1139326e9d136214b4b896"
                  value={customSha}
                  aria-invalid={customSha.trim().length > 0 && !customShaValid ? true : undefined}
                  onChange={(e) => setCustomSha(e.target.value)}
                />
                {customShaValid ? <BuildReadinessPill readiness={effectiveReadiness} showEstimate /> : null}
              </div>
            </div>
          )}

          <div className="tl-batch-panel__foot">
            <p className="tl-batch-panel__summary" role="status">
              {sharedBuildSummary}
            </p>
            <button
              type="button"
              className="fm-button fm-button--primary"
              disabled={!canLaunchBatch}
              data-testid="batch-launch-submit-btn"
              onClick={handleBatchSubmitClick}
            >
              <Play size={15} aria-hidden="true" />
              {batchQueueing
                ? "Kolejkowanie serii…"
                : `Uruchom zaznaczone (${selectedVisibleIds.length})`}
            </button>
          </div>
        </section>
      )}

      {!visible.length && page.length > 0 && (
        <div className="tl-empty-state">
          <SearchX size={28} aria-hidden="true" />
          <h2>Brak pasujących scenariuszy</h2>
          <p>Zmień zapytanie lub wyczyść filtry.</p>
        </div>
      )}
      {groups.map((group) => (
        <details key={group.familyKey + (filtered ? "/filtered" : "")} open className="tl-family">
          <summary>
            <ChevronDown size={16} aria-hidden="true" />
            <span>{group.label}</span>
            <span className="tl-count">{group.items.length}</span>
            {group.impactedCount > 0 && (
              <span className="tl-family-warning">Do powtórzenia · {group.impactedCount}</span>
            )}
          </summary>
          <ul>
            {group.items.map((item) => (
              <CatalogRow
                key={item.scenario_id}
                item={item}
                onOpen={onOpen}
                selectable={batchEnabled}
                selected={selectedIds.has(item.scenario_id)}
                onToggleSelect={toggleScenario}
              />
            ))}
          </ul>
        </details>
      ))}

      <ConfirmDialog
        open={confirmOpen}
        title={`Zlecić serię ${selectedVisibleIds.length} testów?`}
        message={`${sharedBuildSummary} Wszystkie zadania zostaną przypięte do jednego commita (${effectiveReadiness.commitSha ? shortSha(effectiveReadiness.commitSha) : "origin/master"}).`}
        confirmLabel={`Uruchom (${selectedVisibleIds.length})`}
        onCancel={() => setConfirmOpen(false)}
        onConfirm={() => void executeBatchLaunch()}
      />
    </section>
  );
}
