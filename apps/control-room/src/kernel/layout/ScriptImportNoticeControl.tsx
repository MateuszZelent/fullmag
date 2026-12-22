"use client";

import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { AlertTriangle, CheckCircle2, X } from "lucide-react";

import { Button } from "@/shared/ui/Button";
import { Popover, PopoverContent, PopoverTrigger } from "@/shared/ui/Popover";
import { toast } from "@/shared/ui/toastStore";
import { keyedOccurrences } from "@/shared/utils/keyedOccurrences";

import { useKernel } from "../KernelContext";
import type { ScriptImportNotice } from "../persistence/ProjectDocumentController";
import { describeScriptImportNotice } from "./scriptImportNotice";

const noSubscription = () => () => {};
const noNotice = (): ScriptImportNotice | null => null;

/**
 * Compact header status chip + floating Radix popover for script-import
 * round-trip fidelity. Lives inside `.fm-header__actions` beside
 * `ProjectDocumentStatus` so it never injects a flow banner above the app bar
 * or displaces the workspace shell.
 */
export function ScriptImportNoticeControl() {
  const controller = useKernel().projectDocument;
  const notice = useSyncExternalStore(
    controller?.subscribe ?? noSubscription,
    controller?.getScriptImportNotice ?? noNotice,
    noNotice,
  );
  const [open, setOpen] = useState(false);
  const toastedKeyRef = useRef<string | null>(null);

  useEffect(() => {
    if (!notice) {
      toastedKeyRef.current = null;
      return;
    }
    const key = `${notice.projectId}:${notice.sha256}:${notice.fidelity.round_trip}`;
    if (toastedKeyRef.current === key) return;
    toastedKeyRef.current = key;
    const view = describeScriptImportNotice(notice);
    if (view.fidelity.tone === "ok") {
      toast.success(view.fidelity.headline, view.summary);
    } else {
      toast.warning(view.fidelity.headline, view.summary);
    }
  }, [notice]);

  if (!controller || !notice) return null;

  const view = describeScriptImportNotice(notice);
  const ok = view.fidelity.tone === "ok";

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          aria-label={`${view.fidelity.headline} — inspect script import details`}
          className="fm-header__import-fidelity"
          data-script-import-fidelity={notice.fidelity.round_trip}
          data-tone={view.fidelity.tone}
          title={view.summary}
          type="button"
        >
          {ok ? (
            <CheckCircle2 aria-hidden="true" size={13} />
          ) : (
            <AlertTriangle aria-hidden="true" size={13} />
          )}
          <span className="fm-header__import-fidelity-label">
            {view.fidelity.headline}
          </span>
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        aria-label="Script import fidelity"
        className="fm-import-fidelity-popover"
        sideOffset={8}
      >
        <div className="fm-import-fidelity-popover__head">
          <span
            className="fm-import-fidelity-popover__title"
            data-tone={view.fidelity.tone}
          >
            {ok ? (
              <CheckCircle2 aria-hidden="true" size={15} />
            ) : (
              <AlertTriangle aria-hidden="true" size={15} />
            )}
            <span>{view.fidelity.headline}</span>
          </span>
          <Button
            aria-label="Close script import details"
            onClick={() => setOpen(false)}
            size="icon"
            type="button"
            variant="ghost"
          >
            <X aria-hidden="true" size={14} />
          </Button>
        </div>
        <p className="fm-import-fidelity-popover__summary">{view.summary}</p>
        <p className="fm-import-fidelity-popover__detail">{view.fidelity.detail}</p>
        {view.fidelity.notes.length > 0 ? (
          <details className="fm-import-fidelity-popover__details">
            <summary>Details ({view.fidelity.notes.length})</summary>
            <ul>
              {keyedOccurrences(view.fidelity.notes, (note) => note).map(
                ({ item: note, key }) => (
                  <li key={key}>{note}</li>
                ),
              )}
            </ul>
          </details>
        ) : null}
        <div className="fm-import-fidelity-popover__foot">
          <Button
            onClick={() => {
              setOpen(false);
              controller.dismissScriptImportNotice();
            }}
            size="sm"
            type="button"
            variant="secondary"
          >
            Dismiss
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}
