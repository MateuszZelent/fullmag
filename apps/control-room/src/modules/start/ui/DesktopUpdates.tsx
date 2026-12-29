"use client";

import { ArrowDownToLine, ChevronUp, Package } from "lucide-react";
import { useEffect, useId, useState, type ReactNode } from "react";

import { Button } from "@/shared/ui/Button";
import { Popover, PopoverContent, PopoverTrigger } from "@/shared/ui/Popover";
import { Switch } from "@/shared/ui/Switch";

import { desktopUpdate, type DesktopUpdate, type UpdateRequest } from "../model/desktopUpdates";

const profileNames = { reference: "CPU", native: "CUDA", "native-mpi": "CUDA + MPI" };

function statusText(report: DesktopUpdate): string {
  switch (report.status) {
    case "available": return `Fullmag ${report.version} is available.`;
    case "unavailable": return "Could not check GitHub Releases. Try again when you’re online.";
    case "idle": return "Automatic checks are off.";
    case "current": return "No newer compatible release found.";
  }
}

interface UpdateDetailsProps {
  readonly report: DesktopUpdate;
  readonly pending: UpdateRequest["kind"] | null;
  readonly message: string | null;
  readonly request: (action: UpdateRequest) => void;
}

export function UpdateDetails({ report, pending, message, request }: UpdateDetailsProps) {
  const id = useId();
  const platform = report.platform === "windows-x86_64" ? "Windows" : "Linux";
  return (
    <>
      <div>
        <strong>Fullmag {report.installed}</strong>
        <div className="fm-start-updates__meta">{platform} · {profileNames[report.solver_profile]}</div>
      </div>
      <div role="status">
        {pending === "check" ? "Checking GitHub Releases…" : message ?? statusText(report)}
      </div>
      {report.status === "available" ? (
        <Button
          aria-disabled={pending !== null || undefined}
          onClick={() => request({ kind: "download", version: report.version })}
          size="sm"
          type="button"
          variant="primary"
        >
          <ArrowDownToLine aria-hidden="true" size={14} />
          Download for {platform}
        </Button>
      ) : null}
      <div className="fm-start-updates__preference">
        <label htmlFor={id}>Check automatically</label>
        <Switch
          aria-disabled={pending !== null || undefined}
          checked={report.automatic}
          id={id}
          onCheckedChange={(enabled) => request({ kind: "configure", enabled })}
        />
      </div>
      <div className="fm-start-updates__meta">
        Checks GitHub Releases when Home opens. Downloads open in your browser. Extract the complete archive to a new folder.
      </div>
      <Button
        aria-disabled={pending !== null || undefined}
        onClick={() => request({ kind: "check" })}
        size="sm"
        type="button"
        variant="secondary"
      >
        Check now
      </Button>
    </>
  );
}

export function DesktopUpdates({ fallback }: { readonly fallback: ReactNode }) {
  const [report, setReport] = useState<DesktopUpdate | null>(null);
  const [pending, setPending] = useState<UpdateRequest["kind"] | null>(null);
  const [message, setMessage] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    void desktopUpdate({ kind: "startup" }).then((result) => {
      if (active && result) setReport(result);
    }).catch(() => {
      // External pages and older builds have no desktop update command.
    });
    return () => { active = false; };
  }, []);

  const request = async (action: UpdateRequest) => {
    if (pending) return;
    setPending(action.kind);
    setMessage(null);
    try {
      const result = await desktopUpdate(action);
      if (!result) throw new Error("Missing update status");
      setReport(result);
      if (action.kind === "download") setMessage("Download requested in your browser.");
    } catch {
      setMessage(action.kind === "download" ? "Could not open the download. Check again."
        : action.kind === "configure" ? "Could not save your update preference." : "Could not check GitHub Releases.");
    } finally {
      setPending(null);
    }
  };

  if (!report) return fallback;
  const available = report.status === "available";
  const Icon = available ? ArrowDownToLine : Package;
  const label = available ? `Update available · ${report.version}` : report.installed;
  return (
    <span className="fm-start-status__item fm-start-updates" data-status={report.status}>
      <Popover>
        <PopoverTrigger asChild>
          <Button
            aria-label={`Desktop updates, ${label}`}
            className="fm-start-updates__trigger"
            size="sm"
            type="button"
            variant="ghost"
          >
            <Icon aria-hidden="true" size={13} />
            <span>{label}</span>
            <ChevronUp aria-hidden="true" size={12} />
          </Button>
        </PopoverTrigger>
        <PopoverContent align="end" aria-label="Desktop updates" className="fm-start-updates__panel" side="top">
          <UpdateDetails message={message} pending={pending} report={report} request={request} />
        </PopoverContent>
      </Popover>
    </span>
  );
}
