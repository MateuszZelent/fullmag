"use client";

import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { useIsRemoteBackend } from "@/kernel/runtime/useRuntimeContext";

import { useSavedRunSelection } from "../saved-results/useSavedRun";
import { useActiveAnalyzeSessionTab } from "./analyzeSessionTabs";

import { isProjectWorkspaceCommand } from "../commands/projectWorkspaceCommandPolicy";

import { ArrowLeft, House, Menu, Search } from "lucide-react";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  useEffect,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import { useTheme } from "@/design/theme/ThemeProvider";
import type { ThemePreference } from "@/design/theme/themePreference";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useKernel } from "@/kernel/KernelContext";
import { useRuntimeCommandControlResourceData } from "@/kernel/resources/studyRuntimeResources";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import { useSessionCollection } from "@/kernel/resources/useSessionCollection";
import {
  EMPTY_OBJECT_VISUALIZATION_SNAPSHOT,
  useObjectVisualizationSelector,
} from "@/kernel/visualization/useObjectVisualization";
import { useVisualizationStateResource } from "@/kernel/visualization/useVisualizationStateResource";
import { FullmagMark } from "@/shared/brand/FullmagLogo";
import { Button } from "@/shared/ui/Button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/shared/ui/Dialog";
import { ComputeGpuPopover } from "@/shared/compute/ComputeGpuPopover";
import {
  ProjectDocumentStatus,
  useProjectDocumentSnapshot,
} from "../persistence/ProjectDocumentStatus";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@/shared/ui/DropdownMenu";

import {
  MAIN_MENUS,
  QUICK_ACTIONS,
  RUN_CONTROLS,
  type AppMenuNode,
  type HeaderQuickAction,
} from "./appMenuModel";
import { CommunicationPolicyDialog } from "./CommunicationPolicyDialog";
import { ComputeEngineDialog } from "./compute-engine/ComputeEngineDialog";
import { subscribeComputeEngineDialogOpenRequest } from "./compute-engine/computeEngineDialogRequest";
import { ComputeEngineStatusChip } from "./compute-engine/ComputeEngineStatusChip";
import { WorkspaceLimitsSettings } from "./WorkspaceLimitsSettings";
import {
  subscribeStageRecoverySettingsRequest,
  type StageRecoverySettingsRequest,
} from "./stageRecoveryDialogRequest";
import { LimitApprovalNotice } from "./LimitApprovalNotice";
import { ScriptImportNoticeControl } from "./ScriptImportNoticeControl";
import { DataPreviewDialog } from "./DataPreviewDialog";
import { MaterialLibraryDialog } from "./MaterialLibraryDialog";
import { RegistryInspectorDialog } from "./RegistryInspectorDialog";
import { DiagnosticRecorderDialog } from "./diagnostic-recorder/DiagnosticRecorderDialog";
import { useHomeViewOpen } from "./homeView";
import { NewProblemDialog, useNewProblemRequest } from "./NewProblemDialog";
import { ReadinessHelperHeaderControl } from "./ReadinessHelperDialog";
import { RemoteConnectionControl } from "./RemoteConnectionDialog";
import { useActiveRemoteConnection } from "../remote/RemoteBackendContext";
import { WorkspaceFullscreenButton } from "./WorkspaceFullscreenButton";

const THEME_COMMAND_PREFERENCE: Record<string, ThemePreference> = {
  "theme.dark": "dark",
  "theme.light": "light",
  "theme.system": "system",
};

function isThemeMenuCommand(commandId: string): boolean {
  // The compact header wraps Color Theme in the top-level View submenu.
  // Keep that route reachable without enabling other session-only children.
  return commandId === "view" || commandId === "view.theme" || commandId in THEME_COMMAND_PREFERENCE;
}

function subscribeToHydration(): () => void {
  return () => {};
}

function clientHydratedSnapshot(): boolean {
  return true;
}

function serverHydratedSnapshot(): boolean {
  return false;
}

type CommandDisabledReasonResolver = (commandId: string) => string | null;

function MenuDisabledReason({ reason }: { readonly reason: string | null }) {
  return reason ? <span className="fm-dropdown-reason">{reason}</span> : null;
}

function MenuNode({
  commandDisabledReason,
  isCommandActive,
  isCommandDisabled,
  node,
  onCommand,
}: {
  commandDisabledReason: CommandDisabledReasonResolver;
  isCommandActive: (commandId: string) => boolean;
  isCommandDisabled: (commandId: string) => boolean;
  node: AppMenuNode;
  onCommand: (commandId: string, input?: unknown) => void;
}) {
  const commandDisabled = isCommandDisabled(node.id);
  const disabled = node.disabled || commandDisabled;
  // The registry reason takes precedence over the static label.
  const reason = commandDisabled ? commandDisabledReason(node.id) : null;
  if (node.children?.length) {
    return (
      <DropdownMenuSub>
        <DropdownMenuSubTrigger disabled={disabled}>
          {node.icon}
          <span>{node.label}</span>
        </DropdownMenuSubTrigger>
        <DropdownMenuSubContent>
          {node.children.map((child) => (
            <MenuNode
              key={child.id}
              commandDisabledReason={commandDisabledReason}
              isCommandActive={isCommandActive}
              isCommandDisabled={isCommandDisabled}
              node={child}
              onCommand={onCommand}
            />
          ))}
        </DropdownMenuSubContent>
      </DropdownMenuSub>
    );
  }

  if (node.checkable) {
    return (
      <DropdownMenuCheckboxItem
        checked={isCommandActive(node.id)}
        disabled={disabled}
        onCheckedChange={(checked) => onCommand(node.id, Boolean(checked))}
      >
        {node.icon}
        <span>{node.label}</span>
        {node.shortcut ? (
          <span className="fm-dropdown-shortcut">{node.shortcut}</span>
        ) : null}
        <MenuDisabledReason reason={reason} />
      </DropdownMenuCheckboxItem>
    );
  }

  return (
    <DropdownMenuItem
      disabled={disabled}
      onSelect={() => onCommand(node.id)}
    >
      {node.icon}
      <span>{node.label}</span>
      {node.shortcut ? (
        <span className="fm-dropdown-shortcut">{node.shortcut}</span>
      ) : null}
      <MenuDisabledReason reason={reason} />
    </DropdownMenuItem>
  );
}

interface HeaderMenuCommands {
  commandDisabledReason: CommandDisabledReasonResolver;
  isCommandActive: (commandId: string) => boolean;
  isCommandDisabled: (commandId: string) => boolean;
  onCommand: (commandId: string, input?: unknown) => void;
}

function HeaderDropdown({
  disabled,
  menu,
  open,
  tabIndex,
  triggerRef,
  onCloseAutoFocus,
  onContentKeyDown,
  onOpenChange,
  onTriggerKeyDown,
  onTriggerPointerEnter,
  ...commands
}: HeaderMenuCommands & {
  disabled: boolean;
  menu: AppMenuNode;
  open: boolean;
  tabIndex: number;
  triggerRef: (node: HTMLButtonElement | null) => void;
  onCloseAutoFocus: (event: Event) => void;
  onContentKeyDown: (event: ReactKeyboardEvent<HTMLDivElement>) => void;
  onOpenChange: (open: boolean) => void;
  onTriggerKeyDown: (event: ReactKeyboardEvent<HTMLButtonElement>) => void;
  onTriggerPointerEnter: () => void;
}) {
  const microLabEnabled = useMicroLabEnabled();
  const remote = useIsRemoteBackend();
  // Non-modal so pointer hover can reach the sibling triggers while a menu is open.
  return (
    <DropdownMenu modal={false} open={open} onOpenChange={onOpenChange}>
      <DropdownMenuTrigger asChild>
        <Button
          ref={triggerRef}
          className="fm-header__nav-item"
          disabled={disabled}
          role="menuitem"
          size="sm"
          tabIndex={tabIndex}
          type="button"
          variant="ghost"
          onKeyDown={onTriggerKeyDown}
          onPointerEnter={onTriggerPointerEnter}
        >
          {menu.label}
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        onCloseAutoFocus={onCloseAutoFocus}
        onKeyDown={onContentKeyDown}
      >
        <DropdownMenuLabel>{menu.label}</DropdownMenuLabel>
        <DropdownMenuSeparator />
        {menu.children?.filter(node => node.id !== "simulation.compute-engine" ||
          (microLabEnabled && !remote)).map((node) => (
          <MenuNode key={node.id} node={node} {...commands} />
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * Application menu bar (APG menubar): one Tab stop with roving tabindex,
 * ArrowLeft/ArrowRight (wrapping) and Home/End between top-level triggers,
 * ArrowLeft/ArrowRight inside an open top-level menu switch to the adjacent
 * menu, and hovering a trigger switches menus while one is open.
 */
function HeaderMenuBar({ disabled, ...commands }: HeaderMenuCommands & { disabled: boolean }) {
  const [openId, setOpenId] = useState<string | null>(null);
  const [activeIndex, setActiveIndex] = useState(0);
  const triggers = useRef<(HTMLButtonElement | null)[]>([]);
  const switching = useRef(false);
  const count = MAIN_MENUS.length;

  const focusTrigger = (index: number) => {
    const next = (index + count) % count;
    setActiveIndex(next);
    triggers.current[next]?.focus();
    return next;
  };

  const switchTo = (index: number) => {
    const next = (index + count) % count;
    switching.current = true;
    setActiveIndex(next);
    setOpenId(MAIN_MENUS[next].id);
  };

  return (
    <div className="fm-header__menubar" role="menubar" aria-label="Application menu">
      {MAIN_MENUS.map((menu, index) => (
        <HeaderDropdown
          key={menu.id}
          disabled={disabled}
          menu={menu}
          open={openId === menu.id}
          tabIndex={index === activeIndex ? 0 : -1}
          triggerRef={(node) => {
            triggers.current[index] = node;
          }}
          onCloseAutoFocus={(event) => {
            // Switching menus moves focus into the next menu, not back to this trigger.
            if (switching.current) event.preventDefault();
          }}
          onContentKeyDown={(event) => {
            const target = event.target as HTMLElement;
            // Leave submenu content and submenu triggers to Radix.
            if (target.closest('[role="menu"]') !== event.currentTarget) return;
            if (event.key === "ArrowLeft") {
              event.preventDefault();
              switchTo(index - 1);
            } else if (event.key === "ArrowRight" && !target.hasAttribute("aria-haspopup")) {
              event.preventDefault();
              switchTo(index + 1);
            }
          }}
          onOpenChange={(open) => {
            if (open) {
              switching.current = false;
              setActiveIndex(index);
              setOpenId(menu.id);
            } else {
              setOpenId((current) => (current === menu.id ? null : current));
            }
          }}
          onTriggerKeyDown={(event) => {
            const moves: Record<string, number> = {
              ArrowLeft: index - 1,
              ArrowRight: index + 1,
              Home: 0,
              End: count - 1,
            };
            if (!(event.key in moves)) return;
            event.preventDefault();
            if (openId) switchTo(moves[event.key]);
            else focusTrigger(moves[event.key]);
          }}
          onTriggerPointerEnter={() => {
            if (openId === null || openId === menu.id) return;
            switching.current = true;
            setActiveIndex(index);
            setOpenId(menu.id);
            triggers.current[index]?.focus({ preventScroll: true });
          }}
          {...commands}
        />
      ))}
    </div>
  );
}

interface HeaderNavigationProps {
  homeActive: boolean;
  returnLabel?: string;
  onHome: () => void;
  commandDisabledReason: CommandDisabledReasonResolver;
  isCommandActive: (commandId: string) => boolean;
  isCommandDisabled: (commandId: string) => boolean;
  onCommand: (commandId: string, input?: unknown) => void;
}

/** Both menu presentations share the same nodes, command guards and reasons. */
function HeaderNavigation({ homeActive, returnLabel, onHome, ...commands }: HeaderNavigationProps) {
  const hydrated = useSyncExternalStore(
    subscribeToHydration,
    clientHydratedSnapshot,
    serverHydratedSnapshot,
  );
  return (
    <>
      <nav className="fm-header__nav" aria-label="Main menu">
        <StartNavItem active={homeActive} returnLabel={returnLabel} onCommand={onHome} />
        <HeaderMenuBar disabled={!hydrated} {...commands} />
      </nav>
      <div className="fm-header__compact-menu">
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button aria-label="Main menu" disabled={!hydrated} size="icon" variant="ghost" type="button">
              <Menu aria-hidden="true" size={16} />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start">
            <DropdownMenuItem onSelect={onHome}>
              <House aria-hidden="true" size={14} />
              {homeActive && returnLabel ? returnLabel : "Home"}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            {MAIN_MENUS.map((node) => <MenuNode key={node.id} node={node} {...commands} />)}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </>
  );
}

function HeaderRunControls({
  commandDisabledReason,
  isCommandDisabled,
  onCommand,
}: Pick<HeaderNavigationProps, "commandDisabledReason" | "isCommandDisabled" | "onCommand">) {
  // Show pause/stop/skip transport segments only while a run can actually use them
  // (avoid three permanently disabled icon buttons beside Compute when idle).
  const hasActiveTransport = RUN_CONTROLS.some(
    (action) =>
      action.id !== "study.run" &&
      !action.disabled &&
      !isCommandDisabled(action.id),
  );
  const visibleControls = hasActiveTransport
    ? RUN_CONTROLS
    : RUN_CONTROLS.filter((action) => action.id === "study.run");

  return (
    <div role="group" className="fm-header__run-controls" aria-label="Runtime controls">
      {visibleControls.map((action) => {
        const primary = action.id === "study.run";
        return (
          <Button
            key={action.id}
            className="fm-header__run-btn"
            data-command-id={action.id}
            data-run-control={action.id.replace(/^study\./, "")}
            disabled={Boolean(action.disabled || isCommandDisabled(action.id))}
            disabledReason={commandDisabledReason(action.id)}
            aria-label={action.label}
            size={primary ? "sm" : "icon"}
            title={commandDisabledReason(action.id) ? undefined : action.label}
            type="button"
            variant={primary ? "primary" : "ghost"}
            onClick={() => onCommand(action.id)}
          >
            {action.icon}
            {primary ? <span className="fm-header__run-label">Compute</span> : null}
          </Button>
        );
      })}
    </div>
  );
}

function HeaderBrand({ home }: { readonly home: boolean }) {
  return (
    <div className="fm-header__brand">
      <FullmagMark size={home ? 34 : 24} className="fm-header__logo" />
      <span className="fm-header__title">Fullmag</span>
    </div>
  );
}

/** First entry of the main menu: brings the start screen back over a workspace. */
function StartNavItem({
  active,
  onCommand,
  returnLabel,
}: {
  readonly active: boolean;
  readonly onCommand: () => void;
  readonly returnLabel?: string;
}) {
  const returning = active && Boolean(returnLabel);
  const label = returning ? returnLabel : "Home";
  return (
    <Button
      aria-current={active && !returning ? "page" : undefined}
      className="fm-header__nav-item"
      data-active={active ? "true" : undefined}
      data-start-nav="true"
      size="sm"
      title={label}
      type="button"
      variant="ghost"
      onClick={onCommand}
    >
      {returning ? <ArrowLeft aria-hidden="true" size={14} /> : <House aria-hidden="true" size={14} />}
      {label}
    </Button>
  );
}

function QuickActionButton({
  action,
  disabled,
  disabledReason,
  onCommand,
}: {
  action: HeaderQuickAction;
  disabled: boolean;
  disabledReason: string | null;
  onCommand: (commandId: string, input?: unknown) => void;
}) {
  const reason = disabled ? disabledReason : null;
  return (
    <Button
      aria-label={action.label}
      className="fm-header__quick-action"
      disabled={action.disabled || disabled}
      disabledReason={reason}
      size="sm"
      title={reason ? undefined : action.label}
      type="button"
      variant="ghost"
      onClick={() => onCommand(action.id)}
    >
      {action.icon}
      <span>{action.label}</span>
    </Button>
  );
}

interface AppMenuDialogState {
  communicationOpen: boolean;
  limitsOpen: boolean;
  dataPreviewOpen: boolean;
  materialLibraryOpen: boolean;
  readinessHelperOpen: boolean;
  registryOpen: boolean;
  threadManagerOpen: boolean;
}

type AppMenuDialogAction =
  | { open: boolean; type: "communication" }
  | { open: boolean; type: "limits" }
  | { open: boolean; type: "data-preview" }
  | { open: boolean; type: "material-library" }
  | { open: boolean; type: "readiness-helper" }
  | { open: boolean; type: "registry" }
  | { open: boolean; type: "thread-manager" };

const APP_MENU_DIALOG_INITIAL_STATE: AppMenuDialogState = {
  communicationOpen: false,
  limitsOpen: false,
  dataPreviewOpen: false,
  materialLibraryOpen: false,
  readinessHelperOpen: false,
  registryOpen: false,
  threadManagerOpen: false,
};

function appMenuDialogReducer(
  state: AppMenuDialogState,
  action: AppMenuDialogAction,
): AppMenuDialogState {
  switch (action.type) {
    case "communication":
      return state.communicationOpen === action.open
        ? state
        : { ...state, communicationOpen: action.open };
    case "limits":
      return state.limitsOpen === action.open
        ? state
        : { ...state, limitsOpen: action.open };
    case "data-preview":
      return state.dataPreviewOpen === action.open
        ? state
        : { ...state, dataPreviewOpen: action.open };
    case "material-library":
      return state.materialLibraryOpen === action.open
        ? state
        : { ...state, materialLibraryOpen: action.open };
    case "readiness-helper":
      return state.readinessHelperOpen === action.open
        ? state
        : { ...state, readinessHelperOpen: action.open };
    case "registry":
      return state.registryOpen === action.open
        ? state
        : { ...state, registryOpen: action.open };
    case "thread-manager":
      return state.threadManagerOpen === action.open
        ? state
        : { ...state, threadManagerOpen: action.open };
  }
}

export function AppMenuBar() {
  const kernel = useKernel();
  const savedRun = useSavedRunSelection();
  const activeAnalyzeTab = useActiveAnalyzeSessionTab();
  const sessions = useSessionCollection();
  const identity = useSessionResourceIdentity();
  const [newProblem, setNewProblemOpen] = useNewProblemRequest();
  const microLabEnabled = useMicroLabEnabled();
  const remote = useIsRemoteBackend();
  const [computeEngine, setComputeEngine] = useState<{ message?: string } | null>(null);
  const setComputeEngineOpen = (open: boolean) => setComputeEngine(open ? {} : null);
  const hasLiveSession = sessions.state === "ready" && Boolean(identity);
  const showLiveMenuBar = !savedRun && !activeAnalyzeTab && hasLiveSession;

  useEffect(
    () => subscribeComputeEngineDialogOpenRequest(message => setComputeEngine({ message })),
    [],
  );

  const navigateToHomeSection = (section: "settings" | "microlab") => {
    const commandId =
      section === "microlab" ? "start.section.microlab" : "start.section.settings";
    const ctx = createCommandContext("menu", kernel, {
      sessionScopeKey: null,
      sourceDetail: "compute-engine-dialog",
    });
    if (typeof window !== "undefined") {
      try {
        window.history.pushState(null, "", `/home/${section}`);
      } catch {
        // Ignore history push errors in constrained test environments.
      }
    }
    if (kernel.commands.get("workspace.home")) {
      void kernel.commands.execute("workspace.home", ctx);
    }
    if (kernel.commands.get(commandId) && kernel.commands.isEnabled(commandId, ctx)) {
      void kernel.commands.execute(commandId, ctx);
    }
  };

  return (
    <>
      {showLiveMenuBar ? (
        <SessionAppMenuBar onOpenComputeEngine={() => setComputeEngineOpen(true)} />
      ) : (
        <NoSessionAppMenuBar
          state={sessions.state === "ready" ? "loading" : sessions.state}
          onOpenComputeEngine={() => setComputeEngineOpen(true)}
        />
      )}
      {microLabEnabled && !remote && computeEngine ? (
        <ComputeEngineDialog
          open
          message={computeEngine.message}
          onOpenChange={setComputeEngineOpen}
          onNavigateToHomeSection={navigateToHomeSection}
        />
      ) : null}
      <NewProblemDialog
        hasActiveSession={hasLiveSession}
        initialBackend={newProblem.backend}
        key={newProblem.key}
        open={newProblem.open}
        onOpenChange={setNewProblemOpen}
      />
    </>
  );
}

function NoSessionAppMenuBar({
  state,
  onOpenComputeEngine,
}: {
  readonly state: "error" | "loading" | "no-session";
  readonly onOpenComputeEngine: () => void;
}) {
  const kernel = useKernel();
  const { preference, setTheme } = useTheme();
  const activeRemoteConnection = useActiveRemoteConnection();
  const homeOpen = useHomeViewOpen();
  const activeAnalyzeTab = useActiveAnalyzeSessionTab();
  const project = useProjectDocumentSnapshot();
  // Without a live session, Start owns the page unless a project or Analyze tab is open.
  const hasWorkspace = project.state === "ready" || activeAnalyzeTab !== null;
  const homeVisible = !hasWorkspace || homeOpen;
  const commandContext = createCommandContext("menu", kernel, {
    sourceDetail: "app-menu",
    sessionScopeKey: null,
  });
  const runCommand = (commandId: string, input?: unknown) => {
    const nextTheme = THEME_COMMAND_PREFERENCE[commandId];
    if (nextTheme) {
      setTheme(nextTheme);
      return;
    }
    if (!isProjectWorkspaceCommand(commandId)) return;
    if (kernel.commands.get(commandId)) {
      void kernel.commands.execute(commandId, commandContext, input);
    }
  };
  const commandDisabledReason = (commandId: string): string | null => {
    if (isThemeMenuCommand(commandId)) return null;
    if (!isProjectWorkspaceCommand(commandId)) {
      return "Open or create a simulation to use this action.";
    }
    if (commandId === "workspace.new-problem" && state !== "no-session") {
      return "Waiting for session services.";
    }
    const command = kernel.commands.get(commandId);
    if (!command || kernel.commands.isEnabled(commandId, commandContext)) return null;
    return command.disabledReason?.(commandContext) ?? null;
  };
  const isCommandDisabled = (commandId: string) => {
    if (isThemeMenuCommand(commandId)) return false;
    if (!isProjectWorkspaceCommand(commandId)) return true;
    if (commandId === "workspace.new-problem" && state !== "no-session") {
      return true;
    }
    const command = kernel.commands.get(commandId);
    return command ? !kernel.commands.isEnabled(commandId, commandContext) : false;
  };
  const isCommandActive = (commandId: string) => {
    const themeTarget = THEME_COMMAND_PREFERENCE[commandId];
    if (themeTarget) return preference === themeTarget;
    return kernel.commands.isActive(commandId, commandContext);
  };

  return (
    <header className="fm-header">
      <HeaderBrand home={homeVisible} />
      <HeaderNavigation
        homeActive={homeVisible}
        returnLabel={
          activeAnalyzeTab
            ? `Back to ${activeAnalyzeTab.title}`
            : project.state === "ready"
              ? "Back to project"
              : undefined
        }
        onHome={() =>
          runCommand(
            hasWorkspace
              ? homeOpen
                ? "workspace.return-to-workspace"
                : "workspace.home"
              : "start.section.home",
          )
        }
        commandDisabledReason={commandDisabledReason}
        isCommandActive={isCommandActive}
        isCommandDisabled={isCommandDisabled}
        onCommand={runCommand}
      />
      {activeRemoteConnection ? (
        <RemoteConnectionControl connection={activeRemoteConnection} variant="header" />
      ) : null}
      <button
        aria-label="Command search"
        aria-keyshortcuts="Control+Shift+P"
        className="fm-header__search"
        disabled={isCommandDisabled("workspace.command-palette")}
        title="Command search (Ctrl+Shift+P)"
        type="button"
        onClick={() => runCommand("workspace.command-palette")}
      >
        <Search size={13} aria-hidden="true" />
        <span className="fm-header__search-label">Command search</span>
        <kbd className="fm-header__kbd">Ctrl ⇧ P</kbd>
      </button>
      {/* The start screen and standalone Analyze tabs offer no simulation transport. */}
      {homeVisible || activeAnalyzeTab ? null : (
        <>
          <div className="fm-header__separator" />
          <ComputeEngineStatusChip onOpen={onOpenComputeEngine} />
          <HeaderRunControls
            commandDisabledReason={commandDisabledReason}
            isCommandDisabled={isCommandDisabled}
            onCommand={runCommand}
          />
        </>
      )}
      <div className="fm-header__actions">
        <ScriptImportNoticeControl />
        <ProjectDocumentStatus />
        {homeVisible ? null : <WorkspaceFullscreenButton />}
      </div>
    </header>
  );
}

function SessionAppMenuBar({
  onOpenComputeEngine,
}: {
  readonly onOpenComputeEngine: () => void;
}) {
  const kernel = useKernel();
  const { preference, setTheme } = useTheme();
  const activeRemoteConnection = useActiveRemoteConnection();
  const sessionIdentity = useSessionResourceIdentity();
  const sessionScopeKey = sessionRequestScopeKey(sessionIdentity);
  const [dialogState, dispatchDialogState] = useReducer(
    appMenuDialogReducer,
    APP_MENU_DIALOG_INITIAL_STATE,
  );
  const homeOpen = useHomeViewOpen();
  const setDataPreviewOpen = (open: boolean) =>
    dispatchDialogState({ open, type: "data-preview" });
  const setCommunicationOpen = (open: boolean) =>
    dispatchDialogState({ open, type: "communication" });
  const setLimitsOpen = (open: boolean) =>
    dispatchDialogState({ open, type: "limits" });
  const recoverySettingsRequest = useRef<StageRecoverySettingsRequest | null>(null);
  useEffect(() => subscribeStageRecoverySettingsRequest((request) => {
    recoverySettingsRequest.current = request;
    dispatchDialogState({ open: true, type: "limits" });
  }), []);
  const setRegistryOpen = (open: boolean) =>
    dispatchDialogState({ open, type: "registry" });
  const setThreadManagerOpen = (open: boolean) =>
    dispatchDialogState({ open, type: "thread-manager" });
  const setMaterialLibraryOpen = (open: boolean) =>
    dispatchDialogState({ open, type: "material-library" });
  const setReadinessHelperOpen = (open: boolean) =>
    dispatchDialogState({ open, type: "readiness-helper" });
  useEffect(() => {
    return kernel.bus.on("diagnostics:recorder-open-requested", () => {
      dispatchDialogState({ open: true, type: "thread-manager" });
    });
  }, [kernel.bus]);
  const visualizationSnapshot = useObjectVisualizationSelector((snapshot) =>
    dialogState.registryOpen ? snapshot : EMPTY_OBJECT_VISUALIZATION_SNAPSHOT,
  );
  const runtimeResourceData = useRuntimeCommandControlResourceData({
    enabled: sessionIdentity !== null,
  });
  const visualizationState = useVisualizationStateResource({ enabled: true });
  const visualizationSyncSnapshot = useSyncExternalStore(
    (onStoreChange) => kernel.visualizationSync.subscribe(onStoreChange),
    () => kernel.visualizationSync.getSnapshot(),
    () => kernel.visualizationSync.getSnapshot(),
  );
  useSyncExternalStore(
    (onStoreChange) => kernel.commands.subscribe(onStoreChange),
    () => kernel.commands.getVersion(),
    () => kernel.commands.getVersion(),
  );
  const commandContext = createCommandContext("menu", kernel, {
    resourceData: runtimeResourceData,
    sessionScopeKey,
    sourceDetail: "app-menu",
  });
  const runCommand = (commandId: string, input?: unknown) => {
    const nextTheme = THEME_COMMAND_PREFERENCE[commandId];
    if (nextTheme) {
      setTheme(nextTheme);
      return;
    }
    if (commandId === "tools.readiness-helper") {
      setReadinessHelperOpen(true);
      return;
    }
    if (commandId === "tools.registry-inspector") {
      setRegistryOpen(true);
      return;
    }
    if (commandId === "tools.thread-manager") {
      setThreadManagerOpen(true);
      return;
    }
    if (commandId === "tools.material-library") {
      setMaterialLibraryOpen(true);
      return;
    }
    if (commandId === "tools.data-preview") {
      setDataPreviewOpen(true);
      return;
    }
    if (commandId === "tools.limits-and-budgets") {
      setLimitsOpen(true);
      return;
    }
    if (commandId === "tools.communication") {
      setCommunicationOpen(true);
      return;
    }
    if (kernel.commands.get(commandId)) {
      void kernel.commands.execute(commandId, commandContext, input);
    }
  };
  const isCommandDisabled = (commandId: string): boolean => {
    if (isThemeMenuCommand(commandId)) return false;
    const command = kernel.commands.get(commandId);
    return command ? !kernel.commands.isEnabled(commandId, commandContext) : false;
  };
  const commandDisabledReason = (commandId: string): string | null => {
    if (isThemeMenuCommand(commandId)) return null;
    const command = kernel.commands.get(commandId);
    if (!command || kernel.commands.isEnabled(commandId, commandContext)) return null;
    return command.disabledReason?.(commandContext) ?? null;
  };
  const isCommandActive = (commandId: string): boolean => {
    const themeTarget = THEME_COMMAND_PREFERENCE[commandId];
    if (themeTarget) return preference === themeTarget;
    return kernel.commands.isActive(commandId, commandContext);
  };

  return (
    <header className="fm-header">
      <HeaderBrand home={homeOpen} />

      <HeaderNavigation
        homeActive={homeOpen}
        returnLabel="Back to simulation"
        onHome={() => runCommand(homeOpen ? "workspace.return-to-workspace" : "workspace.home")}
        commandDisabledReason={commandDisabledReason}
        isCommandActive={isCommandActive}
        isCommandDisabled={isCommandDisabled}
        onCommand={runCommand}
      />
      {activeRemoteConnection ? (
        <RemoteConnectionControl connection={activeRemoteConnection} variant="header" />
      ) : null}

      {/* Home shows neither document edits nor simulation transport. */}
      {homeOpen ? null : (
        <div className="fm-header__quick-actions">
          {QUICK_ACTIONS.map((action) => (
            <QuickActionButton
              key={action.id}
              action={action}
              disabled={isCommandDisabled(action.id)}
              disabledReason={commandDisabledReason(action.id)}
              onCommand={runCommand}
            />
          ))}
        </div>
      )}

      <button
        aria-label="Command search"
        aria-keyshortcuts="Control+Shift+P"
        className="fm-header__search"
        title="Command search (Ctrl+Shift+P)"
        type="button"
        onClick={() => runCommand("workspace.command-palette")}
      >
        <Search size={13} aria-hidden="true" />
        <span className="fm-header__search-label">Command search</span>
        <kbd className="fm-header__kbd">Ctrl ⇧ P</kbd>
      </button>

      <ReadinessHelperHeaderControl
        commandContext={commandContext}
        kernel={kernel}
        open={dialogState.readinessHelperOpen}
        onOpenChange={setReadinessHelperOpen}
      />

      <RegistryInspectorDialog
        open={dialogState.registryOpen}
        snapshot={visualizationSnapshot}
        syncSnapshot={visualizationSyncSnapshot}
        visualizationState={visualizationState.data}
        onOpenChange={setRegistryOpen}
        onRetryMutation={() => {
          void kernel.visualizationSync.retryRejectedMutation();
        }}
      />

      <DiagnosticRecorderDialog
        kernel={kernel}
        onOpenChange={setThreadManagerOpen}
        open={dialogState.threadManagerOpen}
      />

      <MaterialLibraryDialog
        onOpenChange={setMaterialLibraryOpen}
        open={dialogState.materialLibraryOpen}
      />

      <DataPreviewDialog
        onOpenChange={setDataPreviewOpen}
        open={dialogState.dataPreviewOpen}
      />

      <Dialog open={dialogState.limitsOpen} onOpenChange={setLimitsOpen}>
        <DialogContent
          className="fm-communication-policy"
          onCloseAutoFocus={(event) => {
            const request = recoverySettingsRequest.current;
            if (!request) return;
            recoverySettingsRequest.current = null;
            event.preventDefault();
            request.onClosed();
          }}
        >
          <DialogHeader>
            <DialogTitle>Limits &amp; Budgets</DialogTitle>
            <DialogDescription>Workspace resource policy and current capacity.</DialogDescription>
          </DialogHeader>
          {dialogState.limitsOpen ? <WorkspaceLimitsSettings /> : null}
        </DialogContent>
      </Dialog>

      <CommunicationPolicyDialog
        onOpenChange={setCommunicationOpen}
        open={dialogState.communicationOpen}
      />

      {homeOpen ? null : (
        <>
          <div className="fm-header__separator" />
          <ComputeEngineStatusChip onOpen={onOpenComputeEngine} />
          <ComputeGpuPopover />
          <HeaderRunControls
            commandDisabledReason={commandDisabledReason}
            isCommandDisabled={isCommandDisabled}
            onCommand={runCommand}
          />
        </>
      )}

      <div className="fm-header__actions">
        <LimitApprovalNotice />
        <ScriptImportNoticeControl />
        <ProjectDocumentStatus />
        {homeOpen ? null : <WorkspaceFullscreenButton />}
      </div>
    </header>
  );
}
