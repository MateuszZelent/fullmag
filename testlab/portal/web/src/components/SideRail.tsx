import {
  Activity, CalendarClock, FileCode2, Files, FlaskConical, FolderTree, GitBranch, GitCommitHorizontal,
  Grid2X2, ListChecks, MonitorPlay, Search, Server, SlidersHorizontal, Workflow, type LucideIcon,
} from "lucide-react";
import { useRef } from "react";
import { useToolbarRovingFocus } from "../hooks/useToolbarRovingFocus";
import type { StudyLeftToolId, StudyRightToolId } from "../model/studyStudioModel";

export type LeftSectionId = "solver_headless" | "ui" | "matrix" | "suites" | "runs" | "schedules" | "environments";
export type RightSectionId = StudyRightToolId;

interface NavigationProps {
  collapsed: boolean;
  activeSection: LeftSectionId;
  pendingQueueCount?: number;
  impactedCount: number;
  onSelectSection: (section: LeftSectionId) => void;
}

const sections: readonly {
  label: string;
  links: readonly [LeftSectionId, string, LucideIcon][];
}[] = [
  { label: "Katalog", links: [
    ["solver_headless", "Badania i testy", FlaskConical],
    ["ui", "Testy interfejsu", MonitorPlay],
    ["matrix", "Macierz regresji", Grid2X2],
  ] },
  { label: "Wykonanie", links: [
    ["runs", "Uruchomienia", ListChecks],
    ["suites", "Zestawy i potoki", Workflow],
    ["schedules", "Harmonogramy", CalendarClock],
    ["environments", "Środowiska", Server],
  ] },
];

export function Navigation(props: NavigationProps) {
  return (
    <nav className="tl-navigation" aria-label="Nawigacja główna" data-testid="left-side-rail"
      data-collapsed={props.collapsed || undefined}>
      {sections.map(group => (
        <div className="tl-navigation-group" key={group.label}>
          <h2>{group.label}</h2>
          {group.links.map(([id, label, Icon]) => {
            const count = id === "runs" ? props.pendingQueueCount : id === "matrix" ? props.impactedCount : null;
            const title = count ? label + " · " + count + (id === "runs" ? " w kolejce" : " do powtórzenia") : label;
            return (
              <button type="button" key={id} title={title} aria-label={title} data-testid={"left-rail-" + id}
                aria-current={props.activeSection === id ? "page" : undefined}
                onClick={() => props.onSelectSection(id)}>
                <Icon size={18} aria-hidden="true" />
                <span>{label}</span>
                {Boolean(count) && <span className="tl-nav-count" data-warn={id === "matrix" || undefined}>{count}</span>}
              </button>
            );
          })}
        </div>
      ))}
    </nav>
  );
}

const studioTools: readonly [StudyLeftToolId, string, LucideIcon][] = [
  ["tree", "Drzewo badania", FolderTree],
  ["files", "Pliki", Files],
  ["campaigns", "Kampanie", GitBranch],
  ["catalog", "Zmień scenariusz", Search],
];

export function StudioTools({ active, physical, onSelect }: {
  active: StudyLeftToolId; physical: boolean; onSelect: (id: StudyLeftToolId) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const onKeyDown = useToolbarRovingFocus(ref, { orientation: "horizontal", deps: [physical, active] });
  return (
    <div role="toolbar" ref={ref} onKeyDown={onKeyDown}
      className="tl-panel-tools" aria-label="Nawigacja badania">
      {studioTools.map(([id, label, Icon]) => id !== "campaigns" || physical ? (
        <button type="button" key={id} className="tl-icon-btn" title={label} aria-label={label}
          aria-pressed={id === active} data-testid={"study-tool-" + id} onClick={() => onSelect(id)}>
          <Icon size={17} aria-hidden="true" />
        </button>
      ) : null)}
    </div>
  );
}

const rightTools: readonly [RightSectionId, string, LucideIcon][] = [
  ["details", "Szczegóły", SlidersHorizontal],
  ["revision", "Cel uruchomienia", GitCommitHorizontal],
  ["versions", "Wersje", GitBranch],
  ["contract", "Kontrakt", FileCode2],
  ["telemetry", "Telemetria", Activity],
];

export function InspectorTools({ active, studio, onSelect }: {
  active: RightSectionId; studio: boolean; onSelect: (section: RightSectionId) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const onKeyDown = useToolbarRovingFocus(ref, { orientation: "horizontal", deps: [studio, active] });
  return (
    <div role="toolbar" ref={ref} onKeyDown={onKeyDown}
      className="tl-panel-tools" aria-label="Zakres inspektora" data-testid="right-side-rail">
      {rightTools.map(([id, label, Icon]) => !studio && (id === "versions" || id === "revision") ? null : (
        <button type="button" key={id} className="tl-icon-btn" title={label} aria-label={label}
          aria-pressed={id === active} onClick={() => onSelect(id)}>
          <Icon size={17} aria-hidden="true" />
        </button>
      ))}
    </div>
  );
}
