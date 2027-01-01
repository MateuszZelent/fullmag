"use client";

import { ArrowRight, Check, Cpu, Database, ExternalLink, FolderDown, Gpu, Layers, Laptop, RotateCcw } from "lucide-react";
import { useEffect, useId, useState, type FormEvent } from "react";

import type { MicroLabQueue } from "@/kernel/resources/microLabQueue";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, AlertDialogTrigger,
} from "@/shared/ui/AlertDialog";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { RadioGroup, RadioGroupItem } from "@/shared/ui/RadioGroup";
import { safeRandomUuid } from "@/shared/utils/safeRandomUuid";
import { Textarea } from "@/shared/ui/Textarea";

import type { Catalog } from "./microLabActivity";
import { useMicroLabSubmission } from "./microLabSubmission";
import { useCopyFolder } from "./MicroLabJobs";
import { defaults, partitions, readPreferences, savePreferences, validTime, type Mode, type Preferences } from "./microLabPreferences";
import { MicroLabProjectPicker } from "@/kernel/remote/MicroLabProjectPicker";
import { PCSS_MINIMUM_MEMORY_GB, PCSS_MINIMUM_NUM_CPUS } from "@/shared/compute/pcssResourceLimits";

function validScripts(paths: string[]) {
  return paths.length > 0 && paths.length <= 100 && paths.every(
    path => path.endsWith(".py") && path.length <= 460 &&
      path.split("/").every(part => /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,199}$/.test(part)),
  );
}

export interface MicroLabLaunchDraft {
  readonly name?: string;
  readonly scriptPath?: string | null;
  readonly projectId?: number | null;
  readonly partition?: string | null;
}

interface Props {
  queue: MicroLabQueue;
  catalog: Catalog;
  user: number;
  mode: Mode;
  pending: boolean;
  onMode: (mode: Mode) => void;
  submitted: (id?: number) => void;
  initialDraft?: MicroLabLaunchDraft | null;
  onDirtyChange?: (dirty: boolean) => void;
}

export function MicroLabLaunchForm({
  queue,
  user,
  catalog,
  mode,
  pending,
  onMode,
  submitted,
  initialDraft,
  onDirtyChange,
}: Props) {
  const id = useId();
  const remote = mode === "remote-controlled";
  const [options, setOptions] = useState(() => {
    const base = {
      "remote-controlled": readPreferences(user, "remote-controlled", catalog),
      headless: readPreferences(user, "headless", catalog),
    };
    if (initialDraft) {
      // A clone must never send a job to an unrelated project or substitute a saved CPU queue for a missing GPU partition.
      base[mode] = {
        ...base[mode],
        project: catalog.projects.find((project) => project.id === initialDraft.projectId)?.id ?? null,
        partition: partitions(catalog).find((partition) => partition === initialDraft.partition) ?? null,
      };
    }
    return base;
  });
  const [saved, setSaved] = useState<boolean | null>(null);
  const [scripts, setScripts] = useState(() => initialDraft?.scriptPath ?? "");
  const [name, setName] = useState(() => ({
    "remote-controlled":
      mode === "remote-controlled" && initialDraft?.name ? initialDraft.name : "Fullmag",
    headless: mode === "headless" && initialDraft?.name ? initialDraft.name : "Fullmag",
  }));
  const { canCopy, folder, setFolder, pick, pickerError } = useCopyFolder(queue);
  const { unconfirmed, forget, submit: send } = useMicroLabSubmission(queue, mode);
  const isDirty = !unconfirmed && (
    scripts !== (initialDraft?.scriptPath ?? "") || name[mode] !== (initialDraft?.name || "Fullmag") || Boolean(folder)
  );
  useEffect(() => {
    onDirtyChange?.(isDirty);
  }, [isDirty, onDirtyChange]);
  const [attempted, setAttempted] = useState(false);
  const prefs = options[mode];
  const choices = partitions(catalog);
  const partition = prefs.partition && choices.includes(prefs.partition) ? prefs.partition : null;
  const project = catalog.projects.find(item => item.id === prefs.project);
  const paths = remote ? [] : scripts.split(/\r?\n/).map(line => line.trim()).filter(Boolean);
  const webUi = new URL("https://amucontainers.orion.zfns.eu.org/dashboard/jobs/create");
  webUi.searchParams.set("template", "fullmag.template");
  if (project) webUi.searchParams.set("project", String(project.id));
  if (partition && catalog.partitions) webUi.searchParams.set("partition", partition);

  function update(patch: Partial<Preferences> | null) {
    const next = patch ? { ...prefs, ...patch } : defaults(catalog);
    setOptions({ ...options, [mode]: next });
    setSaved(savePreferences(user, mode, patch ? next : null));
  }

  const error = !project ? "Choose a project with available scratch storage."
    : !partition ? "Choose an available MicroLab partition."
    : !Number.isInteger(prefs.cpus) || prefs.cpus < PCSS_MINIMUM_NUM_CPUS || prefs.cpus > 128
      ? `Choose at least ${PCSS_MINIMUM_NUM_CPUS} CPU cores for a new Fullmag allocation.`
      : !Number.isInteger(prefs.memory) || prefs.memory < PCSS_MINIMUM_MEMORY_GB || prefs.memory > 1024
        ? `Choose at least ${PCSS_MINIMUM_MEMORY_GB} GB RAM for a new Fullmag allocation.`
    : !name[mode].trim() ? "Enter a name."
    : !validTime(prefs.time) ? "Use HH:MM:SS between 00:00:01 and 168:00:00."
    : !remote && !validScripts(paths) ? "Enter 1–100 relative .py paths under fullmag_scratch, one per line."
    : null;

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending || unconfirmed) return;
    if (error || !project || !partition) {
      setAttempted(true);
      if (!project) document.getElementById(id)?.focus();
      return;
    }
    setAttempted(false);
    const command = {
      operation: "enqueue" as const, mode, project_id: project.id, scripts: paths, name: name[mode].trim(),
      num_cpus: prefs.cpus, memory_gb: prefs.memory, time_limit: prefs.time,
      ...(catalog.partitions ? { partition } : {}),
    };
    if (await send({ command: { ...command, request_id: safeRandomUuid() }, folder: remote ? folder : null })) {
      submitted(remote ? queue.snapshot().lastRemoteId : undefined);
    }
  }

  if (unconfirmed) {
    const { command, message } = unconfirmed;
    const projectName = catalog.projects.find((item) => item.id === command.project_id)?.name;
    return (
      <section aria-label="Unconfirmed submission" className="fm-ml-retry">
        <p role="alert">{message}</p>
        <div>
          <h3>{command.name}</h3>
          <p>{projectName ?? `Project #${command.project_id}`} · {command.partition ?? "Default partition"}</p>
          <p>{command.num_cpus} CPU · {command.memory_gb} GB · {command.time_limit}</p>
          {command.scripts.length > 0 && (
            <details><summary>Scripts ({command.scripts.length})</summary><pre>{command.scripts.join("\n")}</pre></details>
          )}
          {unconfirmed.folder && <p>Copy results to {unconfirmed.folder.name}</p>}
          <p>Request ID <code>{command.request_id}</code></p>
        </div>
        <p>This request stays available while you are signed in on this page.</p>
        <div className="fm-prefs-actions">
          <AlertDialog>
            <AlertDialogTrigger asChild>
              <Button disabled={pending} size="sm" type="button" variant="secondary">Start over</Button>
            </AlertDialogTrigger>
            <AlertDialogContent>
              <AlertDialogHeader>
                <AlertDialogTitle>Forget this retry?</AlertDialogTitle>
                <AlertDialogDescription>
                  MicroLab may already have accepted this request. Check the queue first. Submitting a new request can create another job.
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>Keep request</AlertDialogCancel>
                <AlertDialogAction disabled={pending} onClick={() => forget(unconfirmed)} variant="danger">Start over</AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
          <Button disabled={pending} onClick={async () => {
            if (await send(unconfirmed)) submitted(remote ? queue.snapshot().lastRemoteId : undefined);
          }} size="sm" type="button" variant="primary">
            {pending ? "Retrying…" : "Retry same request"}
          </Button>
        </div>
      </section>
    );
  }

  return (
    <form className="fm-queue-form" onSubmit={submit} aria-busy={pending} noValidate>
      <fieldset disabled={pending}>
        <div className="fm-ml-modes" role="group" aria-label="Job type">
          {(["remote-controlled", "headless"] as const).map(item => (
            <Button type="button" variant="ghost" key={item} aria-pressed={mode === item}
              onClick={() => { onMode(item); setAttempted(false); setSaved(null); }}>
              {item === "remote-controlled"
                ? <><Laptop size={16} aria-hidden="true" />Remote session</>
                : <><Layers size={16} aria-hidden="true" />Headless tasks</>}
            </Button>
          ))}
        </div>
        {initialDraft && (!project || !partition) && (
          <p role="status">Review the project and partition. The original selection is unavailable.</p>
        )}
        <div className="fm-ml-line">
          <MicroLabProjectPicker id={id} projects={catalog.projects} value={prefs.project} select={project => update({ project })} />
          <label className="fm-ml-field">
            {remote ? "Session name" : "Task name"}
            <Input name="name" value={name[mode]} onChange={event => setName({ ...name, [mode]: event.target.value })} required maxLength={100} />
          </label>
        </div>
        {!catalog.projects.length && <p role="status">No projects with accessible scratch storage are available for this account.</p>}
        <div className="fm-ml-field">
          <span>Queue · MicroLab <span className="fm-ml-hint">/ Slurm partition</span></span>
          <RadioGroup orientation="horizontal" aria-label="MicroLab partition" className="fm-ml-partitions"
            value={partition ?? ""} onValueChange={value => update({ partition: choices.find(item => item === value) ?? null })}>
            {choices.map(item => (
              <RadioGroupItem value={item} key={item} tabIndex={partition === item || (!partition && choices[0] === item) ? 0 : -1}>
                {item === "proxima" ? <Gpu aria-hidden="true" size={19} /> : <Cpu aria-hidden="true" size={19} />}
                <strong>{item === "standard" ? "Standard" : item === "proxima-cpu" ? "Proxima CPU" : "Proxima"}</strong>
                <small>{item === "proxima" ? "1 × H100 GPU" : "CPU only"}</small>
              </RadioGroupItem>
            ))}
          </RadioGroup>
        </div>
        <div className="fm-ml-resources">
          <label className="fm-ml-field">
            CPUs
            <Input aria-invalid={attempted && (!Number.isInteger(prefs.cpus) || prefs.cpus < PCSS_MINIMUM_NUM_CPUS || prefs.cpus > 128) ? "true" : undefined}
              name="num_cpus" type="number" value={prefs.cpus || ""} min={PCSS_MINIMUM_NUM_CPUS} max={128} required
              onChange={event => update({ cpus: Number(event.target.value) })} />
          </label>
          <label className="fm-ml-field">
            RAM (GB)
            <Input aria-invalid={attempted && (!Number.isInteger(prefs.memory) || prefs.memory < PCSS_MINIMUM_MEMORY_GB || prefs.memory > 1024) ? "true" : undefined}
              name="memory_gb" type="number" value={prefs.memory || ""} min={PCSS_MINIMUM_MEMORY_GB} max={1024} required
              onChange={event => update({ memory: Number(event.target.value) })} />
          </label>
          <label className="fm-ml-field">
            Time limit
            <Input name="time_limit" value={prefs.time} placeholder="HH:MM:SS" maxLength={9} required
              onChange={event => update({ time: event.target.value })} />
          </label>
        </div>
        {remote ? (
          <div className="fm-ml-field">
            <span>Results</span>
            <div className="fm-ml-destination" role="group" aria-label="Result storage">
              <Button type="button" variant="ghost" aria-pressed={!folder} onClick={() => setFolder(null)}>
                <Database size={15} aria-hidden="true" /> MicroLab only
              </Button>
              <Button type="button" variant="ghost" aria-pressed={!!folder} disabled={!canCopy} onClick={() => void pick()}>
                <FolderDown size={15} aria-hidden="true" /><span>{folder ? "MicroLab + " + folder.name : "MicroLab + local folder…"}</span>
              </Button>
            </div>
            <p>{!canCopy ? "Local copies require Chrome or Edge with folder access on localhost."
              : folder ? "Completed results are copied while signed in. Choose the same folder to resume."
              : "Results stay in the project’s scratch space. Local copies are optional."}</p>
            {pickerError && <p role="alert">Folder access was denied. Select a writable local folder.</p>}
          </div>
        ) : (
          <label className="fm-ml-field">
            <span className="fm-ml-label">Python scripts <span>{paths.length}/100</span></span>
            <Textarea value={scripts} onChange={event => setScripts(event.target.value)} required rows={3}
              placeholder={"experiment.py\nseries/run_02.py"} />
            <span className="fm-ml-hint">One path per task, relative to workspace/scratch/fullmag_scratch.</span>
          </label>
        )}
        <div className="fm-ml-save">
          <span role="status">
            {saved !== false && <Check size={14} aria-hidden="true" />}
            {saved === false ? "Current settings not saved" : "Project and resources auto-save on this device"}
          </span>
          <Button type="button" size="sm" variant="ghost" onClick={() => update(null)}>
            <RotateCcw size={12} aria-hidden="true" /> Reset
          </Button>
        </div>
        {attempted && error && <p id={`${id}-validation`} role="alert">{error}</p>}
      </fieldset>
      <footer>
        <a href={webUi.href} target="_blank" rel="noopener noreferrer">
          WebUI on MicroLab <ExternalLink size={13} aria-hidden="true" />
        </a>
        <Button type="submit" variant="primary" disabled={pending}>
          {pending ? "Submitting…" : remote ? "Queue Remote session" : "Queue tasks"}
          <ArrowRight size={15} aria-hidden="true" />
        </Button>
      </footer>
    </form>
  );
}
