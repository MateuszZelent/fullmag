"use client";

import { useEffect, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { ExternalLink, FolderDown, Monitor, Play } from "lucide-react";
import { localCopyAvailable, selectCopyFolder } from "@/kernel/resources/microLabCopy";
import type { Enqueue, MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { Textarea } from "@/shared/ui/Textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/shared/ui/Select";

type Props = { queue: MicroLabQueue; refresh: () => Promise<void> };

export function MicroLabQueuePanel({ queue, refresh }: Props) {
  const { catalog, pending, status, copying } = useSyncExternalStore(
    queue.subscribe,
    queue.snapshot,
    queue.snapshot,
  );
  const [mode, setMode] = useState<Enqueue["mode"]>("remote-controlled");
  const [project, setProject] = useState("");
  const [folder, setFolder] = useState<FileSystemDirectoryHandle | null>(null);
  const [scripts, setScripts] = useState("");
  const [pickerError, setPickerError] = useState(false);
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
  const valid =
    Boolean(catalog?.projects.some((p) => String(p.id) === projectId)) &&
    (remote ||
      (paths.length > 0 &&
        paths.length <= 100 &&
        paths.every(
          (p) =>
            p.endsWith(".py") &&
            p.length <= 460 &&
            p.split("/").every((part) => /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,199}$/.test(part)),
        )));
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
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!valid || pending) return;
    const fields = new FormData(event.currentTarget);
    const command = {
      operation: "enqueue" as const,
      mode,
      project_id: Number(projectId),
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
  if (!catalog) return status ? <p role="status">{status}</p> : null;
  const webUi = new URL("https://amucontainers.orion.zfns.eu.org/dashboard/jobs/create");
  webUi.searchParams.set("template", "fullmag.template");
  if (projectId) webUi.searchParams.set("project", projectId);
  const recent = catalog.workers;
  return (
    <section className="fm-start-section fm-start-microlab" aria-label="Fullmag queue">
      {catalog.enabled ? (
        <form className="fm-queue-form" onSubmit={submit}>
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
            <span>proxima · 1 × H100</span>
          </div>
          <p>
            {remote
              ? "A Remote tab will open here when PCSS assigns the GPU. Stop the worker in MicroLab to release it early."
              : "One Python script per task. The allocation ends with the calculation, even when the script requests Wait for Compute."}
          </p>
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
              <Input name="num_cpus" type="number" defaultValue={5} min={1} max={32} required />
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
            <>
              <div className="fm-queue-actions">
                <span>Results</span>
                <Button type="button" size="sm" aria-pressed={!folder} onClick={() => setFolder(null)}>
                  PCSS only
                </Button>
                <Button
                  type="button"
                  size="sm"
                  aria-pressed={!!folder}
                  disabled={!localCopyAvailable()}
                  onClick={() => void pick()}
                >
                  <FolderDown size={14} aria-hidden="true" />{" "}
                  {folder ? "PCSS + " + folder.name : "PCSS + local folder…"}
                </Button>
              </div>
              <p>
                {!localCopyAvailable()
                  ? "Automatic copies require a browser with local folder access, such as Chrome or Edge on localhost."
                  : folder
                    ? "Keep Fullmag signed in. Completed results in the worker output folder are copied automatically. Select the same folder to resume."
                    : "Results stay in this project’s scratch space. You can enable local copies later."}
              </p>
            </>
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
          <div>
            <Button variant="primary" type="submit" disabled={!valid || pending}>
              {pending ? "Submitting…" : remote ? "Queue Remote session" : "Queue tasks"}
            </Button>
          </div>
        </form>
      ) : (
        <p className="fm-start-list-empty">
          The PCSS queue is waiting for a verified Fullmag release with Remote support.
        </p>
      )}
      {pickerError && <p role="alert">Folder access was denied. Select a writable local folder.</p>}
      {status && <p className="fm-queue-status" role="status">{status}</p>}
      {copying && <p className="fm-queue-status" role="status">{copying}</p>}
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
                  {localCopyAvailable() && (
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
    </section>
  );
}
