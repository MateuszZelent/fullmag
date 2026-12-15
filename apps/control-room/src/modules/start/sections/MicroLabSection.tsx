"use client";

import { useSyncExternalStore, type ReactNode } from "react";
import { Layers, ListFilter, Monitor, Plus, RefreshCw, Settings } from "lucide-react";

import type { MicroLabWorkspaceResource } from "@/kernel/api/apiTypes";
import { useMicroLabEnabled } from "@/kernel/remote/microLabModule";
import { remoteBackends } from "@/kernel/remote/remoteBackends";
import type { MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { useMicroLabWorkspace, type MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { Button } from "@/shared/ui/Button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/shared/ui/Tabs";

import { activity } from "./microLabActivity";
import { MicroLabJobs } from "./MicroLabJobs";

interface MicroLabProps {
  readonly client: MicroLabClient;
  readonly onSettings: () => void;
}

export function MicroLabSection(props: MicroLabProps) {
  const enabled = useMicroLabEnabled();
  if (!enabled) return null;
  if (!props.client?.available()) {
    return <MicroLabHeader message="Open the local Fullmag workspace to access MicroLab." />;
  }
  return <Activity {...props} />;
}

function Activity({ client, onSettings }: MicroLabProps) {
  const { account, pending, workspace, error, refresh, queue } = useMicroLabWorkspace(client);
  if (!account || !queue) {
    return (
      <>
        <MicroLabHeader message="Sign in with your MicroLab account to see Fullmag sessions and tasks.">
          <Button onClick={onSettings} type="button" variant="primary">
            <Settings aria-hidden="true" data-icon="inline-start" size={15} /> Open Settings
          </Button>
        </MicroLabHeader>
        {error && <p role="alert">{error}</p>}
      </>
    );
  }
  return (
    <>
      <MicroLabHeader message={`Fullmag jobs for ${account.username} · Auto-refresh every 15 s`}>
        <Button aria-label="Refresh jobs" title="Refresh jobs" disabled={pending !== null} onClick={() => void refresh()} type="button">
          <RefreshCw aria-hidden="true" data-icon="inline-start" size={15} /> Refresh
        </Button>
      </MicroLabHeader>
      {error && <p role="alert">{error}</p>}
      <Dashboard key={account.user_id} queue={queue} workspace={workspace} />
    </>
  );
}

function MicroLabHeader({ message, children }: { readonly message: string; readonly children?: ReactNode }) {
  return (
    <header className="fm-start-page-head fm-start-microlab__head">
      <div className="fm-start-page-head__copy">
        <span className="fm-start-page-head__eyebrow">PCSS</span>
        <h1>MicroLab</h1>
        <p>{message}</p>
      </div>
      {children}
    </header>
  );
}

function Dashboard({ queue, workspace }: { queue: MicroLabQueue; workspace?: MicroLabWorkspaceResource }) {
  const { catalog, status, copying, waiting } = useSyncExternalStore(queue.subscribe, queue.snapshot, queue.snapshot);
  const { active, recent, recentTasks, history } = activity(workspace, catalog);
  const sessions = active.filter(row => row.kind === "Remote" || row.kind === "WebUI");
  const tasks = active.filter(row => row.kind === "Headless" || row.kind === "With UI");
  const views = [
    { id: "sessions", label: "Remote Sessions", icon: Monitor, jobs: sessions, past: recent, empty: "No active Fullmag sessions.",
      description: "Interactive sessions in Fullmag or the PCSS WebUI." },
    { id: "tasks", label: "Remote Tasks", icon: Layers, jobs: tasks, past: recentTasks, empty: "No active Fullmag tasks.",
      description: "Headless and UI tasks release resources when the calculation ends." },
    { id: "queue", label: "Queue", icon: ListFilter, jobs: active, past: history, empty: "No active jobs on this account.",
      description: "All active Fullmag sessions and tasks on PCSS." },
  ];
  const actions = {
    queue, waiting, view(id: number) {
      remoteBackends.openDialog(id);
      if (!waiting.includes(id)) void queue.attach(id, null);
    },
  };
  return (
    <div className="fm-ml fm-ml-hub">
      <Tabs defaultValue="queue">
        <TabsList aria-label="MicroLab activity">
          {views.map(({ id, label, icon: Icon, jobs }) => (
            <TabsTrigger key={id} value={id}>
              <Icon size={15} aria-hidden="true" /> {label}
              <span>{jobs.length || (workspace && (id === "sessions" || workspace.tasks_available) ? 0 : "–")}</span>
            </TabsTrigger>
          ))}
        </TabsList>
        {views.map(({ id, description, jobs, empty, past }) => (
          <TabsContent key={id} value={id}>
            <div className="fm-ml-view">
              <div className="fm-ml-view__heading">
                <p>{description}</p>
                {catalog?.enabled && <div className="fm-ml-create">
                  {id !== "sessions" && <Button variant={id === "tasks" ? "primary" : "secondary"}
                    type="button" onClick={() => remoteBackends.openDialog("headless")}>
                    <Layers size={15} aria-hidden="true" /> New tasks
                  </Button>}
                  {id !== "tasks" && <Button type="button" variant="primary" onClick={() => remoteBackends.openDialog("remote-controlled")}>
                    <Plus size={15} aria-hidden="true" /> New session
                  </Button>}
                </div>}
              </div>
              {id !== "sessions" && workspace?.tasks_available === false &&
                <p className="fm-ml-note" role="status">Fullmag task data is unavailable from MicroLab.</p>}
              <MicroLabJobs jobs={jobs} empty={workspace && (id === "sessions" || workspace.tasks_available) ? empty : null} {...actions} />
              {past.length > 0 && (
                <section className="fm-ml-history" aria-label="Recent activity">
                  <h2>Recent {id === "queue" ? "activity" : id} <span>{past.length}</span></h2>
                  <MicroLabJobs jobs={past} empty={null} {...actions} />
                </section>
              )}
            </div>
          </TabsContent>
        ))}
      </Tabs>
      {status && <p className="fm-ml-note" role="status">{status}</p>}
      {copying && <p className="fm-ml-note" role="status">{copying}</p>}
    </div>
  );
}
