"use client";

import { Maximize2 } from "lucide-react";
import { useRef, useState } from "react";

import { AssemblyModel } from "@/kernel/layout/SessionAssembly";
import { Button } from "@/shared/ui/Button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";

// Always identify this as an illustration. The collection has no model or field data.
export function StudyIllustration() {
  const zoom = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [view, setView] = useState("Vectors");
  const [replay, setReplay] = useState(0);
  const mesh = view === "Mesh";
  return (
    <div className="fm-study-art">
      <div className="fm-study-art__object" aria-hidden="true" />
      <button
        className="fm-study-art__zoom"
        ref={zoom}
        type="button"
        aria-label="Explore the sample nanoring"
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
      >
        <Maximize2 size={16} aria-hidden="true" />
      </button>
      <span className="fm-study-art__caption">Sample model</span>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="fm-home-dialog fm-study-preview"
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            zoom.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>Nanoring</DialogTitle>
            <DialogDescription>
              Illustrative geometry. This preview is independent of your project and its results.
            </DialogDescription>
          </DialogHeader>
          {view === "Assembly" ? (
            <AssemblyModel failed={false} key={replay} />
          ) : (
            <div
              className="fm-study-art__object"
              data-mesh={mesh}
              role="img"
              aria-label={
                mesh ? "Sample nanoring with mesh lines" : "Sample nanoring with vector arrows"
              }
            />
          )}
          <DialogFooter>
            <div role="group" aria-label="Model display">
              {["Vectors", "Mesh", "Assembly"].map((label) => (
                <Button
                  key={label}
                  variant={view === label ? "secondary" : "ghost"}
                  type="button"
                  aria-pressed={view === label}
                  onClick={() => setView(label)}
                >
                  {label}
                </Button>
              ))}
              {view === "Assembly" && (
                <Button variant="ghost" type="button" onClick={() => setReplay((n) => n + 1)}>
                  Replay
                </Button>
              )}
            </div>
            <Button type="button" variant="primary" onClick={() => setOpen(false)}>
              Done
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
