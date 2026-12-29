"use client";

import { ArrowRight, BookOpen, FolderOpen, Plus } from "lucide-react";
import { useMemo, useState, useSyncExternalStore, type Ref } from "react";

import { Button } from "@/shared/ui/Button";

import { homeSubline, resolveContinue } from "../model/continueModel";
import { startSettings } from "../model/startSettings";
import type { ComputeProbeState, RecentEntry } from "../model/types";
import type { ApiWorkspaceArchivedResult, ApiWorkspaceItem } from "../model/workspaceApiTypes";
import { useContinueLive } from "../model/useContinueLive";
import type { RecentIndexController } from "../model/useRecentIndex";
import type { WorkspaceArchivedResultsController } from "../model/useWorkspaceArchivedResults";
import type { WorkspaceResultsView, WorkspaceScriptsView } from "../model/workspaceSource";

import { SectionHeader } from "../ui/SectionHeader";

import { ActiveSessions, type ActiveSession } from "./ActiveSessions";
import { OtherInstances, type OtherInstance } from "./OtherInstances";
import { ContinueCard } from "./ContinueCard";
import { LaunchTiles } from "./LaunchTiles";
import { StudyIllustration } from "./StudyIllustration";
import { RecentProjects } from "./RecentProjects";
import { UnsavedDrafts } from "./UnsavedDrafts";

const dateFormat = new Intl.DateTimeFormat("en-US", {
  day: "numeric",
  month: "long",
  weekday: "long",
  year: "numeric",
});

const subscribeNever = () => () => undefined;

/** The server has no idea of the user's clock or locale, so it renders nothing. */
function useToday(): string {
  return useSyncExternalStore(
    subscribeNever,
    () => dateFormat.format(new Date()),
    () => "",
  );
}

export interface HomeSectionProps {
  readonly recent: RecentIndexController;
  readonly scripts: WorkspaceScriptsView;
  readonly results: WorkspaceResultsView;
  readonly archivedResults: WorkspaceArchivedResultsController;
  readonly onAddPath: ((path: string) => Promise<string | null>) | null;
  /** Runs the native script picker; the same flow as the palette command. */
  readonly onOpenScript: () => void;
  readonly canOpenScript: boolean;
  readonly scriptFlowNotice?: string | null;
  /** From the host (git config, then the OS user); null keeps the greeting generic. */
  readonly name: string | null;
  readonly layout?: "studio" | "focus" | "gallery";
  readonly browseDisabledReason: string | null;
  readonly disabledReasons: Readonly<Record<string, string | null>>;
  readonly initialFocusRef?: Ref<HTMLButtonElement>;
  readonly onOpenRecent: (entry: RecentEntry) => Promise<string | null>;
  /** Opens a result folder in read-only saved playback. */
  readonly onOpenResult: (item: ApiWorkspaceItem) => Promise<string | null>;
  readonly onOpenArchivedResult: (entry: ApiWorkspaceArchivedResult) => Promise<string | null>;
  /** Restores the checkpoint into the open session; resolves to a failure message. */
  readonly onResumeContinue: (checkpointId: string, entry: RecentEntry) => Promise<string | null>;
  /** Deletes the checkpoint in the open session's runtime; resolves to a failure message. */
  readonly onDiscardContinue: (checkpointId: string, entry: RecentEntry) => Promise<string | null>;
  readonly compute: ComputeProbeState;
  readonly onRunCommand: (commandId: string) => void;
  /** Sessions open in this instance; omitted or empty draws no section. */
  readonly activeSessions?: readonly ActiveSession[];
  /** Leaves Home for the chosen (or current) session's workspace. */
  readonly onOpenActiveSession?: (sessionId?: string) => void;
  /** Closes a live session on this backend. */
  readonly onCloseActiveSession?: (
    sessionId: string,
    sessionScope?: string | null,
  ) => Promise<void> | void;
  /** Other Fullmag instances on this host; omitted or empty draws no section. */
  readonly otherInstances?: readonly OtherInstance[];
  /** Opens another instance in its own tab. */
  readonly onOpenInstance?: (port: number) => void;
}

const EMPTY_ACTIVE_SESSIONS: NonNullable<HomeSectionProps["activeSessions"]> = [];
const EMPTY_OTHER_INSTANCES: NonNullable<HomeSectionProps["otherInstances"]> = [];

export function HomeSection({
  browseDisabledReason,
  disabledReasons,
  compute,
  initialFocusRef,
  recent,
  scripts,
  results,
  archivedResults,
  onAddPath,
  onOpenScript,
  canOpenScript,
  scriptFlowNotice = null,
  name,
  layout = "studio",
  onOpenRecent,
  onOpenResult,
  onOpenArchivedResult,
  onResumeContinue,
  onDiscardContinue,
  onRunCommand,
  activeSessions = EMPTY_ACTIVE_SESSIONS,
  onOpenActiveSession,
  onCloseActiveSession,
  otherInstances = EMPTY_OTHER_INSTANCES,
  onOpenInstance,
}: HomeSectionProps) {
  const today = useToday();
  const newReason = disabledReasons["start.new-fdm"] ?? null;
  const [continueBusy, setContinueBusy] = useState(false);
  const [continueError, setContinueError] = useState<string | null>(null);
  const [restoring, setRestoring] = useState(false);
  const live = useContinueLive(compute, restoring);

  const settings = useSyncExternalStore(
    startSettings.subscribe,
    startSettings.getSnapshot,
    startSettings.getServerSnapshot,
  );
  // The summary counts scripts only while the list below shows them.
  const scriptCount =
    settings.recentKind === "all" && scripts.state.kind === "ready" ? scripts.state.items.length : null;

  const index = recent.state.kind === "ready" ? recent.state.index : null;
  const session = index?.continue;
  const continueEntry = session
    ? index?.entries.find((e) => e.projectId === session.projectId)
    : undefined;

  const resolution = useMemo(() => (session ? resolveContinue(session, live) : null), [session, live]);

  const run = async (action: () => Promise<string | null>) => {
    setContinueBusy(true);
    setContinueError(null);
    try {
      setContinueError(await action());
    } catch (error) {
      setContinueError(error instanceof Error ? error.message : String(error));
    } finally {
      setContinueBusy(false);
    }
  };

  return (
    <>
      <header className="fm-overview-head">
        <h1>Overview</h1>
        <div className="fm-overview-actions">
          <Button
            type="button"
            ref={browseDisabledReason ? undefined : initialFocusRef}
            disabled={!!browseDisabledReason}
            disabledReason={browseDisabledReason}
            onClick={() => onRunCommand("start.browse")}
          >
            <FolderOpen aria-hidden="true" size={16} /> Open
          </Button>
          <Button
            type="button"
            ref={browseDisabledReason ? initialFocusRef : undefined}
            disabled={!!newReason}
            disabledReason={newReason}
            variant="primary"
            onClick={() => onRunCommand("workspace.new-problem")}
          >
            <Plus aria-hidden="true" size={16} /> New simulation
          </Button>
        </div>
      </header>
      {activeSessions.length && onOpenActiveSession ? (
        <ActiveSessions
          onClose={onCloseActiveSession}
          onOpen={onOpenActiveSession}
          sessions={activeSessions}
        />
      ) : (
        <section className="fm-overview-hero" aria-labelledby="fm-home-welcome">
          <div className="fm-overview-hero__copy">
            <div className="fm-overview-hero__kicker">{today || "Fullmag Control Room"}</div>
            <h2 id="fm-home-welcome">{name ? `Welcome back, ${name}` : "Welcome to Fullmag"}</h2>
            <p>{homeSubline(recent.state, scriptCount)}</p>
            <div className="fm-overview-actions">
              <Button type="button" variant="primary" onClick={() => onRunCommand("start.templates")}>
                Explore templates <ArrowRight size={15} aria-hidden="true" />
              </Button>
              <Button type="button" variant="ghost" onClick={() => onRunCommand("start.section.learn")}>
                <BookOpen size={15} aria-hidden="true" /> Tutorials
              </Button>
            </div>
          </div>
          <StudyIllustration />
        </section>
      )}
      {onOpenActiveSession ? (
        <UnsavedDrafts
          onRestored={onOpenActiveSession}
          sessionsKey={activeSessions.map((entry) => entry.sessionId).join("\n")}
        />
      ) : null}
      {session && resolution && continueEntry ? (
        <section aria-labelledby="fm-start-continue-title" className="fm-start-section">
          <SectionHeader id="fm-start-continue-title" title="Continue where you left off" />
          <ContinueCard
            busy={continueBusy}
            entry={continueEntry}
            onDiscard={(checkpointId) => void run(() => onDiscardContinue(checkpointId, continueEntry))}
            onOpen={() => void run(() => onOpenRecent(continueEntry))}
            onResume={(checkpointId) => {
              setRestoring(true);
              void run(() => onResumeContinue(checkpointId, continueEntry)).finally(() =>
                setRestoring(false),
              );
            }}
            resolution={resolution}
          />
          {continueError ? (
            <div className="fm-start-notice fm-start-notice--warning" role="alert">
              {continueError}
            </div>
          ) : null}
        </section>
      ) : null}
      <div className="fm-overview-body">
        <RecentProjects
          presentation={layout}
          recent={recent}
          scripts={scripts}
          results={results}
          archivedResults={archivedResults}
          onAddPath={onAddPath}
          browseDisabledReason={browseDisabledReason}
          onBrowse={() => onRunCommand("start.browse")}
          onOpenScript={onOpenScript}
          canOpenScript={canOpenScript}
          scriptFlowNotice={scriptFlowNotice}
          onOpen={onOpenRecent}
          onOpenResult={onOpenResult}
          onOpenArchivedResult={onOpenArchivedResult}
        />
        <LaunchTiles
          disabledReasons={disabledReasons}
          onRunCommand={onRunCommand}
        />
      </div>
      {onOpenInstance ? <OtherInstances instances={otherInstances} onOpen={onOpenInstance} /> : null}
    </>
  );
}
