"use client";

import { ChevronRight, Cpu } from "lucide-react";
import { useRef } from "react";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import {
  ComputeEnvironmentWidget,
  type ComputeEnvironmentWidgetProps,
} from "./ComputeEnvironmentWidget";

export function ComputeDock({
  open,
  onOpenChange: setOpen,
  ...props
}: ComputeEnvironmentWidgetProps & {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const { compute, error, stale, onConfigure } = props;
  const trigger = useRef<HTMLButtonElement>(null);
  const gpu = compute?.gpus[0];
  const hasMemory =
    gpu && gpu.vramTotalBytes > 0 && gpu.vramFreeBytes >= 0 && gpu.vramFreeBytes <= gpu.vramTotalBytes;
  const used = hasMemory ? (gpu.vramTotalBytes - gpu.vramFreeBytes) / 1e9 : null;
  const reading = error ? "Probe unavailable" : stale ? "Last reading" : "Compute host";
  const name =
    gpu?.name.replace(/^NVIDIA\s+GeForce\s+/i, "") ||
    (compute?.cpuThreads ? compute.cpuThreads + " CPU threads" : "Host details");
  return (
    <div className="fm-start__compute-dock">
      <button
        className="fm-compute-trigger"
        ref={trigger}
        aria-haspopup="dialog"
        type="button"
        onClick={() => setOpen(true)}
      >
        <Cpu size={16} aria-hidden="true" />
        <strong>{reading}</strong>
        <ChevronRight size={14} aria-hidden="true" />
        <span>{name}</span>
        {gpu && used !== null && (
          <span className="fm-compute-reading">
            <meter min={0} max={gpu.vramTotalBytes / 1e9} value={used} aria-label="GPU memory in GB" />
            {used.toFixed(1)} / {(gpu.vramTotalBytes / 1e9).toFixed(1)} GB
          </span>
        )}
      </button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent
          className="fm-home-dialog fm-compute-dialog"
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            trigger.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>Compute host</DialogTitle>
            <DialogDescription>
              Hardware readings and solver availability for this connection.
            </DialogDescription>
          </DialogHeader>
          <div className="fm-dialog__body">
            <ComputeEnvironmentWidget
              {...props}
              onConfigure={() => {
                setOpen(false);
                onConfigure();
              }}
            />
          </div>
          <DialogFooter>
            <Button type="button" onClick={() => setOpen(false)}>
              Done
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
