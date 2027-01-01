"use client";

import { microLabMessage } from "@/kernel/remote/microLabDisplay";
import { useEffect, useId, useState } from "react";
import { Clock3, FileText, RefreshCw } from "lucide-react";

import type { MicroLabQueue } from "@/kernel/resources/microLabQueue";
import { Button } from "@/shared/ui/Button";

import type { Workload } from "./microLabActivity";

const stamp = new Intl.DateTimeFormat(undefined, {
  day: "2-digit", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
});

function Timestamp({ label, date }: { label: string; date?: string | null }) {
  if (!date) return null;
  const ms = Date.parse(date);
  if (!Number.isFinite(ms)) return null;
  return <span>{label} <time dateTime={date} title={new Date(ms).toLocaleString(undefined, { timeZoneName: "short" })}>
    {stamp.format(ms)}
  </time></span>;
}

function duration(ms: number) {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
    .map(value => String(value).padStart(2, "0")).join(":");
}

function Countdown({ start, end }: { start?: string | null; end?: string | null }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const elapsed = now - Date.parse(start ?? "");
  const remaining = Date.parse(end ?? "") - now;
  return (
    <>
      {Number.isFinite(elapsed) && <span>Elapsed <strong>{duration(elapsed)}</strong></span>}
      {Number.isFinite(remaining) && <span className="fm-ml-left">
        {remaining > 0 ? <>Left <strong>{duration(remaining)}</strong></> : "Checking time limit"}
      </span>}
    </>
  );
}

export function JobTimeline({ job }: { job: Workload }) {
  const data = job.record;
  if (!data) return null;
  return (
    <div className="fm-ml-timeline">
      <Clock3 aria-hidden="true" className="fm-ml-timeline__icon" size={13} />
      <div className="fm-ml-timeline__items">
        <Timestamp label="Queued" date={data.created_at} />
        <Timestamp label="Started" date={data.started_at} />
        {!data.started_at && data.submitted_at && <Timestamp label="Submitted" date={data.submitted_at} />}
        {job.phase === "Running" && (data.started_at || data.expires_at) &&
          <Countdown start={data.started_at} end={data.expires_at} />}
        {job.phase === "Running" && !data.expires_at && <span>Time left unavailable</span>}
        <Timestamp label="Finished" date={data.finished_at} />
        {data.exit_code != null && <span>Exit code <strong>{data.exit_code}</strong></span>}
        {data.retry_count > 0 && <span>Retries <strong>{data.retry_count}</strong></span>}
        <Timestamp label="Next retry" date={data.next_retry_at} />
        {data.error_code && <span className="fm-ml-cause">{data.error_code.replaceAll("_", " ").toLowerCase()}</span>}
        {job.phase === "Ended" && !job.slurm && <span>No Slurm ID</span>}
      </div>
    </div>
  );
}

type Tail = Awaited<ReturnType<MicroLabQueue["readLog"]>>;

export function JobLog({ job, queue }: { job: Workload; queue: MicroLabQueue }) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const [tail, setTail] = useState<Tail | "loading" | "error" | null>(null);
  async function load() {
    setTail("loading");
    try {
      setTail(await queue.readLog(job.kind === "WebUI" ? "session" : "task", job.id, job.slurm));
    } catch {
      setTail("error");
    }
  }
  return (
    <>
      <Button type="button" className="fm-ml-log-toggle" variant="ghost" size="sm" aria-expanded={open}
        aria-controls={open ? id : undefined} aria-label={`Log for ${job.name} #${job.id}`}
        onClick={() => {
          if (!open && tail !== "loading") void load();
          setOpen(!open);
        }}>
        <FileText size={14} aria-hidden="true" /> Log
      </Button>
      {open && <section className="fm-ml-log" id={id} aria-label={`Job log #${job.id}`}>
        <header>
          <strong>{job.slurm ? `MicroLab · Slurm ${job.slurm}` : `MicroLab · #${job.id}`}</strong>
          <Button type="button" variant="ghost" size="sm" disabled={tail === "loading"} onClick={() => void load()}>
            <RefreshCw size={13} aria-hidden="true" /> Refresh log
          </Button>
        </header>
        {tail === "loading" && <p role="status">Loading log…</p>}
        {tail === "error" && <p role="alert">Could not read the log. Refresh the queue and check access.</p>}
        {tail && typeof tail === "object" && <>
          {tail.diagnostic && <p role="status">{microLabMessage(tail.diagnostic)}</p>}
          {tail.truncated && <p>Showing the end of each log, up to 16 KiB.</p>}
          {tail.stderr && <><strong>Standard error</strong><pre tabIndex={0}>{tail.stderr}</pre></>}
          {tail.stdout && <><strong>Standard output</strong><pre tabIndex={0}>{tail.stdout}</pre></>}
        </>}
      </section>}
    </>
  );
}
