"use client";

import { Archive, Box, Check, Copy, FileCode2, FileDiff, PencilLine, Triangle } from "lucide-react";
import { useId, useRef, useState } from "react";

import { stlScaleToSi, validateStlImport, type StlLengthUnit } from "@/kernel/authoring/importedStlImport";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter, DialogHeader,
  DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { Textarea } from "@/shared/ui/Textarea";

import { formatBytes } from "../model/recentIndex";
import { SCRIPT_PROJECT_MAX_BYTES, utf8Length, type ProjectCreator, type ScriptProjectSource } from "../model/scriptProject";
import { CreateProjectAction } from "../ui/CreateProjectAction";
import { scriptError, type ImportReview } from "./ImportSection.model";

export function ImportProgress({ finished }: { readonly finished: boolean }) {
  const active = finished ? 2 : 1;
  return (
    <ol aria-label="Import progress" className="fm-data-steps">
      {["Source", "Review", "Finish"].map((label, index) => (
        <li aria-current={index === active ? "step" : undefined} key={label}>
          <span>{index < active ? <Check aria-hidden="true" size={14} /> : index + 1}</span>{label}
        </li>
      ))}
    </ol>
  );
}

export function ImportFacts({ review }: { readonly review: ImportReview }) {
  const name = review.kind === "stl" ? review.file.name :
    review.kind === "python" ? review.source.fileName : review.fileName;
  const text = review.kind === "python" ? review.source.text : review.kind === "mx3" ? review.text : null;
  const archive = review.kind === "archive" ? review : null;
  const serverPath = typeof archive?.source === "string" ? archive.source : null;
  const size = review.kind === "stl" ? review.file.size :
    archive && typeof archive.source !== "string" ? archive.source.size :
    text != null ? utf8Length(text) : undefined;
  const kind = archive?.summary?.manifest === "session" ? "Session archive" :
    { python: "Python study", mx3: "MuMax3 script", archive: "Fullmag archive", stl: "STL surface" }[review.kind];
  const Icon = archive?.summary?.manifest === "session" ? Archive :
    { python: FileCode2, mx3: FileDiff, archive: Box, stl: Triangle }[review.kind];
  return (
    <aside className="fm-data-panel fm-data-facts">
      <div aria-hidden="true" className="fm-data-kind">
        <Icon size={42} strokeWidth={1.5} />
        <code>{name.slice(name.lastIndexOf("."))}</code>
      </div>
      <div className="fm-data-pad">
        <div><h2>{name}</h2><p>{kind}</p></div>
        <dl>
          <div><dt>Source</dt><dd>{"origin" in review ? review.origin : serverPath ? "Server" : "Local file"}</dd></div>
          {size !== undefined ? <div><dt>Size</dt><dd>{formatBytes(size)}</dd></div> : null}
          {text !== null ? <div><dt>Lines</dt><dd>{text.split(/\r\n?|\n/).length.toLocaleString("en-US")}</dd></div> : null}
          {review.kind === "stl" && review.summary ? (
            <div><dt>Triangles</dt><dd>{review.summary.triangles.toLocaleString("en-US")}</dd></div>
          ) : null}
        </dl>
        {serverPath ? <code>{serverPath}</code> : null}
      </div>
    </aside>
  );
}

export function SourceWell({ text, title }: { readonly text: string; readonly title: string }) {
  // Keep the entire script reviewable. Very long files use one text node.
  const lines = text.split("\n", 241);
  return (
    <pre aria-label={title} className="fm-data-code" role="region" tabIndex={0}>
      <code>{lines.length > 240 ? text : lines.map((line, index) => (
        <span className="fm-data-line" data-line={index + 1} key={index + 1}>
          {line}{index + 1 < lines.length ? "\n" : ""}
        </span>
      ))}</code>
    </pre>
  );
}

export function SourceEditor({ text, mx3 = false, onApply, disabled }: {
  readonly text: string;
  readonly mx3?: boolean;
  readonly onApply: (next: string) => void;
  readonly disabled: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const id = useId();
  const field = useRef<HTMLTextAreaElement>(null);
  const label = mx3 ? "Edit MuMax3…" : "Edit a copy…";
  return (
    <Dialog onOpenChange={(value) => { setOpen(value); setError(null); }} open={open}>
      <DialogTrigger asChild>
        <Button disabled={disabled} size="sm" type="button" variant="ghost">
          <PencilLine aria-hidden="true" data-icon="inline-start" size={14} />{label}
        </Button>
      </DialogTrigger>
      <DialogContent className="fm-data-dialog">
        <DialogHeader>
          <DialogTitle>Edit a copy</DialogTitle>
          <DialogDescription>Changes stay in this tab. The original file is unchanged.</DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body">
          <label htmlFor={id}>{mx3 ? "MuMax3 source" : "Python source"}</label>
          <Textarea
            aria-describedby={error ? id + "-error" : undefined}
            aria-invalid={Boolean(error)}
            autoCapitalize="none"
            autoCorrect="off"
            className="fm-data-editor"
            defaultValue={text}
            id={id}
            name="source"
            onChange={() => { if (error) setError(null); }}
            ref={field}
            spellCheck={false}
          />
          {error ? <p id={id + "-error"} role="alert">{error}</p> : null}
        </div>
        <DialogFooter>
          <DialogClose asChild><Button type="button" variant="ghost">Cancel</Button></DialogClose>
          <Button
            onClick={() => {
              const next = field.current?.value ?? "";
              const reason = scriptError(next) ?? (!mx3 && utf8Length(next) > SCRIPT_PROJECT_MAX_BYTES
                ? "Python projects accept scripts up to 1 MiB." : null);
              if (reason) {
                setError(reason);
                field.current?.focus();
                return;
              }
              try {
                onApply(next);
                setOpen(false);
              } catch (failure) {
                setError(failure instanceof Error ? failure.message : String(failure));
              }
            }}
            type="button"
            variant="primary"
          >
            {mx3 ? "Translate again" : "Review changes"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function PythonReview({ source, creator, preview, busy, onEdit, onCopy, onDiscard }: {
  readonly source: ScriptProjectSource;
  readonly creator: ProjectCreator | null;
  readonly preview: ProjectCreator | null;
  readonly busy: boolean;
  readonly onEdit: (text: string) => void;
  readonly onCopy: () => void;
  readonly onDiscard: () => void;
}) {
  return (
    <section aria-label="Python source review" className="fm-data-panel fm-data-pad">
      <div className="fm-data-row fm-data-spread"><h2>Python source</h2><Badge variant="success">UTF-8</Badge></div>
      <p>Review the script before evaluation. Companion files and relative assets are not included.</p>
      <SourceWell text={source.text} title="Python source" />
      <div className="fm-data-row">
        <Button disabled={busy} onClick={onCopy} size="sm" type="button">
          <Copy aria-hidden="true" data-icon="inline-start" size={14} />Copy script
        </Button>
        <SourceEditor disabled={busy} onApply={onEdit} text={source.text} />
      </div>
      <div className="fm-data-row fm-data-actions">
        <Button disabled={busy} onClick={onDiscard} type="button" variant="ghost">Discard</Button>
        <CreateProjectAction creator={creator} disabled={busy} source={source} />
        <CreateProjectAction creator={preview} disabled={busy} label="Open model preview…" preview source={source} variant="secondary" />
      </div>
    </section>
  );
}

export function SurfaceReview({ review, active, onImport, busy, onDiscard }: {
  readonly review: Extract<ImportReview, { kind: "stl" }>;
  readonly active: boolean;
  readonly onImport: (file: File, units: StlLengthUnit, scale: number) => void;
  readonly busy: boolean;
  readonly onDiscard: () => void;
}) {
  const id = useId();
  const [units, setUnits] = useState("");
  const [scale, setScale] = useState("1");
  const [error, setError] = useState<string | null>(null);
  const [unitError, setUnitError] = useState(false);
  const unitRef = useRef<HTMLSelectElement>(null);
  const scaleRef = useRef<HTMLInputElement>(null);
  const factor = units && stlScaleToSi(Number(scale), units as StlLengthUnit);
  const bounds = factor ? review.summary?.extents?.map((value) => value * factor) : null;
  return (
    <form
      aria-label="STL import settings"
      className="fm-data-panel fm-data-pad"
      noValidate
      onSubmit={(event) => {
        event.preventDefault();
        if (!active || busy) return;
        if (!units) {
          setUnitError(true);
          unitRef.current?.focus();
          return;
        }
        const reason = validateStlImport(review.file.name, review.file.size, units, Number(scale));
        if (reason || (bounds && !bounds.every(Number.isFinite))) {
          setError(reason ?? "Choose a smaller scale so the dimensions stay finite.");
          scaleRef.current?.focus();
          return;
        }
        onImport(review.file, units as StlLengthUnit, Number(scale));
      }}
    >
      <h2>Surface scale</h2>
      <p id={id + "-hint"}>Choose the length unit used when exporting the mesh. Fullmag does not infer it from the filename.</p>
      <div className="fm-data-inputs">
        <div>
          <label htmlFor={id + "-unit"}>Coordinate length unit</label>
          <select
            aria-describedby={id + "-hint" + (unitError ? " " + id + "-unit-error" : "")}
            aria-invalid={unitError}
            className="fm-authoring-select"
            disabled={busy}
            id={id + "-unit"}
            name="stl_units"
            onChange={(event) => { setUnits(event.currentTarget.value); setUnitError(false); setError(null); }}
            ref={unitRef}
            required
            value={units}
          >
            <option value="">Choose a unit…</option>
            <option value="nm">Nanometres (nm)</option>
            <option value="um">Micrometres (µm)</option>
            <option value="mm">Millimetres (mm)</option>
            <option value="m">Metres (m)</option>
          </select>
          {unitError ? <p id={id + "-unit-error"} role="alert">Choose a length unit for the STL coordinates.</p> : null}
        </div>
        <div>
          <label htmlFor={id + "-scale"}>Positive scale multiplier</label>
          <Input
            aria-describedby={error ? id + "-error" : undefined}
            aria-invalid={Boolean(error)}
            disabled={busy}
            id={id + "-scale"}
            min="5e-324"
            name="stl_scale"
            onChange={(event) => { setScale(event.currentTarget.value); setError(null); }}
            ref={scaleRef}
            required
            step="any"
            type="number"
            value={scale}
          />
        </div>
      </div>
      <output className="fm-data-output" htmlFor={id + "-unit " + id + "-scale"}>
        {!units ? "Select a unit to preview the scale in SI." : factor ? "1 coordinate unit = " + Number(factor.toPrecision(8)) + " m" : "Enter a finite, positive scale."}
        {bounds && bounds.every(Number.isFinite) ? <span>Bounds (x × y × z)  {bounds.map((n) => Number(n.toPrecision(6))).join(" × ")} m</span> : null}
      </output>
      {error ? <p id={id + "-error"} role="alert">{error}</p> : null}
      <h3>FEM workspace</h3>
      <p>{active ? "Only the triangle surface is added. Volume meshing, materials and solver setup are separate." : "Open a FEM workspace and select this file again."}</p>
      <div className="fm-data-row fm-data-actions">
        <Button disabled={busy} onClick={onDiscard} type="button" variant="ghost">Discard</Button>
        <Button disabled={busy || !active} type="submit" variant="primary">Import surface</Button>
      </div>
    </form>
  );
}
