import {
  Activity,
  ArrowLeft,
  Box,
  ChevronDown,
  ChevronRight,
  Cpu,
  FileCode2,
  Files,
  FlaskConical,
  FolderGit2,
  GitBranch,
  History,
  ListChecks,
  Network,
  Play,
  Search,
  SlidersHorizontal,
  TrendingDown,
} from "lucide-react";
import { useMemo, useState } from "react";

import type {
  ComparisonCampaignRecord,
  ScenarioDetailRecord,
  ScenarioRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import type { StudyLiveScriptDraft } from "../model/studyDefinitionDraft";
import {
  buildStudyTreeGroups,
  formatPolishCount,
  isSameStudyFocus,
  type StudyLeftToolId,
  type StudyNodeFocus,
  type StudyTreeItem,
} from "../model/studyStudioModel";
import { isPhysicalSolverStudy } from "../model/v3Helpers";
import { StudyRunPages, type StudyRuns } from "./StudyRunPages";
import { FreshnessBadge } from "./FreshnessBadge";

export interface StudyTreePanelProps {
  readonly activeTool: StudyLeftToolId;
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly focus: StudyNodeFocus;
  readonly liveDraft?: StudyLiveScriptDraft | null;
  readonly campaigns: readonly ComparisonCampaignRecord[];
  readonly activeCampaignId: string | null;
  readonly studyRuns: StudyRuns;
  readonly allScenarios: readonly ScenarioRecord[];
  readonly oracleStatus?: "ready" | "running" | "missing" | null;
  readonly onSelectFocus: (focus: StudyNodeFocus) => void;
  readonly onSelectCampaign: (campaignId: string) => void;
  readonly onSelectRun: (labRunId: string) => void;
  readonly onSelectScenario: (scenarioId: string) => void;
  readonly onBackToCatalog: () => void;
  readonly onQuickLaunchVariants?: () => void;
}

function readOnlyTreeItem(item: StudyTreeItem): StudyTreeItem | null {
  switch (item.focus.kind) {
    case "script_fem": return null;
    case "oracle": return {
      ...item, sublabel: "Wartości końcowe", badge: item.statusDot === "muted" ? undefined : item.badge,
    };
    case "criteria": return { ...item, sublabel: "Wzorce, atol / rtol" };
    case "variants": return { ...item, sublabel: "Zapisana konfiguracja" };
    default: return item;
  }
}

function renderTreeIcon(icon: StudyTreeItem["icon"]) {
  switch (icon) {
    case "mx3":
      return <FileCode2 size={14} aria-hidden="true" style={{ color: "var(--fm-warning, #f9e2af)" }} />;
    case "fdm":
    case "python":
      return <Cpu size={14} aria-hidden="true" style={{ color: "var(--fm-hue-physics)" }} />;
    case "fem":
      return <Box size={14} aria-hidden="true" style={{ color: "var(--fm-hue-geometry)" }} />;
    case "oracle":
      return <FlaskConical size={14} aria-hidden="true" style={{ color: "var(--fm-warning, #f9e2af)" }} />;
    case "criteria":
      return <ListChecks size={14} aria-hidden="true" style={{ color: "var(--fm-success, #a6e3a1)" }} />;
    case "variants":
      return <SlidersHorizontal size={14} aria-hidden="true" style={{ color: "var(--fm-hue-physics)" }} />;
    case "dag":
      return <Network size={14} aria-hidden="true" style={{ color: "var(--fm-accent)" }} />;
    case "dag-node":
      return null;
    case "results":
      return <Activity size={14} aria-hidden="true" style={{ color: "var(--fm-accent)" }} />;
    case "convergence":
      return <TrendingDown size={14} aria-hidden="true" style={{ color: "var(--fm-success, #a6e3a1)" }} />;
    case "history":
      return <History size={14} aria-hidden="true" style={{ color: "var(--fm-text-secondary)" }} />;
    case "overview":
      return <FolderGit2 size={14} aria-hidden="true" style={{ color: "var(--fm-hue-geometry)" }} />;
    case "assertions":
      return <ListChecks size={14} aria-hidden="true" style={{ color: "var(--fm-success, #a6e3a1)" }} />;
    case "yaml":
    case "file":
    default:
      return <Files size={14} aria-hidden="true" style={{ color: "var(--fm-text-secondary)" }} />;
  }
}

export function StudyTreePanel(props: StudyTreePanelProps) {
  const readOnly = usePortalReadOnly();
  const { scenario, version, focus, activeTool } = props;
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [quickFilter, setQuickFilter] = useState("");

  const activeCampaign = useMemo(
    () =>
      props.campaigns.find((c) => c.campaign_id === props.activeCampaignId) ??
      props.campaigns[0] ??
      null,
    [props.campaigns, props.activeCampaignId],
  );

  const treeGroups = useMemo(
    () =>
      buildStudyTreeGroups({
        scenario,
        version,
        liveDraft: props.liveDraft,
        activeCampaign,
        oracleStatus: props.oracleStatus,
      }),
    [scenario, version, props.liveDraft, activeCampaign, props.oracleStatus],
  );

  const isPhysical = isPhysicalSolverStudy(scenario);
  const draftMatches = props.liveDraft?.versionId === version.version_id;
  const dirtyFiles = draftMatches ? props.liveDraft?.dirtyFiles ?? {} : {};
  const hasUnsaved = Boolean(
    draftMatches &&
      (props.liveDraft?.assertionsDirty || Object.values(dirtyFiles).some(Boolean)),
  );

  const packageFileList = useMemo(() => {
    const set = new Set<string>(version.package_files ?? []);
    if (draftMatches && props.liveDraft?.mx3Source != null) set.add("reference.mx3");
    if (version.entrypoint) set.add(version.entrypoint);
    return Array.from(set);
  }, [version.package_files, version.entrypoint, draftMatches, props.liveDraft?.mx3Source]);

  const filteredScenarios = useMemo(() => {
    const q = quickFilter.trim().toLowerCase();
    const list = props.allScenarios.filter((s) => s.mode === scenario.mode);
    if (!q) return list;
    return list.filter(
      (s) =>
        s.title.toLowerCase().includes(q) ||
        s.scenario_id.toLowerCase().includes(q) ||
        (s.study_family ?? "").toLowerCase().includes(q),
    );
  }, [props.allScenarios, quickFilter, scenario.mode]);

  const toggleGroup = (id: string) => {
    setCollapsedGroups((prev) => ({ ...prev, [id]: !prev[id] }));
  };

  return (
    <div
      className="fm-explorer tl-studio-tree"
      data-testid="study-tree-panel"
      data-tool={activeTool}
    >
      {/* Sticky Study Mode Back-to-Catalog & Identity Header */}
      <div className="tl-studio-tree__head">
        <div className="tl-studio-tree__nav-row">
          <button
            type="button"
            className="tl-studio-back-btn"
            onClick={props.onBackToCatalog}
            data-testid="study-back-to-catalog-btn"
          >
            <ArrowLeft size={13} aria-hidden="true" />
            <span>Katalog badań</span>
          </button>
          <span className="tl-pill tl-pill--mono" title={version.version_id}>
            v{version.version_number}
          </span>
        </div>

        <div className="tl-studio-tree__identity">
          <div className="tl-studio-tree__title" title={version.manifest.title}>
            {version.manifest.title}
          </div>
          <div className="tl-studio-tree__meta">
            <span className="tl-mono">{scenario.scenario_id}</span>
            {hasUnsaved ? (
              <span className="tl-pill tl-pill--warn" style={{ fontSize: 10 }}>
                niezapisane
              </span>
            ) : null}
          </div>
        </div>
      </div>

      {/* Tool 1: Hierarchical Measurement & Model Tree */}
      {activeTool === "tree" ? (
        <>
        <nav
          className="tl-nav-list tl-studio-tree__body"
          aria-label="Drzewo badania i pomiarów"
          data-testid="study-measurement-tree"
        >
          {treeGroups.map((group) => {
            const isCollapsed = Boolean(collapsedGroups[group.id]);
            return (
              <div key={group.id} className="tl-tree-group">
                <button
                  type="button"
                  className="tl-tree-group__head"
                  aria-expanded={!isCollapsed}
                  onClick={() => toggleGroup(group.id)}
                >
                  {isCollapsed ? (
                    <ChevronRight size={12} aria-hidden="true" />
                  ) : (
                    <ChevronDown size={12} aria-hidden="true" />
                  )}
                  <span>{readOnly && group.id === "variants" ? "3. Warianty" : group.label}</span>
                </button>

                {!isCollapsed ? (
                  <div className="tl-tree-group__items">
                    {group.items.map((entry) => {
                      const item = readOnly ? readOnlyTreeItem(entry) : entry;
                      if (!item) return null;
                      const active = isSameStudyFocus(focus, item.focus);
                      return (
                        <button
                          key={item.id}
                          type="button"
                          className={`tl-tree-item ${item.indent ? "tl-tree-item--indent" : ""}`}
                          data-active={active ? "true" : "false"}
                          aria-current={active ? "page" : undefined}
                          onClick={() => props.onSelectFocus(item.focus)}
                          data-testid={`study-tree-item-${item.id}`}
                          title={item.sublabel ? `${item.label} — ${item.sublabel}` : item.label}
                        >
                          <span className="tl-tree-item__lead">
                            {item.statusDot ? (
                              <span
                                className={`tl-status-dot tl-status-dot--${item.statusDot}`}
                                aria-hidden="true"
                              />
                            ) : null}
                            {renderTreeIcon(item.icon)}
                          </span>
                          <span className="tl-tree-item__copy">
                            <span className="tl-tree-item__label">{item.label}</span>
                            {item.sublabel ? (
                              <span className="tl-tree-item__sub">{item.sublabel}</span>
                            ) : null}
                          </span>
                          {item.badge ? (
                            <span
                              className={`tl-pill ${
                                item.badgeTone && item.badgeTone !== "default"
                                  ? `tl-pill--${item.badgeTone}`
                                  : ""
                              } tl-tree-item__badge`}
                            >
                              {item.badge}
                            </span>
                          ) : null}
                        </button>
                      );
                    })}
                  </div>
                ) : null}
              </div>
            );
          })}
        </nav>
        {!readOnly && isPhysical && props.onQuickLaunchVariants ? (
          <div className="tl-studio-tree__footer-cta">
            <button
              type="button"
              className="fm-button fm-button--primary"
              style={{ width: "100%", justifyContent: "center", fontSize: 12 }}
              onClick={props.onQuickLaunchVariants}
              data-testid="study-tree-launch-cta"
            >
              <Play size={13} aria-hidden="true" />
              <span>Skonfiguruj i uruchom kampanię</span>
            </button>
          </div>
        ) : null}
        </>
      ) : activeTool === "files" ? (
        /* Tool 2: Package Files Explorer */
        <div className="tl-nav-list tl-studio-tree__body" data-testid="study-files-panel">
          <div className="tl-tree-group__label-static">
            Pliki pakietu ({packageFileList.length})
          </div>
          <div className="tl-tree-group__items">
            {packageFileList.map((relPath) => {
              const targetFocus: StudyNodeFocus =
                isPhysical && relPath === "reference.mx3"
                  ? { kind: "source_mx3" }
                  : relPath === version.entrypoint
                    ? { kind: "script_base" }
                    : { kind: "file", path: relPath };
              const active = isSameStudyFocus(focus, targetFocus);
              const isDirty = Boolean(dirtyFiles[relPath]);
              return (
                <button
                  key={relPath}
                  type="button"
                  className="tl-tree-item"
                  data-active={active ? "true" : "false"}
                  onClick={() => props.onSelectFocus(targetFocus)}
                  data-testid={`study-file-item-${relPath}`}
                >
                  <span className="tl-tree-item__lead">
                    {isPhysical && relPath.endsWith(".mx3") ? (
                      <FileCode2 size={14} style={{ color: "var(--fm-warning, #f9e2af)" }} aria-hidden="true" />
                    ) : isPhysical && relPath.endsWith(".py") ? (
                      <Cpu size={14} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
                    ) : (
                      <Files size={14} style={{ color: "var(--fm-text-secondary)" }} aria-hidden="true" />
                    )}
                  </span>
                  <span className="tl-tree-item__copy">
                    <span className="tl-tree-item__label tl-mono">{relPath}</span>
                    <span className="tl-tree-item__sub">
                      {isPhysical && relPath === "reference.mx3"
                        ? "Wejściowy skrypt MuMax3"
                        : relPath === version.entrypoint
                          ? scenario.mode === "ui" ? "Test Playwright" : "Skrypt bazowy"
                          : relPath === "scenario.yaml"
                            ? "Manifest generowany automatycznie"
                            : "Plik towarzyszący"}
                    </span>
                  </span>
                  {isDirty ? <span className="tl-pill tl-pill--warn">●</span> : null}
                </button>
              );
            })}

            {!readOnly && isPhysical && version.entrypoint.endsWith(".py") ? (
              <button
                type="button"
                className="tl-tree-item"
                data-active={focus.kind === "script_fem" ? "true" : "false"}
                onClick={() => props.onSelectFocus({ kind: "script_fem" })}
                data-testid="study-file-item-fem-preview"
              >
                <span className="tl-tree-item__lead">
                  <Box size={14} style={{ color: "var(--fm-hue-geometry)" }} aria-hidden="true" />
                </span>
                <span className="tl-tree-item__copy">
                  <span className="tl-tree-item__label tl-mono">variants/fem.py</span>
                  <span className="tl-tree-item__sub">Podgląd na żywo (FEM automesh)</span>
                </span>
                <span className="tl-pill tl-pill--ui">auto</span>
              </button>
            ) : null}
          </div>
        </div>
      ) : activeTool === "campaigns" ? (
        /* Tool 3: Study Campaigns & Runs List */
        <div className="tl-nav-list tl-studio-tree__body" data-testid="study-campaigns-panel">
          <div className="tl-tree-group__label-static">
            Kampanie ({props.campaigns.length})
          </div>
          {props.campaigns.length === 0 ? (
            <div className="tl-studio-empty-hint">
              Brak kampanii dla tego badania. Wybierz warianty FDM/FEM i uruchom pierwszą serię.
            </div>
          ) : (
            <div className="tl-tree-group__items">
              {props.campaigns.map((camp) => {
                const selected = camp.campaign_id === activeCampaign?.campaign_id;
                const ex = camp.execution_summary;
                const tone =
                  ex.failed > 0
                    ? "danger"
                    : ex.running > 0 || ex.queued > 0
                      ? "warn"
                      : ex.completed > 0
                        ? "ok"
                        : "default";
                return (
                  <button
                    key={camp.campaign_id}
                    type="button"
                    className="tl-tree-item"
                    data-active={selected && focus.kind === "dag" ? "true" : "false"}
                    onClick={() => {
                      props.onSelectCampaign(camp.campaign_id);
                      props.onSelectFocus({ kind: "dag", nodeId: null });
                    }}
                    data-testid={`study-campaign-item-${camp.campaign_id}`}
                  >
                    <span className="tl-tree-item__lead">
                      <GitBranch size={13} aria-hidden="true" />
                    </span>
                    <span className="tl-tree-item__copy">
                      <span className="tl-tree-item__label">{camp.title}</span>
                      <span className="tl-tree-item__sub tl-mono">
                        {camp.target_commit_sha ? camp.target_commit_sha.slice(0, 8) : camp.campaign_id.slice(0, 12)} ·{" "}
                        {formatPolishCount(ex.total, ["zadanie", "zadania", "zadań"])}
                      </span>
                    </span>
                    <span className={`tl-pill ${tone !== "default" ? `tl-pill--${tone}` : ""}`}>
                      {ex.completed}/{ex.total}
                    </span>
                  </button>
                );
              })}
            </div>
          )}

          <div className="tl-tree-group__label-static" style={{ marginTop: 12 }}>
            Uruchomienia wersji {version.version_number}
          </div>
          <StudyRunPages page={props.studyRuns} />
          {!props.studyRuns.pending && !props.studyRuns.error && !props.studyRuns.runs.length ? (
            <div className="tl-studio-empty-hint">Brak pojedynczych uruchomień.</div>
          ) : (
            <div className="tl-tree-group__items">
              {props.studyRuns.runs.map((run) => {
                const dot =
                  run.verdict === "passed"
                    ? "ok"
                    : run.verdict === "failed" || run.verdict === "infra_error" || run.verdict === "timed_out"
                      ? "danger"
                      : run.status === "running"
                        ? "running"
                        : "queued";
                return (
                  <button
                    key={run.lab_run_id}
                    type="button"
                    className="tl-tree-item"
                    onClick={() => props.onSelectRun(run.lab_run_id)}
                  >
                    <span className="tl-tree-item__lead">
                      <span className={`tl-status-dot tl-status-dot--${dot}`} aria-hidden="true" />
                    </span>
                    <span className="tl-tree-item__copy">
                      <span className="tl-tree-item__label tl-mono">{run.lab_run_id}</span>
                      <span className="tl-tree-item__sub">
                        {run.requested_profile} · {run.verdict ?? run.status}
                      </span>
                    </span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      ) : (
        /* Tool 4: Quick Study Switcher inside Study Studio */
        <div className="tl-studio-tree__body tl-studio-switcher" data-testid="study-quick-switcher">
          <search className="fm-explorer-filter" aria-label="Przełącz na inne badanie">
            <Search size={13} className="fm-explorer-filter__search-icon" aria-hidden="true" />
            <input
              type="search"
              placeholder="Przełącz na inne badanie…"
              aria-label="Przełącz na inne badanie"
              value={quickFilter}
              onChange={(e) => setQuickFilter(e.target.value)}
            />
          </search>
          <div className="tl-nav-list" style={{ paddingTop: 0 }}>
            {filteredScenarios.map((sc) => (
              <button
                key={sc.scenario_id}
                type="button"
                className="tl-nav-card"
                data-selected={sc.scenario_id === scenario.scenario_id ? "true" : "false"}
                onClick={() => props.onSelectScenario(sc.scenario_id)}
              >
                <div className="tl-nav-card__top">
                  <span className="tl-nav-card__title">{sc.title}</span>
                  <span className="tl-pill tl-pill--mono">v{sc.latest_version_number}</span>
                </div>
                <span className="tl-nav-card__id">{sc.scenario_id}</span>
                <div className="tl-nav-card__meta">
                  <FreshnessBadge freshness={sc.freshness} variant="pill" />
                  {sc.source_kind ? (
                    <span className="tl-pill tl-pill--solver tl-pill--mono">
                      {sc.source_kind.toUpperCase()}
                    </span>
                  ) : null}
                </div>
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
