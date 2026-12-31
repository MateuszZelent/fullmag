"use client";

import { ChevronDown, LogOut, Server, Trash2 } from "lucide-react";

import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, AlertDialogTrigger,
} from "@/shared/ui/AlertDialog";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader,
  DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";

export function MicroLabAccessAction({ forget, compact, disabled, onConfirm }: {
  readonly forget?: boolean;
  readonly compact?: boolean;
  readonly disabled?: boolean;
  readonly onConfirm: () => Promise<void>;
}) {
  const Icon = forget ? Trash2 : LogOut;
  const title = forget ? "Forget saved host token" : "Sign out of MicroLab";
  return (
    <AlertDialog>
      <AlertDialogTrigger asChild>
        <Button
          aria-label={compact ? title : undefined}
          disabled={disabled}
          size={compact ? "icon" : "sm"}
          title={title}
          type="button"
          variant="ghost"
        >
          <Icon aria-hidden="true" size={15} />
          {!compact && (forget ? title : "Sign out")}
        </Button>
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}?</AlertDialogTitle>
          <AlertDialogDescription>
            {forget
              ? "This removes the saved token for all local Fullmag instances using this profile. You’ll need a CLI token to sign in again."
              : "Remote allocations will keep running. Sign in again to check their status."}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{forget ? "Keep access" : "Stay signed in"}</AlertDialogCancel>
          <AlertDialogAction variant="danger" onClick={() => void onConfirm()}>{forget ? "Forget token" : "Sign out"}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

export function MicroLabConnection({ username, status, saved, lastSync, expiry, onSettings }: {
  readonly username: string;
  readonly status: "Connected" | "Sync paused" | "Stale";
  readonly saved: boolean;
  readonly lastSync: number | null;
  readonly expiry: string;
  readonly onSettings: () => void;
}) {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <button aria-label="MicroLab connection" className="fm-ml-account" data-healthy={status === "Connected"} type="button">
          <span className="fm-ml-emblem"><Server aria-hidden="true" size={20} /></span>
          <span>
            <strong>PCSS MicroLab <ChevronDown aria-hidden="true" size={13} /></strong>
            <span>@{username} · {status}</span>
          </span>
        </button>
      </DialogTrigger>
      <DialogContent className="fm-home-dialog fm-prefs-link-dialog">
        <DialogHeader>
          <DialogTitle>MicroLab connection</DialogTitle>
          <DialogDescription>PCSS · @{username}</DialogDescription>
        </DialogHeader>
        <dl className="fm-prefs-connection">
          <div><dt>Connection</dt><dd>{status}</dd></div>
          <div><dt>Last sync</dt><dd>{lastSync ? new Date(lastSync).toLocaleString() : "No reading"}</dd></div>
          <div><dt>Access expires</dt><dd>{expiry}</dd></div>
          <div><dt>Saved host token</dt><dd>{saved ? "Yes" : "No"}</dd></div>
        </dl>
        <DialogFooter>
          <DialogClose asChild><Button type="button" variant="secondary">Close</Button></DialogClose>
          <DialogClose asChild><Button onClick={onSettings} type="button">Account settings</Button></DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
