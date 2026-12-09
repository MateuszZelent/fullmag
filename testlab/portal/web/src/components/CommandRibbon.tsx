import {
  ChevronDown,
  ChevronUp,
  Cpu,
  FileCode2,
  FilePlus2,
  Layers,
  LayoutGrid,
  ListChecks,
  MonitorPlay,
  PanelBottom,
  PanelLeft,
  PanelRight,
  Play,
  RefreshCw,
  Server,
} from "lucide-react";

import type { ScenarioMode, UiScope } from "@testlab/contracts";
import type { LeftSectionId } from "./SideRail";

export type RibbonTabId = "scenarios" | "runs" | "suites" | "environments";

export interface CommandRibbonProps {
  readonly activeTab: RibbonTabId;
  readonly onSelectTab: (tab: RibbonTabId) => void;
  readonly expanded: boolean;
  readonly onToggleExpanded: () => void;
  readonly activeMode: ScenarioMode;
  readonly leftOpen: boolean;
  readonly rightOpen: boolean;
  readonly bottomExpanded: boolean;
  readonly hasSelectedScenario: boolean;
  readonly queueing?: boolean;
  readonly onNewDraft: (mode: ScenarioMode, uiScope?: UiScope) => void;
  readonly onEditAsNewVersion: () => void;
  readonly onShowYaml: () => void;
  readonly onEnqueueSelected: () => void;
  readonly onRefresh: () => void;
  readonly onToggleLeftPanel: () => void;
  readonly onToggleRightPanel: () => void;
  readonly onToggleBottomDock: () => void;
  readonly onSelectSection: (section: LeftSectionId) => void;
}

const RIBBON_TABS: readonly { id: RibbonTabId; label: string }[] = [
  { id: "scenarios", label: "Scenariusze" },
  { id: "runs", label: "Kolejka i uruchomienia" },
  { id: "suites", label: "Zestawy i pipeline’y" },
  { id: "environments", label: "Środowiska" },
];

export function CommandRibbon(props: CommandRibbonProps) {
  return (
    <section
      className="fm-slot"
      data-slot-id="ribbon"
      aria-label="Pasek poleceń FullMagValid"
    >
      <div
        className="fm-ribbon"
        data-expanded={props.expanded ? "true" : "false"}
      >
        <div className="fm-ribbon__tabbar">
          <div className="fm-ribbon__tabs" role="tablist" aria-label="Konteksty FullMagValid">
            {RIBBON_TABS.map((tab) => (
              <button
                key={tab.id}
                type="button"
                role="tab"
                className="fm-ribbon__tab"
                aria-selected={props.activeTab === tab.id}
                data-active={props.activeTab === tab.id ? "true" : "false"}
                onClick={() => {
                  props.onSelectTab(tab.id);
                  if (!props.expanded) props.onToggleExpanded();
                }}
              >
                {tab.label}
              </button>
            ))}
          </div>

          <button
            type="button"
            className="tl-ribbon-collapse-btn"
            aria-label={props.expanded ? "Zwiń pasek poleceń" : "Rozwiń pasek poleceń"}
            title={props.expanded ? "Zwiń pasek poleceń (Ctrl+F1)" : "Rozwiń pasek poleceń (Ctrl+F1)"}
            onClick={props.onToggleExpanded}
          >
            {props.expanded ? <ChevronUp size={15} aria-hidden="true" /> : <ChevronDown size={15} aria-hidden="true" />}
          </button>
        </div>

        {props.expanded ? (
          <div className="fm-ribbon__groups">
            {props.activeTab === "scenarios" ? (
              <>
                <div className="fm-ribbon-group" data-tone="authoring">
                  <div className="fm-ribbon-group__actions">
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      data-active={props.activeMode === "solver_headless"}
                      onClick={() => props.onNewDraft("solver_headless")}
                    >
                      <Cpu size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">Solver bez UI</span>
                    </button>
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      onClick={() => props.onNewDraft("ui", "interface_only")}
                    >
                      <MonitorPlay size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">Samo UI</span>
                    </button>
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      onClick={() => props.onNewDraft("ui", "interface_and_solver")}
                    >
                      <Layers size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">UI + Solver</span>
                    </button>
                  </div>
                  <div className="fm-ribbon-group__label">
                    <span>Nowy szkic</span>
                  </div>
                </div>

                <div className="fm-ribbon-group" data-tone="compose">
                  <div className="fm-ribbon-group__actions">
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      disabled={!props.hasSelectedScenario}
                      onClick={props.onEditAsNewVersion}
                    >
                      <FilePlus2 size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">Nowa wersja</span>
                    </button>
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      disabled={!props.hasSelectedScenario}
                      onClick={props.onShowYaml}
                    >
                      <FileCode2 size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">Manifest YAML</span>
                    </button>
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      onClick={props.onRefresh}
                    >
                      <RefreshCw size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">Odśwież</span>
                    </button>
                  </div>
                  <div className="fm-ribbon-group__label">
                    <span>Karta i wersje</span>
                  </div>
                </div>

                <div className="fm-ribbon-group" data-tone="compute">
                  <div className="fm-ribbon-group__actions">
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      disabled={!props.hasSelectedScenario || Boolean(props.queueing)}
                      onClick={props.onEnqueueSelected}
                    >
                      <Play size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">
                        {props.queueing ? "Kolejkowanie…" : "Dodaj do kolejki"}
                      </span>
                    </button>
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      onClick={() => props.onSelectSection("runs")}
                    >
                      <ListChecks size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">Kolejka prób</span>
                    </button>
                    <button
                      type="button"
                      className="tl-ribbon-action-btn"
                      onClick={() => props.onSelectSection("matrix")}
                    >
                      <LayoutGrid size={18} aria-hidden="true" />
                      <span className="tl-ribbon-action-btn__label">Macierz</span>
                    </button>
                  </div>
                  <div className="fm-ribbon-group__label">
                    <span>Wykonanie</span>
                  </div>
                </div>
              </>
            ) : props.activeTab === "runs" ? (
              <div className="fm-ribbon-group" data-tone="compute">
                <div className="fm-ribbon-group__actions">
                  <button
                    type="button"
                    className="tl-ribbon-action-btn"
                    disabled={!props.hasSelectedScenario || Boolean(props.queueing)}
                    onClick={props.onEnqueueSelected}
                  >
                    <Play size={18} aria-hidden="true" />
                    <span className="tl-ribbon-action-btn__label">
                      {props.queueing ? "Kolejkowanie…" : "Zleć RUN"}
                    </span>
                  </button>
                  <button
                    type="button"
                    className="tl-ribbon-action-btn"
                    onClick={() => props.onSelectSection("runs")}
                  >
                    <ListChecks size={18} aria-hidden="true" />
                    <span className="tl-ribbon-action-btn__label">Lista uruchomień</span>
                  </button>
                  <button
                    type="button"
                    className="tl-ribbon-action-btn"
                    onClick={props.onRefresh}
                  >
                    <RefreshCw size={18} aria-hidden="true" />
                    <span className="tl-ribbon-action-btn__label">Odśwież kolejkę</span>
                  </button>
                </div>
                <div className="fm-ribbon-group__label">
                  <span>Trwała kolejka</span>
                </div>
              </div>
            ) : props.activeTab === "suites" ? (
              <div className="fm-ribbon-group" data-tone="compose">
                <div className="fm-ribbon-group__actions">
                  <button
                    type="button"
                    className="tl-ribbon-action-btn"
                    onClick={() => props.onSelectSection("suites")}
                  >
                    <Layers size={18} aria-hidden="true" />
                    <span className="tl-ribbon-action-btn__label">Zestawy</span>
                  </button>
                  <button
                    type="button"
                    className="tl-ribbon-action-btn"
                    onClick={() => props.onSelectSection("schedules")}
                  >
                    <ListChecks size={18} aria-hidden="true" />
                    <span className="tl-ribbon-action-btn__label">Harmonogramy</span>
                  </button>
                </div>
                <div className="fm-ribbon-group__label">
                  <span>Kampanie i bramki</span>
                </div>
              </div>
            ) : (
              <div className="fm-ribbon-group" data-tone="sync">
                <div className="fm-ribbon-group__actions">
                  <button
                    type="button"
                    className="tl-ribbon-action-btn"
                    onClick={() => props.onSelectSection("environments")}
                  >
                    <Server size={18} aria-hidden="true" />
                    <span className="tl-ribbon-action-btn__label">Cele i zasoby</span>
                  </button>
                  <button
                    type="button"
                    className="tl-ribbon-action-btn"
                    onClick={props.onRefresh}
                  >
                    <RefreshCw size={18} aria-hidden="true" />
                    <span className="tl-ribbon-action-btn__label">Odśwież status</span>
                  </button>
                </div>
                <div className="fm-ribbon-group__label">
                  <span>Rejestr środowisk</span>
                </div>
              </div>
            )}

            <div className="fm-ribbon-group" data-tone="selection">
              <div className="fm-ribbon-group__actions">
                <button
                  type="button"
                  className="tl-ribbon-action-btn"
                  data-active={props.leftOpen}
                  onClick={props.onToggleLeftPanel}
                >
                  <PanelLeft size={18} aria-hidden="true" />
                  <span className="tl-ribbon-action-btn__label">Lewy panel</span>
                </button>
                <button
                  type="button"
                  className="tl-ribbon-action-btn"
                  data-active={props.rightOpen}
                  onClick={props.onToggleRightPanel}
                >
                  <PanelRight size={18} aria-hidden="true" />
                  <span className="tl-ribbon-action-btn__label">Prawy panel</span>
                </button>
                <button
                  type="button"
                  className="tl-ribbon-action-btn"
                  data-active={props.bottomExpanded}
                  onClick={props.onToggleBottomDock}
                >
                  <PanelBottom size={18} aria-hidden="true" />
                  <span className="tl-ribbon-action-btn__label">Dolny dok</span>
                </button>
              </div>
              <div className="fm-ribbon-group__label">
                <span>Układ powłoki</span>
              </div>
            </div>
          </div>
        ) : null}
      </div>
    </section>
  );
}
