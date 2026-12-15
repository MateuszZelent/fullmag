"use client";

import { useEffect, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { ExternalLink, FolderDown, Monitor, Play } from "lucide-react";
import { localCopyAvailable, selectCopyFolder } from "@/kernel/resources/microLabCopy";
import { useMicroLabWorkspace, type MicroLabClient } from "@/kernel/resources/useMicroLabSession";
import { MicroLabAccountPanel } from "./MicroLabAccountSettings";
import type { Enqueue, MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Textarea } from "@/shared/ui/Textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";

type Props = { queue: MicroLabQueue; refresh: () => Promise<void> };

type Partition = NonNullable<Enqueue["partition"]>;
const partitionLabels: Record<Partition, string> = {
  "proxima": "Proxima · 1 × H100",
  "proxima-cpu": "Proxima CPU",
  "standard": "Standard CPU",
};

// The browser exposes this capability for the document's lifetime.
const subscribeToFolderSupport = () => () => {};
const noFolderAccess = () => false;

function validScripts(paths: string[]) {
  return (
    paths.length > 0 &&
    paths.length <= 100 &&
    paths.every(
      (path) =>
        path.endsWith(".py") &&
        path.length <= 460 &&
        path.split("/").every((part) => /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,199}$/.test(part)),
    )
  );
}

export function MicroLabRemoteLauncher({ client }: { client: MicroLabClient }) {
  const { account, pending, queue, refresh, error } = useMicroLabWorkspace(client);
  if (!account || !queue) {
    if (pending === "check") return <p role="status">Checking MicroLab access…</p>;
    return <MicroLabAccountPanel client={client} />;
  }
  return (
    <>
      {error && <p role="alert">{error}</p>}
      <MicroLabQueuePanel queue={queue} refresh={refresh} />
    </>
  );
}

export function MicroLabQueuePanel({ queue, refresh }: Props) {
  const { catalog, pending, status, copying } = useSyncExternalStore(
    queue.subscribe,
    queue.snapshot,
    queue.snapshot,
  );
  const { canCopy, folder, setFolder, pickerError, pick } = useCopyFolder(queue);
  const [mode, setMode] = useState<Enqueue["mode"]>("remote-controlled");
  const [project, setProject] = useState("");
  const [attempted, setAttempted] = useState(false);
  const [selection, setSelection] = useState<Partition | null>(null);
  const partitions: Partition[] = catalog?.partitions ?? ["proxima"];
  const partition = selection ?? partitions[0];
  const [scripts, setScripts] = useState("");
  const retry = useRef<{ fingerprint: string; id: string } | null>(null);
  useEffect(() => {
    void queue.refresh();
  }, [queue]);
  const remote = mode === "remote-controlled";
  const paths = remote
    ? []
    : scripts
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
  const projectId = project || (catalog?.projects.length === 1 ? String(catalog.projects[0]!.id) : "");
  const error = !validPartition(partition, partitions)
    ? "Choose an available PCSS partition."
    : !catalog?.projects.some((item) => String(item.id) === projectId)
      ? "Choose a project with available scratch storage."
      : !remote && !validScripts(paths)
        ? "Enter 1–100 relative .py paths under fullmag_scratch, one per line."
        : null;
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending) return;
    if (error) {
      setAttempted(true);
      return;
    }
    setAttempted(false);
    const fields = new FormData(event.currentTarget);
    const command = {
      operation: "enqueue" as const,
      mode,
      project_id: Number(projectId),
      ...(catalog?.partitions ? { partition } : {}),
      scripts: paths,
      name: String(fields.get("name")),
      num_cpus: Number(fields.get("num_cpus")),
      memory_gb: Number(fields.get("memory_gb")),
      time_limit: String(fields.get("time_limit")),
    };
    const fingerprint = JSON.stringify(command);
    if (retry.current?.fingerprint !== fingerprint) retry.current = { fingerprint, id: crypto.randomUUID() };
    if (await queue.enqueue({ ...command, request_id: retry.current.id }, remote ? folder : null)) {
      retry.current = null;
      void refresh();
      void queue.refresh();
    }
  }
  if (!catalog) return (
    <div className="fm-queue-actions">
      <p role="status">{status || "Loading projects and partitions…"}</p>
      {status && <Button onClick={() => void queue.refresh()} type="button">Refresh</Button>}
    </div>
  );
  const recent = catalog.workers;
  return (
    <section className="fm-start-section fm-start-microlab" aria-label="Fullmag queue">
      {catalog.enabled && partitions.length > 0 ? (
        <form className="fm-queue-form" onSubmit={submit} aria-busy={pending}>
          {!catalog.projects.length && (
            <p role="status">No projects with accessible scratch storage are available for this account.</p>
          )}
          <LaunchMode remote={remote} projectId={projectId} setMode={setMode}
            partition={catalog.partitions && validPartition(partition, partitions) ? partition : undefined} />
          <label>
            PCSS partition
            <Select value={validPartition(partition, partitions) ? partition : ""}
              onValueChange={(value) => {
                const next = partitions.find((item) => item === value);
                if (next) setSelection(next);
              }}>
              <SelectTrigger aria-label="PCSS partition">
                <SelectValue placeholder="Choose an available partition" />
              </SelectTrigger>
              <SelectContent>
                {partitions.map((item) => (
                  <SelectItem key={item} value={item}>{partitionLabels[item]}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          </label>
          <div className="fm-queue-fields">
            <label>
              Project
              <Select value={projectId} onValueChange={setProject}>
                <SelectTrigger aria-label="Project">
                  <SelectValue placeholder="Choose a project" />
                </SelectTrigger>
                <SelectContent>
                  {catalog.projects.map((p) => (
                    <SelectItem key={p.id} value={String(p.id)}>
                      {p.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </label>
            <label>
              Name
              <Input name="name" defaultValue="Fullmag" required maxLength={100} />
            </label>
            <label>
              CPUs
              <Input name="num_cpus" type="number" defaultValue={5} min={remote ? 4 : 1} max={32} required />
            </label>
            <label>
              RAM (GB)
              <Input name="memory_gb" type="number" defaultValue={24} min={1} required />
            </label>
            <label>
              Time limit
              <Input
                name="time_limit"
                defaultValue="01:00:00"
                required
                pattern="[0-9]{2,3}:[0-5][0-9]:[0-5][0-9]"
              />
            </label>
          </div>
          {remote ? (
            <CopyChoice
              folder={folder}
              canCopy={canCopy}
              clear={() => setFolder(null)}
              choose={() => pick()}
            />
          ) : (
            <label>
              Scripts under workspace/scratch/fullmag_scratch · {paths.length}/100
              <Textarea
                value={scripts}
                onChange={(event) => setScripts(event.target.value)}
                required
                rows={4}
                placeholder={"experiment.py\nseries/run_02.py"}
              />
            </label>
          )}
          {attempted && error && <p role="alert">{error}</p>}
          <SubmitJob remote={remote} pending={pending} />
        </form>
      ) : (
        <p className="fm-start-list-empty">
          The PCSS queue is waiting for a verified Fullmag release with Remote support.
        </p>
      )}
      <QueueMessages pickerError={pickerError} status={status} copying={copying} />
      <RemoteWorkers queue={queue} recent={recent} canCopy={canCopy} pick={pick} />
    </section>
  );
}

function RemoteWorkers({
  queue,
  recent,
  canCopy,
  pick,
}: {
  queue: MicroLabQueue;
  recent: NonNullable<ReturnType<MicroLabQueue["snapshot"]>["catalog"]>["workers"];
  canCopy: boolean;
  pick: (id: number) => Promise<void>;
}) {
  return (
    <>
      {" "}
      {recent.length > 0 && (
        <>
          <h2 className="fm-start-section__title">Remote sessions</h2>
          <ul className="fm-queue-workers">
            {recent.map((worker) => (
              <li className="fm-start-microlab__row" key={worker.id}>
                <strong>
                  {worker.name} · #{worker.id}
                </strong>
                <span>{worker.status}</span>
                <div className="fm-queue-actions">
                  {["RUNNING", "PENDING", "CONFIGURING", "WAITING", "ASSIGNED", "SUBMITTED"].includes(
                    worker.status,
                  ) && (
                    <Button size="sm" onClick={() => queue.attach(worker.id, null)} type="button">
                      {worker.status === "RUNNING" ? "Open Remote" : "Open when ready"}
                    </Button>
                  )}
                  {canCopy && (
                    <Button size="sm" onClick={() => void pick(worker.id)} type="button">
                      Copy or resume…
                    </Button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
    </>
  );
}

function CopyChoice({
  folder,
  canCopy,
  clear,
  choose,
}: {
  folder: FileSystemDirectoryHandle | null;
  canCopy: boolean;
  clear: () => void;
  choose: () => Promise<void>;
}) {
  return (
    <>
      <div className="fm-queue-actions">
        <span>Results</span>
        <Button type="button" size="sm" aria-pressed={!folder} onClick={() => clear()}>
          PCSS only
        </Button>
        <Button
          type="button"
          size="sm"
          aria-pressed={!!folder}
          disabled={!canCopy}
          onClick={() => void choose()}
        >
          <FolderDown size={14} aria-hidden="true" />{" "}
          {folder ? "PCSS + " + folder.name : "PCSS + local folder…"}
        </Button>
      </div>
      <p>
        {!canCopy
          ? "Automatic copies require a browser with local folder access, such as Chrome or Edge on localhost."
          : folder
            ? "Keep Fullmag signed in. Completed results in the worker output folder are copied automatically. Select the same folder to resume."
            : "Results stay in this project’s scratch space. You can enable local copies later."}
      </p>
    </>
  );
}

function validPartition(value: Partition | undefined, options: Partition[]): value is Partition {
  return value !== undefined && options.includes(value);
}

function LaunchMode({
  remote,
  projectId,
  partition,
  setMode,
}: {
  remote: boolean;
  projectId: string;
  partition: Partition | undefined;
  setMode: (mode: Enqueue["mode"]) => void;
}) {
  const webUi = new URL("https://amucontainers.orion.zfns.eu.org/dashboard/jobs/create");
  webUi.searchParams.set("template", "fullmag.template");
  if (projectId) webUi.searchParams.set("project", projectId);
  if (partition) webUi.searchParams.set("partition", partition);
  return (
    <>
      {" "}
      <div className="fm-queue-actions">
        <Button
          type="button"
          aria-pressed={remote}
          onClick={() => setMode("remote-controlled")}
          variant={remote ? "primary" : "secondary"}
        >
          <Monitor aria-hidden="true" size={15} /> Remote session
        </Button>
        <Button
          type="button"
          aria-pressed={!remote}
          onClick={() => setMode("headless")}
          variant={!remote ? "primary" : "secondary"}
        >
          <Play aria-hidden="true" size={15} /> Headless tasks
        </Button>
        <a className="fm-start-link" href={webUi.href} target="_blank" rel="noopener noreferrer">
          WebUI on PCSS <ExternalLink size={14} aria-hidden="true" />
        </a>
      </div>
      <p>
        {remote
          ? "Your Remote tab opens when PCSS is ready. Closing the window keeps the job running. Stop it in MicroLab to release resources early."
          : "One Python script per task. The allocation ends with the calculation, even when the script requests Wait for Compute."}
      </p>
    </>
  );
}

function useCopyFolder(queue: MicroLabQueue) {
  const canCopy = useSyncExternalStore(subscribeToFolderSupport, localCopyAvailable, noFolderAccess);
  const [folder, setFolder] = useState<FileSystemDirectoryHandle | null>(null);
  const [pickerError, setPickerError] = useState(false);
  async function pick(taskId?: number) {
    try {
      const chosen = await selectCopyFolder();
      if (taskId) queue.attach(taskId, chosen, true);
      else setFolder(chosen);
      setPickerError(false);
    } catch (error) {
      if ((error as Error).name !== "AbortError") setPickerError(true);
    }
  }
  return { canCopy, folder, setFolder, pickerError, pick };
}

function QueueMessages({
  pickerError,
  status,
  copying,
}: {
  pickerError: boolean;
  status: string | null;
  copying: string | null;
}) {
  return (
    <>
      {" "}
      {pickerError && <p role="alert">Folder access was denied. Select a writable local folder.</p>}
      <p className="fm-queue-status" role="status" aria-atomic="true">{status}</p>
      {copying && (
        <p className="fm-queue-status" role="status">
          {copying}
        </p>
      )}
    </>
  );
}

function SubmitJob({ remote, pending }: { remote: boolean; pending: boolean }) {
  return (
    <div>
      <Button variant="primary" type="submit" disabled={pending}>
        {pending ? "Submitting…" : remote ? "Queue Remote session" : "Queue tasks"}
      </Button>
    </div>
  );
}
