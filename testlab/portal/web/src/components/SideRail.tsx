import {
  Activity,
  ArrowLeft,
  CalendarClock,
  Cpu,
  FileCode2,
  Files,
  FolderTree,
  GitBranch,
  GitCommitHorizontal,
  LayoutGrid,
  ListChecks,
  MonitorPlay,
  Search,
  Server,
  SlidersHorizontal,
  Workflow,
  type LucideIcon,
} from "lucide-react";
import { useRef } from "react";

import { useToolbarRovingFocus } from "../hooks/useToolbarRovingFocus";
import type { StudyLeftToolId, StudyRightToolId } from "../model/studyStudioModel";

export type LeftSectionId =
  | "solver_headless"
  | "ui"
  | "matrix"
  | "suites"
  | "runs"
  | "schedules"
  | "environments";

export type RightSectionId = StudyRightToolId;

interface RailItemDef<TId extends string> {
  readonly id: TId;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly tone?: "default" | "physics" | "ui";
  readonly badgeCount?: number;
  readonly badgeTone?: "accent" | "danger";
}

export interface LeftSideRailProps {
  readonly open: boolean;
  readonly activeSection: LeftSectionId;
  readonly pendingQueueCount: number;
  readonly impactedCount?: number;
  readonly onSelectSection: (section: LeftSectionId) => void;
  readonly studioMode?: boolean;
  readonly activeStudyTool?: StudyLeftToolId;
  readonly studyCampaignsCount?: number;
  readonly onSelectStudyTool?: (tool: StudyLeftToolId) => void;
  readonly onBackToCatalog?: () => void;
}

export function LeftSideRail({
  open,
  activeSection,
  pendingQueueCount,
  impactedCount = 0,
  onSelectSection,
  studioMode = false,
  activeStudyTool = "tree",
  studyCampaignsCount = 0,
  onSelectStudyTool,
  onBackToCatalog,
}: LeftSideRailProps) {
  const railRef = useRef<HTMLDivElement | null>(null);
  const onKeyDown = useToolbarRovingFocus(railRef, {
    orientation: "vertical",
    itemSelector: "button.fm-side-rail__item",
    deps: [activeSection, open, studioMode, activeStudyTool],
  });

  if (studioMode && onSelectStudyTool && onBackToCatalog) {
    const studyTools: readonly RailItemDef<StudyLeftToolId>[] = [
      { id: "tree", label: "Drzewo badania i pomiarów", icon: FolderTree, tone: "physics" },
      { id: "files", label: "Pliki pakietu (.mx3 / FDM / FEM)", icon: Files },
      {
        id: "campaigns",
        label: "Kampanie i przebiegi badania",
        icon: GitBranch,
        badgeCount: studyCampaignsCount > 0 ? studyCampaignsCount : undefined,
        badgeTone: "accent",
      },
      { id: "catalog", label: "Przełącz na inne badanie", icon: Search },
    ];

    const globalShortcuts: readonly RailItemDef<LeftSectionId>[] = [
      {
        id: "matrix",
        label: "Macierz regresji i świeżość",
        icon: LayoutGrid,
        badgeCount: impactedCount > 0 ? impactedCount : undefined,
        badgeTone: "danger",
      },
      {
        id: "runs",
        label: "Globalna kolejka uruchomień",
        icon: ListChecks,
        badgeCount: pendingQueueCount > 0 ? pendingQueueCount : undefined,
        badgeTone: "accent",
      },
      { id: "environments", label: "Środowiska i workery", icon: Server },
    ];

    return (
      <div
        ref={railRef}
        role="toolbar"
        aria-orientation="vertical"
        aria-label="Narzędzia otwartego badania FullMagValid"
        className="fm-side-rail"
        data-side="left"
        data-open={open ? "true" : "false"}
        data-studio-mode="true"
        data-testid="left-side-rail"
        onKeyDown={onKeyDown}
      >
        <div className="fm-side-rail__zone" data-rail-zone={1}>
          <button
            type="button"
            className="fm-side-rail__item"
            aria-label="Wróć do katalogu badań"
            title="Wróć do katalogu badań"
            data-rail-item="back-catalog"
            data-testid="rail-left-back-catalog"
            onClick={onBackToCatalog}
          >
            <ArrowLeft size={18} strokeWidth={1.85} aria-hidden="true" />
            <span className="sr-only">Wróć do katalogu badań</span>
          </button>
        </div>

        <div className="fm-side-rail__zone" data-rail-zone={2}>
          <hr className="fm-rail-sep" />
          {studyTools.map((item) => {
            const Icon = item.icon;
            const active = activeStudyTool === item.id;
            const pressed = open && active;
            const accessibleLabel = item.badgeCount
              ? `${item.label} (${item.badgeCount})`
              : item.label;

            return (
              <button
                key={item.id}
                type="button"
                className="fm-side-rail__item"
                aria-label={accessibleLabel}
                aria-pressed={pressed}
                data-active={active ? "true" : "false"}
                data-rail-item={`study-${item.id}`}
                data-rail-tone={item.tone ?? "default"}
                data-testid={`rail-study-${item.id}`}
                title={`${item.label}${pressed ? " (kliknij ponownie, aby zwinąć panel)" : ""}`}
                onClick={() => onSelectStudyTool(item.id)}
              >
                <Icon size={18} strokeWidth={1.75} aria-hidden="true" />
                {item.badgeCount ? (
                  <span className="tl-rail-count-badge" aria-hidden="true">
                    {item.badgeCount > 99 ? "99+" : item.badgeCount}
                  </span>
                ) : null}
                <span className="sr-only">{accessibleLabel}</span>
              </button>
            );
          })}
        </div>

        <div className="fm-side-rail__zone" data-rail-zone={3} style={{ marginTop: "auto" }}>
          <hr className="fm-rail-sep" />
          {globalShortcuts.map((item) => {
            const Icon = item.icon;
            const accessibleLabel = item.badgeCount
              ? `${item.label} (${item.badgeCount})`
              : item.label;
            return (
              <button
                key={item.id}
                type="button"
                className="fm-side-rail__item"
                aria-label={accessibleLabel}
                data-active="false"
                data-rail-item={item.id}
                data-testid={`rail-left-${item.id}`}
                title={item.label}
                onClick={() => onSelectSection(item.id)}
              >
                <Icon size={17} strokeWidth={1.7} aria-hidden="true" />
                {item.badgeCount ? (
                  <span
                    className={`tl-rail-count-badge ${
                      item.badgeTone === "danger" ? "tl-rail-count-badge--danger" : ""
                    }`}
                    aria-hidden="true"
                  >
                    {item.badgeCount > 99 ? "99+" : item.badgeCount}
                  </span>
                ) : null}
                <span className="sr-only">{accessibleLabel}</span>
              </button>
            );
          })}
        </div>
      </div>
    );
  }

  // Two equal top-level TestLab modes in Zone 1 as mandated by the v3.2 specification.
  const primaryModes: readonly RailItemDef<LeftSectionId>[] = [
    {
      id: "solver_headless",
      label: "Solvery bez UI",
      icon: Cpu,
      tone: "physics",
    },
    {
      id: "ui",
      label: "UI i solvery przez UI",
      icon: MonitorPlay,
      tone: "ui",
    },
  ];

  const secondaryViews: readonly RailItemDef<LeftSectionId>[] = [
    {
      id: "matrix",
      label: "Macierz regresji i świeżość",
      icon: LayoutGrid,
      badgeCount: impactedCount > 0 ? impactedCount : undefined,
      badgeTone: "danger",
    },
    { id: "suites", label: "Zestawy i pipeline’y", icon: Workflow },
    {
      id: "runs",
      label: "Uruchomienia",
      icon: ListChecks,
      badgeCount: pendingQueueCount > 0 ? pendingQueueCount : undefined,
      badgeTone: "accent",
    },
    { id: "schedules", label: "Harmonogramy", icon: CalendarClock },
    { id: "environments", label: "Środowiska", icon: Server },
  ];

  const zones = [primaryModes, secondaryViews];

  return (
    <div
      ref={railRef}
      role="toolbar"
      aria-orientation="vertical"
      aria-label="Główna listwa nawigacji FullMagValid"
      className="fm-side-rail"
      data-side="left"
      data-open={open ? "true" : "false"}
      data-studio-mode="false"
      data-testid="left-side-rail"
      onKeyDown={onKeyDown}
    >
      {zones.map((zone, zoneIdx) => (
        <div
          key={`left-zone-${zoneIdx}`}
          className="fm-side-rail__zone"
          data-rail-zone={zoneIdx + 1}
        >
          {zoneIdx > 0 ? <hr className="fm-rail-sep" /> : null}
          {zone.map((item) => {
            const Icon = item.icon;
            const active = activeSection === item.id;
            const pressed = open && active;
            const accessibleLabel = item.badgeCount
              ? item.badgeTone === "danger"
                ? `${item.label} (${item.badgeCount} wymagających powtórzenia)`
                : `${item.label} (${item.badgeCount} oczekujących)`
              : item.label;

            return (
              <button
                key={item.id}
                type="button"
                className="fm-side-rail__item"
                aria-label={accessibleLabel}
                aria-pressed={pressed}
                data-active={active ? "true" : "false"}
                data-rail-item={item.id}
                data-rail-tone={item.tone ?? "default"}
                data-testid={`rail-left-${item.id}`}
                title={`${item.label}${pressed ? " (kliknij ponownie, aby zwinąć panel)" : ""}`}
                onClick={() => onSelectSection(item.id)}
              >
                <Icon size={18} strokeWidth={1.75} aria-hidden="true" />
                {item.badgeCount ? (
                  <span
                    className={`tl-rail-count-badge ${
                      item.badgeTone === "danger" ? "tl-rail-count-badge--danger" : ""
                    }`}
                    aria-hidden="true"
                  >
                    {item.badgeCount > 99 ? "99+" : item.badgeCount}
                  </span>
                ) : null}
                <span className="sr-only">{accessibleLabel}</span>
              </button>
            );
          })}
        </div>
      ))}
    </div>
  );
}

export interface RightSideRailProps {
  readonly open: boolean;
  readonly activeSection: RightSectionId;
  readonly onSelectSection: (section: RightSectionId) => void;
  readonly studioMode?: boolean;
}

export function RightSideRail({
  open,
  activeSection,
  onSelectSection,
  studioMode = false,
}: RightSideRailProps) {
  const railRef = useRef<HTMLDivElement | null>(null);
  const onKeyDown = useToolbarRovingFocus(railRef, {
    orientation: "vertical",
    itemSelector: "button.fm-side-rail__item",
    deps: [activeSection, open, studioMode],
  });

  const items: readonly RailItemDef<RightSectionId>[] = studioMode
    ? [
        { id: "details", label: "Inspektor kontekstowy", icon: SlidersHorizontal, tone: "physics" },
        { id: "revision", label: "Cel rewizji i wykonanie", icon: GitCommitHorizontal },
        { id: "versions", label: "Wersje i historia definicji", icon: GitBranch },
        { id: "telemetry", label: "Telemetria CPU/GPU", icon: Activity },
        { id: "contract", label: "Kontrakt testlab/v1", icon: FileCode2 },
      ]
    : [
        { id: "details", label: "Szczegóły", icon: SlidersHorizontal },
        { id: "revision", label: "Cel rewizji", icon: GitCommitHorizontal },
        { id: "versions", label: "Wersje", icon: GitBranch },
        { id: "contract", label: "Kontrakt testlab/v1", icon: FileCode2 },
        { id: "telemetry", label: "Telemetria i zasoby", icon: Activity },
      ];

  return (
    <div
      ref={railRef}
      role="toolbar"
      aria-orientation="vertical"
      aria-label="Listwa panelu szczegółów FullMagValid"
      className="fm-side-rail"
      data-side="right"
      data-open={open ? "true" : "false"}
      data-studio-mode={studioMode ? "true" : "false"}
      data-testid="right-side-rail"
      onKeyDown={onKeyDown}
    >
      <div className="fm-side-rail__zone" data-rail-zone={1}>
        {items.map((item) => {
          const Icon = item.icon;
          const active = activeSection === item.id;
          const pressed = open && active;
          return (
            <button
              key={item.id}
              type="button"
              className="fm-side-rail__item"
              aria-label={item.label}
              aria-pressed={pressed}
              data-active={active ? "true" : "false"}
              data-rail-item={item.id}
              data-rail-tone={item.tone ?? "default"}
              data-testid={`rail-right-${item.id}`}
              title={`${item.label}${pressed ? " (kliknij ponownie, aby zwinąć panel)" : ""}`}
              onClick={() => onSelectSection(item.id)}
            >
              <Icon size={18} strokeWidth={1.75} aria-hidden="true" />
              <span className="sr-only">{item.label}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}
