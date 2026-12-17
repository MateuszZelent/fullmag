"use client";

import { ArrowRight, Check, Cpu, Database, ExternalLink, FolderDown, Gpu, Layers, Laptop, RotateCcw } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import type { MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { RadioGroup, RadioGroupItem } from "@/shared/ui/RadioGroup";
import { Textarea } from "@/shared/ui/Textarea";

import type { Catalog } from "./microLabActivity";
import { useCopyFolder } from "./MicroLabJobs";
import { defaults, partitions, readPreferences, savePreferences, validTime, type Mode, type Preferences } from "./microLabPreferences";
import { MicroLabProjectPicker } from "@/kernel/remote/MicroLabProjectPicker";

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
    if (initialDraft?.projectId && catalog.projects.some((p) => p.id === initialDraft.projectId)) {
      base[mode] = { ...base[mode], project: initialDraft.projectId };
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
  const isDirty = scripts.trim().length > 0 || name[mode].trim() !== "Fullmag";
  useEffect(() => {
    onDirtyChange?.(isDirty);
  }, [isDirty, onDirtyChange]);
  const [attempted, setAttempted] = useState(false);
  const retry = useRef<{ fingerprint: string; id: string } | null>(null);
  const { canCopy, folder, setFolder, pick, pickerError } = useCopyFolder(queue);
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
    : !partition ? "Choose an available PCSS partition."
    : !name[mode].trim() ? "Enter a name."
    : !validTime(prefs.time) ? "Use HH:MM:SS between 00:00:01 and 168:00:00."
    : !remote && !validScripts(paths) ? "Enter 1–100 relative .py paths under fullmag_scratch, one per line."
    : null;

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending) return;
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
    const fingerprint = JSON.stringify(command);
    if (retry.current?.fingerprint !== fingerprint) retry.current = { fingerprint, id: crypto.randomUUID() };
    if (await queue.enqueue({ ...command, request_id: retry.current.id }, remote ? folder : null)) {
      retry.current = null;
      submitted(remote ? queue.snapshot().lastRemoteId : undefined);
    }
  }

  return (
    <form className="fm-queue-form" onSubmit={submit} aria-busy={pending}>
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
        <div className="fm-ml-line">
          <MicroLabProjectPicker id={id} projects={catalog.projects} value={prefs.project} select={project => update({ project })} />
          <label className="fm-ml-field">
            {remote ? "Session name" : "Task name"}
            <Input name="name" value={name[mode]} onChange={event => setName({ ...name, [mode]: event.target.value })} required maxLength={100} />
          </label>
        </div>
        {!catalog.projects.length && <p role="status">No projects with accessible scratch storage are available for this account.</p>}
        <div className="fm-ml-field">
          <span>Queue · PCSS <span className="fm-ml-hint">/ Slurm partition</span></span>
          <RadioGroup orientation="horizontal" aria-label="PCSS partition" className="fm-ml-partitions"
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
            <Input name="num_cpus" type="number" value={prefs.cpus || ""} min={remote ? 4 : 1} max={128} required
              onChange={event => update({ cpus: Number(event.target.value) })} />
          </label>
          <label className="fm-ml-field">
            RAM (GB)
            <Input name="memory_gb" type="number" value={prefs.memory || ""} min={1} max={1024} required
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
                <Database size={15} aria-hidden="true" /> PCSS only
              </Button>
              <Button type="button" variant="ghost" aria-pressed={!!folder} disabled={!canCopy} onClick={() => void pick()}>
                <FolderDown size={15} aria-hidden="true" /><span>{folder ? "PCSS + " + folder.name : "PCSS + local folder…"}</span>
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
        {attempted && error && <p role="alert">{error}</p>}
      </fieldset>
      <footer>
        <a href={webUi.href} target="_blank" rel="noopener noreferrer">
          WebUI on PCSS <ExternalLink size={13} aria-hidden="true" />
        </a>
        <Button type="submit" variant="primary" disabled={pending}>
          {pending ? "Submitting…" : remote ? "Queue Remote session" : "Queue tasks"}
          <ArrowRight size={15} aria-hidden="true" />
        </Button>
      </footer>
    </form>
  );
}
