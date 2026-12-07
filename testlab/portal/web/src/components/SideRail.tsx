import {
  Activity,
  CalendarClock,
  Cpu,
  FileCode2,
  GitBranch,
  LayoutGrid,
  ListChecks,
  MonitorPlay,
  Server,
  SlidersHorizontal,
  Workflow,
  type LucideIcon,
} from "lucide-react";
import { useRef } from "react";

import { useToolbarRovingFocus } from "../hooks/useToolbarRovingFocus";

export type LeftSectionId =
  | "solver_headless"
  | "ui"
  | "matrix"
  | "suites"
  | "runs"
  | "schedules"
  | "environments";

export type RightSectionId = "details" | "versions" | "contract" | "telemetry";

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
}

export function LeftSideRail({
  open,
  activeSection,
  pendingQueueCount,
  impactedCount = 0,
  onSelectSection,
}: LeftSideRailProps) {
  const railRef = useRef<HTMLDivElement | null>(null);
  const onKeyDown = useToolbarRovingFocus(railRef, {
    orientation: "vertical",
    itemSelector: "button.fm-side-rail__item",
    deps: [activeSection, open],
  });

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
}

export function RightSideRail({
  open,
  activeSection,
  onSelectSection,
}: RightSideRailProps) {
  const railRef = useRef<HTMLDivElement | null>(null);
  const onKeyDown = useToolbarRovingFocus(railRef, {
    orientation: "vertical",
    itemSelector: "button.fm-side-rail__item",
    deps: [activeSection, open],
  });

  const items: readonly RailItemDef<RightSectionId>[] = [
    { id: "details", label: "Szczegóły", icon: SlidersHorizontal },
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
