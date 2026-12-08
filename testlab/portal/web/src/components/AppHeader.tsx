import {
  AlertOctagon,
  ArrowUpCircle,
  GitBranch,
  KeyRound,
  LogOut,
  Menu,
  Moon,
  Play,
  Plus,
  RefreshCw,
  Search,
  Square,
  Sun,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type {
  EnvironmentRecord,
  LabRunRecord,
  RemoteRefRecord,
  ScenarioMode,
} from "@testlab/contracts";
import type { AuthStatusResponse } from "../api/client";
import type { PortalTheme } from "../hooks/useTheme";
import { shortSha } from "../model/v2Helpers";
import type { LeftSectionId } from "./SideRail";

export interface AppHeaderProps {
  readonly environments: readonly EnvironmentRecord[];
  readonly selectedEnvironmentId: string;
  readonly onSelectEnvironment: (envId: string) => void;
  readonly activeMode: ScenarioMode;
  readonly canEnqueueSelected: boolean;
  readonly queueing?: boolean;
  readonly activeCancelableRun: LabRunRecord | null;
  readonly connected: boolean;
  readonly theme: PortalTheme;
  readonly ribbonExpanded: boolean;
  readonly leftOpen: boolean;
  readonly rightOpen: boolean;
  readonly bottomExpanded: boolean;
  readonly remoteMaster?: RemoteRefRecord | null;
  readonly impactedCount?: number;
  readonly syncingRemote?: boolean;
  readonly onSyncRemote?: () => void;
  readonly onNewDraft: (mode: ScenarioMode, uiScope?: "interface_only" | "interface_and_solver") => void;
  readonly onEnqueueSelected: () => void;
  readonly onCancelRun: (runId: string) => void;
  readonly onOpenCommandPalette: () => void;
  readonly onToggleTheme: () => void;
  readonly onToggleRibbon: () => void;
  readonly onToggleLeftPanel: () => void;
  readonly onToggleRightPanel: () => void;
  readonly onToggleBottomDock: () => void;
  readonly onRefresh: () => void;
  readonly onSelectSection: (section: LeftSectionId) => void;
  readonly authStatus?: AuthStatusResponse | null;
  readonly onOpenTokensModal?: () => void;
  readonly onOpenHubUpdateModal?: () => void;
  readonly hubUpdateAvailable?: boolean;
  readonly hubUpdateInProgress?: boolean;
  readonly onLogout?: () => void;
}

type MenuKey = "katalog" | "uruchomienia" | "widok" | "srodowiska" | "pomoc";
type OpenMenuId = MenuKey | "compact";

type MenuEntry =
  | {
      readonly kind: "action";
      readonly id: string;
      readonly label: string;
      readonly shortcut?: string;
      readonly disabled?: boolean;
      readonly onSelect: () => void;
    }
  | { readonly kind: "separator"; readonly id: string }
  | { readonly kind: "info"; readonly id: string; readonly label: string };

interface MenuGroupDef {
  readonly id: MenuKey;
  readonly label: string;
  readonly entries: readonly MenuEntry[];
}

export function AppHeader(props: AppHeaderProps) {
  const [openMenu, setOpenMenu] = useState<OpenMenuId | null>(null);
  const menubarRef = useRef<HTMLElement | null>(null);
  const compactMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!openMenu) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      const insideMenubar = menubarRef.current?.contains(target) ?? false;
      const insideCompact = compactMenuRef.current?.contains(target) ?? false;
      if (!insideMenubar && !insideCompact) {
        setOpenMenu(null);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpenMenu(null);
    };
    window.addEventListener("pointerdown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [openMenu]);

  const selectedEnv = props.environments.find(
    (env) => env.environment_id === props.selectedEnvironmentId,
  );

  const runAndClose = (fn: () => void) => {
    setOpenMenu(null);
    fn();
  };

  // Single menu definition shared by the wide menubar (>= 1100px) and the compact Menu dropdown (< 1100px).
  const menuGroups: readonly MenuGroupDef[] = [
    {
      id: "katalog",
      label: "Katalog",
      entries: [
        {
          kind: "action",
          id: "new-solver",
          label: "Nowy szkic: Solvery bez UI",
          shortcut: "Alt+1",
          onSelect: () => props.onNewDraft("solver_headless"),
        },
        {
          kind: "action",
          id: "new-ui-only",
          label: "Nowy szkic: Samo UI",
          shortcut: "Alt+2",
          onSelect: () => props.onNewDraft("ui", "interface_only"),
        },
        {
          kind: "action",
          id: "new-ui-solver",
          label: "Nowy szkic: UI i solver",
          onSelect: () => props.onNewDraft("ui", "interface_and_solver"),
        },
        { kind: "separator", id: "sep-katalog" },
        {
          kind: "action",
          id: "refresh-catalog",
          label: "Odśwież katalog",
          onSelect: props.onRefresh,
        },
      ],
    },
    {
      id: "uruchomienia",
      label: "Uruchomienia",
      entries: [
        {
          kind: "action",
          id: "enqueue-selected",
          label: "Dodaj wybrany scenariusz do kolejki",
          disabled: !props.canEnqueueSelected || Boolean(props.queueing),
          onSelect: props.onEnqueueSelected,
        },
        {
          kind: "action",
          id: "cancel-selected-run",
          label: "Anuluj wybrane uruchomienie",
          disabled: !props.activeCancelableRun,
          onSelect: () => {
            if (props.activeCancelableRun) {
              props.onCancelRun(props.activeCancelableRun.lab_run_id);
            }
          },
        },
        { kind: "separator", id: "sep-uruchomienia" },
        {
          kind: "action",
          id: "open-matrix",
          label: "Macierz regresji i świeżość testów",
          onSelect: () => props.onSelectSection("matrix"),
        },
        {
          kind: "action",
          id: "open-queue",
          label: "Otwórz kolejkę i historię",
          onSelect: () => props.onSelectSection("runs"),
        },
      ],
    },
    {
      id: "widok",
      label: "Widok",
      entries: [
        {
          kind: "action",
          id: "toggle-left",
          label: props.leftOpen ? "Zwiń lewy panel" : "Rozwiń lewy panel",
          shortcut: "Ctrl+B",
          onSelect: props.onToggleLeftPanel,
        },
        {
          kind: "action",
          id: "toggle-right",
          label: props.rightOpen ? "Zwiń prawy panel" : "Rozwiń prawy panel",
          onSelect: props.onToggleRightPanel,
        },
        {
          kind: "action",
          id: "toggle-bottom",
          label: props.bottomExpanded ? "Zwiń dolny dok" : "Rozwiń dolny dok",
          onSelect: props.onToggleBottomDock,
        },
        {
          kind: "action",
          id: "toggle-ribbon",
          label: props.ribbonExpanded ? "Zwiń pasek poleceń" : "Rozwiń pasek poleceń",
          shortcut: "Ctrl+F1",
          onSelect: props.onToggleRibbon,
        },
        { kind: "separator", id: "sep-widok" },
        {
          kind: "action",
          id: "toggle-theme",
          label: `Motyw: ${props.theme === "dark" ? "Przełącz na jasny" : "Przełącz na ciemny"}`,
          onSelect: props.onToggleTheme,
        },
      ],
    },
    {
      id: "srodowiska",
      label: "Środowiska",
      entries: [
        {
          kind: "action",
          id: "open-environments",
          label: "Zarejestrowane środowiska",
          onSelect: () => props.onSelectSection("environments"),
        },
        {
          kind: "action",
          id: "open-suites",
          label: "Zestawy i pipeline’y",
          onSelect: () => props.onSelectSection("suites"),
        },
        {
          kind: "action",
          id: "open-schedules",
          label: "Harmonogramy",
          onSelect: () => props.onSelectSection("schedules"),
        },
        ...(props.onOpenTokensModal
          ? [
              { kind: "separator", id: "sep-tokens" } as const,
              {
                kind: "action" as const,
                id: "open-tokens-modal",
                label: "Stacje robocze i tokeny API…",
                onSelect: props.onOpenTokensModal,
              },
            ]
          : []),
      ],
    },
    {
      id: "pomoc",
      label: "Pomoc",
      entries: [
        { kind: "info", id: "info-manifest", label: "Format manifestu: testlab/v1" },
        { kind: "info", id: "info-stage", label: "FullMagValid v2 · Monitor remote i macierz regresji" },
        { kind: "info", id: "info-shortcuts", label: "Klawiatura: Alt+1 / Alt+2 / ↑↓" },
      ],
    },
  ];

  const renderMenuEntries = (entries: readonly MenuEntry[]) =>
    entries.map((entry) => {
      if (entry.kind === "separator") {
        return <div key={entry.id} className="tl-menu-sep" role="separator" />;
      }
      if (entry.kind === "info") {
        return (
          <div key={entry.id} className="tl-menu-item tl-menu-item--info">
            <span>{entry.label}</span>
          </div>
        );
      }
      return (
        <button
          key={entry.id}
          type="button"
          role="menuitem"
          className="tl-menu-item"
          disabled={entry.disabled}
          onClick={() => runAndClose(entry.onSelect)}
        >
          <span>{entry.label}</span>
          {entry.shortcut ? <span className="tl-menu-shortcut">{entry.shortcut}</span> : null}
        </button>
      );
    });

  return (
    <section
      className="fm-slot"
      data-slot-id="app-menu"
      aria-label="Nagłówek aplikacji FullMagValid"
    >
      <header className="fm-header">
        <div className="fm-header__brand">
          <div className="fm-header__logo tl-header-logo-mark" aria-hidden="true">
            FV
          </div>
          <div className="fm-header__brand-copy">
            <span className="fm-header__title">FullMagValid</span>
            <span className="fm-header__subtitle" title={selectedEnv?.name ?? "Brak środowiska"}>
              {selectedEnv ? selectedEnv.name : "Platforma walidacji Fullmag"}
            </span>
          </div>
        </div>

        <nav className="fm-header__nav" aria-label="Menu główne FullMagValid" ref={menubarRef}>
          <div className="fm-header__menubar" role="menubar">
            {menuGroups.map((group) => (
              <div key={group.id} className="tl-header-menu-wrap">
                <button
                  type="button"
                  className="fm-header__nav-item"
                  data-testid={`header-menu-${group.id}`}
                  aria-expanded={openMenu === group.id}
                  aria-haspopup="menu"
                  onClick={() => setOpenMenu((m) => (m === group.id ? null : group.id))}
                >
                  {group.label}
                </button>
                {openMenu === group.id ? (
                  <div className="tl-menu-popover" role="menu" aria-label={group.label}>
                    {renderMenuEntries(group.entries)}
                  </div>
                ) : null}
              </div>
            ))}
          </div>
        </nav>

        <div className="fm-header__compact-menu" ref={compactMenuRef}>
          <button
            type="button"
            className="fm-header__nav-item"
            data-testid="header-compact-menu-trigger"
            aria-label="Menu główne FullMagValid"
            aria-expanded={openMenu === "compact"}
            aria-haspopup="menu"
            onClick={() => setOpenMenu((m) => (m === "compact" ? null : "compact"))}
          >
            <Menu size={15} aria-hidden="true" />
            <span>Menu</span>
          </button>
          {openMenu === "compact" ? (
            <div
              className="tl-menu-popover tl-compact-menu-popover"
              role="menu"
              aria-label="Menu główne FullMagValid"
              data-testid="header-compact-menu-popover"
            >
              {menuGroups.map((group, groupIdx) => (
                <div key={group.id} role="group" aria-label={group.label}>
                  {groupIdx > 0 ? <div className="tl-menu-sep" role="separator" /> : null}
                  <div className="tl-menu-group-label">{group.label}</div>
                  {renderMenuEntries(group.entries)}
                </div>
              ))}
            </div>
          ) : null}
        </div>

        <button
          type="button"
          className="fm-header__search"
          aria-label="Szukaj scenariusza lub polecenia (Ctrl+K)"
          onClick={props.onOpenCommandPalette}
        >
          <Search size={14} aria-hidden="true" />
          <span className="fm-header__search-label">Szukaj scenariusza lub polecenia…</span>
          <kbd className="fm-header__kbd">Ctrl+K</kbd>
        </button>

        <div className="fm-header__actions">
          <div className="tl-header-remote-pill" data-testid="header-remote-status">
            <button
              type="button"
              className={`tl-header-remote-pill__main ${
                (props.impactedCount ?? 0) > 0 ? "tl-header-remote-pill__main--danger" : ""
              }`}
              title={
                props.remoteMaster
                  ? `origin/master @ ${props.remoteMaster.commit_sha}${props.impactedCount ? ` · ${props.impactedCount} testów wymaga powtórzenia` : " · Kliknij, aby otworzyć macierz regresji"}`
                  : "Otwórz monitor zdalnego repozytorium i macierz regresji"
              }
              onClick={() => props.onSelectSection("matrix")}
            >
              {(props.impactedCount ?? 0) > 0 ? (
                <AlertOctagon size={12} aria-hidden="true" />
              ) : (
                <GitBranch size={12} aria-hidden="true" />
              )}
              <span className="tl-header-remote-pill__sha">
                master@{props.remoteMaster ? shortSha(props.remoteMaster.commit_sha) : "—"}
              </span>
              {(props.impactedCount ?? 0) > 0 ? (
                <span className="tl-header-remote-pill__badge">
                  {props.impactedCount} do powtórki
                </span>
              ) : null}
            </button>
            {props.onSyncRemote ? (
              <button
                type="button"
                className="tl-header-remote-pill__sync"
                aria-label="Synchronizuj zdalne repozytorium"
                title="Synchronizuj origin/master, gałęzie i raporty CI"
                disabled={props.syncingRemote}
                onClick={props.onSyncRemote}
              >
                <RefreshCw
                  size={11}
                  className={props.syncingRemote ? "tl-spin" : undefined}
                  aria-hidden="true"
                />
              </button>
            ) : null}
          </div>

          <label className="sr-only" htmlFor="tl-env-selector">
            Wybrane środowisko
          </label>
          <select
            id="tl-env-selector"
            className="tl-env-select"
            aria-label="Wybrane środowisko"
            value={props.selectedEnvironmentId}
            onChange={(e) => props.onSelectEnvironment(e.target.value)}
          >
            {props.environments.map((env) => (
              <option key={env.environment_id} value={env.environment_id}>
                {env.name}
              </option>
            ))}
          </select>

          <button
            type="button"
            className="fm-button fm-button--primary tl-header-cta"
            data-testid="header-new-draft"
            onClick={() =>
              props.onNewDraft(
                props.activeMode,
                props.activeMode === "ui" ? "interface_only" : undefined,
              )
            }
          >
            <Plus size={14} aria-hidden="true" />
            <span>Nowy szkic</span>
          </button>

          <button
            type="button"
            className="fm-button fm-button--secondary tl-header-cta"
            disabled={!props.canEnqueueSelected || Boolean(props.queueing)}
            onClick={props.onEnqueueSelected}
            title="Dodaj zaznaczony scenariusz do trwałej kolejki"
          >
            <Play size={13} aria-hidden="true" />
            <span>{props.queueing ? "Kolejkowanie…" : "Uruchom"}</span>
          </button>

          {props.activeCancelableRun ? (
            <button
              type="button"
              className="fm-button fm-button--danger tl-header-cta"
              onClick={() => props.onCancelRun(props.activeCancelableRun!.lab_run_id)}
              title="Anuluj wybrane uruchomienie"
            >
              <Square size={12} aria-hidden="true" />
              <span>Anuluj</span>
            </button>
          ) : null}

          <span className="fm-header__separator" aria-hidden="true" />

          {props.onOpenHubUpdateModal && props.authStatus?.is_admin ? (
            <button
              type="button"
              className="fm-header__action-btn"
              style={{ position: "relative" }}
              aria-label={
                props.hubUpdateAvailable
                  ? "Dostępna aktualizacja Hubu FullMagValid"
                  : "Ustawienia i aktualizacja Hubu FullMagValid"
              }
              title={
                props.hubUpdateInProgress
                  ? "Trwa aktualizacja Hubu…"
                  : props.hubUpdateAvailable
                    ? "Dostępna aktualizacja Hubu (origin/master)"
                    : "Ustawienia i aktualizacja Hubu"
              }
              data-testid="header-hub-update-button"
              onClick={props.onOpenHubUpdateModal}
            >
              <ArrowUpCircle
                size={15}
                className={props.hubUpdateInProgress ? "tl-spin" : undefined}
                aria-hidden="true"
              />
              {props.hubUpdateAvailable || props.hubUpdateInProgress ? (
                <span
                  aria-hidden="true"
                  style={{
                    position: "absolute",
                    top: 4,
                    right: 4,
                    width: 7,
                    height: 7,
                    borderRadius: "50%",
                    background: props.hubUpdateInProgress ? "#f9e2af" : "#89b4fa",
                    boxShadow: "0 0 0 2px var(--fm-bg-elevated, #1e1e2e)",
                  }}
                />
              ) : null}
            </button>
          ) : null}

          {props.onOpenTokensModal ? (
            <button
              type="button"
              className="fm-header__action-btn"
              aria-label="Stacje robocze i tokeny API"
              title="Stacje robocze i tokeny API (fmv_...)"
              data-testid="header-tokens-button"
              onClick={props.onOpenTokensModal}
            >
              <KeyRound size={15} aria-hidden="true" />
            </button>
          ) : null}

          <button
            type="button"
            className="fm-header__action-btn"
            aria-label={props.theme === "dark" ? "Przełącz na motyw jasny" : "Przełącz na motyw ciemny"}
            title={props.theme === "dark" ? "Motyw jasny (Catppuccin Latte)" : "Motyw ciemny (Catppuccin Mocha)"}
            data-testid="theme-toggle"
            onClick={props.onToggleTheme}
          >
            {props.theme === "dark" ? <Sun size={16} aria-hidden="true" /> : <Moon size={16} aria-hidden="true" />}
          </button>

          {props.authStatus?.user ? (
            <div className="tl-user-pill" data-testid="header-user-badge">
              {props.authStatus.user.avatar_url?.startsWith("https://") ? (
                <img
                  src={props.authStatus.user.avatar_url}
                  alt={props.authStatus.user.github_login}
                  className="tl-user-pill__avatar"
                />
              ) : null}
              <span className="tl-user-pill__login">@{props.authStatus.user.github_login}</span>
              {props.onLogout ? (
                <button
                  type="button"
                  className="tl-user-pill__logout"
                  aria-label="Wyloguj z FullMagValid"
                  title="Wyloguj"
                  data-testid="header-logout-button"
                  onClick={props.onLogout}
                >
                  <LogOut size={13} aria-hidden="true" />
                </button>
              ) : null}
            </div>
          ) : null}

          <div
            className="fm-header__session-indicator"
            title={props.connected ? "Portal FullMagValid API połączony" : "Brak połączenia z API"}
          >
            <span
              className="fm-header__session-dot"
              data-status={props.connected ? "connected" : "error"}
            />
            <span>{props.connected ? "API" : "Offline"}</span>
          </div>
        </div>
      </header>
    </section>
  );
}
