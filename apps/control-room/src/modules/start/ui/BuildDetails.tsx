"use client";

import { Box, Check, Copy, RefreshCw } from "lucide-react";
import { useRef, useState } from "react";

import type { ApiBuildIdentity } from "@/kernel/api/buildIdentity";
import type { ResourceResult } from "@/kernel/resources/resourceTypes";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

type Build = ResourceResult<ApiBuildIdentity | null>;
const formatDate = new Intl.DateTimeFormat("en-GB", {
  day: "numeric",
  month: "short",
  year: "numeric",
  timeZone: "UTC",
});

export function BuildStamp({ build, onOpen }: { readonly build: Build; readonly onOpen: () => void }) {
  const info = build.data;
  return (
    <button className="fm-build-stamp" onClick={onOpen} type="button" aria-haspopup="dialog">
      <Box aria-hidden="true" size={14} />
      <span>API build</span>
      {info?.gitCommit && <code>{info.gitCommit.slice(0, 8)}</code>}
      {info?.builtAtUtc && (
        <time dateTime={info.builtAtUtc}>{formatDate.format(new Date(info.builtAtUtc))}</time>
      )}
      {!info?.gitCommit && !info?.builtAtUtc && (
        <span>{build.status === "loading" ? "Checking…" : "Unavailable"}</span>
      )}
      {build.refreshError && <span>Stale</span>}
    </button>
  );
}

export function BuildDetails({
  build,
  open,
  onOpenChange,
}: {
  readonly build: Build;
  readonly open: boolean;
  readonly onOpenChange: (value: boolean) => void;
}) {
  const opener = useRef<HTMLElement | null>(null);
  const [copied, setCopied] = useState<"idle" | "success" | "failed">("idle");
  const info = build.data;
  const fields = [
    ["Commit", info?.gitCommit],
    ["Built at (UTC)", info?.builtAtUtc],
    ["Source snapshot (SHA-256)", info?.sourceSnapshot],
    ["Working tree", info?.worktreeState],
  ];
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(
        fields.map(([name, value]) => name + ": " + (value || "Unavailable")).join("\n"),
      );
      setCopied("success");
    } catch {
      setCopied("failed");
    }
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(value) => {
        setCopied("idle");
        onOpenChange(value);
      }}
    >
      <DialogContent className="fm-home-dialog"
        onOpenAutoFocus={() => {
          opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        }}
        onCloseAutoFocus={(event) => {
          if (!opener.current?.isConnected) return;
          event.preventDefault();
          opener.current.focus();
        }}
      >
        <DialogHeader>
          <DialogTitle>API build details</DialogTitle>
          <DialogDescription>
            Version reported by the connected Fullmag server. Times are in UTC.
          </DialogDescription>
        </DialogHeader>
        {info ? (
          <dl className="fm-build-fields">
            {fields.map(([name, value]) => (
              <div key={name}>
                <dt>{name}</dt>
                <dd>{value || "Unavailable"}</dd>
              </div>
            ))}
          </dl>
        ) : (
          <p role="status">
            {build.status === "loading"
              ? "Checking the server…"
              : "This server did not return build details. Check your connection and refresh."}
          </p>
        )}
        {build.refreshError && <p role="alert">Refresh failed. Showing the last known build.</p>}
        <span role="status">
          {copied === "failed"
            ? "Clipboard unavailable. Select and copy the values above."
            : copied === "success"
              ? "Build details copied."
              : ""}
        </span>
        <DialogFooter>
          <Button
            type="button"
            variant="ghost"
            disabled={build.status === "loading"}
            onClick={() => {
              setCopied("idle");
              build.refetch();
            }}
          >
            <RefreshCw size={14} aria-hidden="true" /> Refresh
          </Button>
          {info && (
            <Button type="button" variant="secondary" onClick={() => void copy()}>
              {copied === "success" ? (
                <Check size={14} aria-hidden="true" />
              ) : (
                <Copy size={14} aria-hidden="true" />
              )}{" "}
              Copy details
            </Button>
          )}
          <Button
            type="button"
            variant="primary"
            onClick={() => {
              setCopied("idle");
              onOpenChange(false);
            }}
          >
            Done
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
