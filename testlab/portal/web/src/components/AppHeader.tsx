import {
  ArrowUpCircle, ChevronDown, CircleUserRound, GitBranch, KeyRound, LogOut, Menu, Moon, PanelLeft,
  PanelRight, Plus, RefreshCw, Search, Server, Sun, X, type LucideIcon,
} from "lucide-react";
import { useState } from "react";
import type { EnvironmentRecord, RemoteRefRecord, ScenarioMode, UiScope } from "@testlab/contracts";
import type { AuthStatusResponse } from "../api/client";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import type { PortalTheme } from "../hooks/useTheme";
import { shortSha } from "../model/v2Helpers";
import { Brand } from "./Brand";
import { PortalDialog } from "./PortalDialog";
import type { LeftSectionId } from "./SideRail";

interface AppHeaderProps {
  environments: readonly EnvironmentRecord[];
  selectedEnvironmentId: string;
  onSelectEnvironment: (envId: string) => void;
  theme: PortalTheme;
  leftOpen: boolean;
  rightOpen: boolean;
  compact: boolean;
  hasInspector: boolean;
  remoteMaster: RemoteRefRecord | null;
  syncingRemote: boolean;
  onSyncRemote: () => void;
  onNewDraft: (mode: ScenarioMode, uiScope?: UiScope) => void;
  onOpenCommandPalette: () => void;
  onToggleTheme: () => void;
  onToggleLeftPanel: () => void;
  onToggleRightPanel: () => void;
  onRefresh: () => void;
  onSelectSection: (section: LeftSectionId) => void;
  authStatus: AuthStatusResponse | null;
  onOpenTokensModal: () => void;
  onOpenHubUpdateModal: () => void;
  hubUpdateAvailable: boolean;
  hubUpdateInProgress: boolean;
  onLogout: () => void;
}

export function AppHeader(props: AppHeaderProps) {
  const [tools, setTools] = useState(false);
  const readOnly = usePortalReadOnly();
  const admin = props.authStatus?.is_admin && !readOnly;
  const login = props.authStatus?.user?.github_login;
  const changed = admin && (props.hubUpdateAvailable || props.hubUpdateInProgress);
  const ThemeIcon = props.theme === "dark" ? Sun : Moon;
  const nextTheme = props.theme === "dark" ? "Motyw jasny" : "Motyw ciemny";
  const hubLabel = props.hubUpdateInProgress ? "Trwa aktualizacja Hubu" :
    props.hubUpdateAvailable ? "Dostępna aktualizacja Hubu" : "Aktualizacja Hubu";
  const leftLabel = props.leftOpen ? "Zwiń nawigację" : "Rozwiń nawigację";
  const rightLabel = props.rightOpen ? "Zamknij inspektor" : "Otwórz inspektor";
  const Navigation = props.compact ? Menu : PanelLeft;
  const revision = props.remoteMaster?.commit_sha;
  const currentEnv = props.environments.find(env => env.environment_id === props.selectedEnvironmentId);
  const environment = (
    <label className="tl-header-env" title={currentEnv?.name ?? "Środowisko uruchomienia"}>
      <Server size={16} aria-hidden="true" />
      <select aria-label="Wybrane środowisko" value={currentEnv?.environment_id ?? ""}
        disabled={!props.environments.length} onChange={event => props.onSelectEnvironment(event.target.value)}>
        {!currentEnv && <option value="" disabled>{props.environments.length ? "Wybierz środowisko" : "Brak środowisk"}</option>}
        {props.environments.map(env => (
          <option key={env.environment_id} value={env.environment_id} title={env.name}>
            {env.name.replace(/^Fullmag\s+/i, "")}
          </option>
        ))}
      </select>
    </label>
  );

  function item(Icon: LucideIcon, label: string, action: () => void, testId?: string, disabled = false) {
    return (
      <button type="button" className="tl-action-item" data-testid={testId} disabled={disabled}
        onClick={() => { setTools(false); action(); }}>
        <Icon size={17} aria-hidden="true" />{label}
      </button>
    );
  }
  return (
    <header className="tl-header">
      <div className="tl-header-brand">
        <button type="button" className="tl-icon-btn" title={leftLabel + " (Ctrl+B)"}
          aria-label={leftLabel} aria-expanded={props.leftOpen} onClick={props.onToggleLeftPanel}>
          <Navigation size={19} aria-hidden="true" />
        </button>
        <button type="button" className="tl-logo-link" onClick={() => props.onSelectSection("solver_headless")}
          aria-label="FullMagValid, katalog badań">
          <Brand />
        </button>
      </div>
      <button type="button" className="tl-header-search" onClick={props.onOpenCommandPalette}
        aria-label="Szukaj scenariuszy i poleceń" aria-keyshortcuts="Control+k Meta+k" aria-haspopup="dialog">
        <Search size={17} aria-hidden="true" />
        <span>Szukaj lub wpisz polecenie</span>
        <kbd>Ctrl K</kbd>
      </button>
      <div className="tl-header-options">
        <div className="tl-header-revision" data-testid="header-remote-status">
          <button type="button" className="tl-source-link" onClick={() => props.onSelectSection("matrix")}
            title={revision ? "Macierz regresji · origin/master " + revision : "Macierz regresji · brak danych o rewizji"}>
            <GitBranch size={16} aria-hidden="true" />master
            {revision && <code>{shortSha(revision)}</code>}
          </button>
          {!readOnly && (
            <button type="button" className="tl-icon-btn" disabled={props.syncingRemote}
              onClick={props.onSyncRemote} aria-label="Synchronizuj zdalne repozytorium" title="Synchronizuj repozytorium">
              <RefreshCw size={15} className={props.syncingRemote ? "tl-spin" : ""} aria-hidden="true" />
            </button>
          )}
        </div>
        <div className="tl-env-desktop">{environment}</div>
        {props.hasInspector && (
          <button type="button" className="tl-icon-btn" aria-expanded={props.rightOpen} aria-label={rightLabel}
            title={rightLabel} onClick={props.onToggleRightPanel}>
            <PanelRight size={18} aria-hidden="true" />
          </button>
        )}
        {admin && (
          <button type="button" className="tl-icon-btn tl-header-desktop" aria-label={hubLabel} title={hubLabel}
            data-update={changed || undefined} data-testid="header-hub-update-button" onClick={props.onOpenHubUpdateModal}>
            <ArrowUpCircle size={18} aria-hidden="true" />
          </button>
        )}
        <button type="button" className="tl-icon-btn tl-header-desktop" data-testid="theme-toggle"
          title={nextTheme} aria-label={nextTheme} onClick={props.onToggleTheme}>
          <ThemeIcon size={18} aria-hidden="true" />
        </button>
        <button type="button" className="tl-account" data-update={changed || undefined}
          aria-label={"Konto i narzędzia" + (readOnly ? ", tylko do odczytu" : "") + (changed ? ", " + hubLabel : "")}
          title="Konto i narzędzia" aria-haspopup="dialog" aria-expanded={tools}
          onClick={() => setTools(true)} data-testid="header-compact-menu-trigger">
          {login ? <span className="tl-initials" data-testid="header-user-badge">{login.slice(0, 2).toUpperCase()}</span>
            : <CircleUserRound size={20} aria-hidden="true" />}
          <ChevronDown size={14} aria-hidden="true" />
        </button>
      </div>
      {tools && (
        <PortalDialog label="Konto i narzędzia" className="tl-account-menu" testId="header-compact-menu-popover"
          onDismiss={() => setTools(false)}>
          <div className="tl-account-body">
            <div className="tl-sheet__head">
              <h2>{login ? "@" + login : "Narzędzia"}</h2>
              <button type="button" className="tl-icon-btn" aria-label="Zamknij menu" onClick={() => setTools(false)}>
                <X size={18} aria-hidden="true" />
              </button>
            </div>
            <div className="tl-account-group tl-env-mobile">
              <h3>Środowisko uruchomienia</h3>
              {environment}
            </div>
            {readOnly ? (
              <div className="tl-account-group">Tylko do odczytu</div>
            ) : (
              <div className="tl-account-group">
                <h3>Utwórz</h3>
                {item(Plus, "Nowe badanie", () => props.onNewDraft("solver_headless"), "header-new-draft")}
                {item(Plus, "Test interfejsu", () => props.onNewDraft("ui", "interface_only"))}
                {item(Plus, "Test interfejsu z solverem", () => props.onNewDraft("ui", "interface_and_solver"))}
              </div>
            )}
            <div className="tl-account-group">
              <h3>Portal</h3>
              {item(RefreshCw, "Odśwież dane", props.onRefresh)}
              {!readOnly && item(GitBranch, "Synchronizuj repozytorium", props.onSyncRemote, undefined, props.syncingRemote)}
              {item(ThemeIcon, nextTheme, props.onToggleTheme)}
              {item(KeyRound, "Stacje i tokeny API", props.onOpenTokensModal, "header-tokens-button")}
              {admin && item(ArrowUpCircle, hubLabel, props.onOpenHubUpdateModal)}
              {login && item(LogOut, "Wyloguj się", props.onLogout, "header-logout-button")}
            </div>
          </div>
        </PortalDialog>
      )}
    </header>
  );
}
