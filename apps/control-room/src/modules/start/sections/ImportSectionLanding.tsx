"use client";

import {
  Activity, ArrowUpRight, BookOpen, Boxes, ChevronRight, CircleDot,
  FolderOpen, Grid3x3, Radio, Server, ShieldCheck, Waves,
} from "lucide-react";
import { useId, useRef, useState } from "react";

import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogClose, DialogContent, DialogDescription, DialogFooter,
  DialogHeader, DialogTitle, DialogTrigger,
} from "@/shared/ui/Dialog";

import { IMPORT_FORMATS } from "../model/importFormats";
import { buildTemplateProjectSource, type ScriptProjectSource } from "../model/scriptProject";
import { STUDY_TEMPLATES } from "../model/templates";

const samples = STUDY_TEMPLATES.flatMap((template) => {
  const script = buildTemplateProjectSource(template);
  return script ? [{ title: template.name, script }] : [];
}).slice(0, 5);
const sampleIcons = [Boxes, Activity, Waves, Grid3x3, CircleDot];
const supported = IMPORT_FORMATS.filter((format) => !format.unavailableReason);
const priority = ["fms", "python", "mx3", "stl"];
supported.sort((a, b) => priority.indexOf(a.id) - priority.indexOf(b.id));
const extensions = supported.flatMap((format) => format.extensions);

const formatNotes: Record<string, [string, string]> = {
  fms: ["Opens the project and its history. Saved sessions are imported separately.", "Project or session"],
  python: ["Review a self-contained UTF-8 script up to 1 MiB. Companion files are excluded.", "Source review"],
  mx3: ["Maps a subset of statements to Python. Review each omission before continuing.", "Partial"],
  stl: ["Adds geometry only. Set a length unit and scale in an open FEM workspace.", "Local file"],
};

function FormatTable({ full = false }: { readonly full?: boolean }) {
  const title = useId();
  return (
    <div aria-labelledby={title} className="fm-authoring-table-region fm-data-table" role="region" tabIndex={0}>
      <table className="fm-start-formats">
        <caption className="fm-start-visually-hidden" id={title}>
          {full ? "All import formats and support" : "Supported import formats"}
        </caption>
        <thead>
          <tr>{["Format", "Extension", "What carries over", "Support"].map((item) => (
            <th key={item} scope="col">{item}</th>
          ))}</tr>
        </thead>
        <tbody>
          {(full ? IMPORT_FORMATS : supported).map((format) => {
            const [note, status] = formatNotes[format.id] ?? [format.fidelity, "Supported"];
            return (
              <tr key={format.id}>
                <th scope="row">{format.id === "mx3" ? "MuMax3" : format.label}</th>
                <td data-label="Extension"><code>{format.extensions.join(" · ")}</code></td>
                <td data-label="Details">{format.unavailableReason ?? (full && format.partial ? format.fidelity : note)}</td>
                <td data-label="Status">
                  <Badge variant={format.unavailableReason ? "secondary" : format.partial ? "warning" : format.id === "stl" ? "accent" : "success"}>
                    {format.unavailableReason ? "Unavailable" : status}
                  </Badge>
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

export function ImportFormatGuide({ compact = false }: { readonly compact?: boolean }) {
  return (
    <Dialog>
      <DialogTrigger asChild>
        <Button size={compact ? "sm" : "md"} type="button" variant={compact ? "ghost" : "secondary"}>
          {compact ? <ArrowUpRight aria-hidden="true" data-icon="inline-start" size={15} /> :
            <BookOpen aria-hidden="true" data-icon="inline-start" size={15} />}
          {compact ? "All formats" : "Format guide"}
        </Button>
      </DialogTrigger>
      <DialogContent className="fm-data-dialog">
        <DialogHeader>
          <DialogTitle>Import formats</DialogTitle>
          <DialogDescription>Review the supported content and limitations of each importer.</DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body"><FormatTable full /></div>
        <DialogFooter><DialogClose asChild><Button type="button">Close</Button></DialogClose></DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function UploadArt() {
  const id = useId();
  const color = `url(#${id}-color)`;
  const sheet = `#${id}-sheet`;
  return (
    <svg aria-hidden="true" className="fm-data-upload" fill="none" viewBox="0 0 220 132">
      <defs>
        <linearGradient id={`${id}-color`} x2="1" y2=".6">
          <stop stopColor="var(--fm-studio-accent)" />
          <stop offset="1" stopColor="var(--fm-chart-mauve)" />
        </linearGradient>
        <linearGradient id={`${id}-fill`} x2=".8" y2="1">
          <stop stopColor="var(--fm-bg-panel)" stopOpacity=".93" />
          <stop offset="1" stopColor="var(--fm-studio-accent)" stopOpacity=".18" />
        </linearGradient>
        <path d="M37 67Q31 64 37 61L101 33Q110 29 119 33L183 61Q189 64 183 67L119 95Q110 99 101 95Z" id={`${id}-sheet`} />
        <clipPath id={`${id}-facet`}><use href={sheet} /></clipPath>
      </defs>
      <g stroke={color} strokeWidth="1.25">
        <use fill={color} fillOpacity=".08" href={sheet} strokeOpacity=".44" y="25" />
        <use fill={color} fillOpacity=".18" href={sheet} strokeOpacity=".7" y="13" />
        <use fill={`url(#${id}-fill)`} href={sheet} />
        <g clipPath={`url(#${id}-facet)`} strokeOpacity=".34" strokeWidth=".8">
          {Array.from({ length: 11 }, (_, i) => i * 17).map((x) => (
            <path d={`M${x - 38} 28l165 72 M${x + 88} 28l-165 72`} key={x} />
          ))}
        </g>
      </g>
      <ellipse cx="110" cy="63" rx="18" ry="7.5" stroke="var(--fm-studio-accent)" strokeDasharray="2 3" />
      <g strokeLinecap="round" strokeLinejoin="round">
        <path d="M110 60V13m-16 16l16-16 16 16" opacity=".8" stroke="var(--fm-bg-panel)" strokeWidth="10" />
        <path d="M110 60V13m-16 16l16-16 16 16" stroke={color} strokeWidth="5.5" />
      </g>
      <g fill="var(--fm-studio-accent)" opacity=".68">
        <circle cx="34" cy="64" r="2" /><circle cx="186" cy="64" r="2" /><circle cx="110" cy="97" r="2" />
      </g>
    </svg>
  );
}

interface ImportLandingProps {
  readonly busy: boolean;
  readonly onChoose: (files: FileList | null) => void;
  readonly onPickServer?: () => void;
  readonly onExample: (source: ScriptProjectSource) => void;
  readonly onCreateWorkspace?: () => void;
  readonly unconfirmed: boolean;
}

export function ImportLanding({
  busy, onChoose, onPickServer, onExample, onCreateWorkspace, unconfirmed,
}: ImportLandingProps) {
  const [dragging, setDragging] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const formatsId = useId();
  return (
    <>
      <div className="fm-data-hero">
        <section
          aria-label="Import a model"
          className="fm-data-panel fm-authoring-dropzone fm-data-drop"
          data-dragging={dragging}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
          }}
          onDragOver={(event) => {
            event.preventDefault();
            if (!busy) setDragging(true);
          }}
          onDrop={(event) => {
            event.preventDefault();
            setDragging(false);
            onChoose(event.dataTransfer.files);
          }}
        >
          <UploadArt />
          <h2>{busy ? "Reading file…" : "Drop a file here"}</h2>
          <code id={formatsId}>{extensions.join("   ·   ")}</code>
          <div className="fm-data-row">
            <Button disabled={busy} onClick={() => inputRef.current?.click()} type="button" variant="primary">
              <FolderOpen aria-hidden="true" data-icon="inline-start" size={16} />Choose file
            </Button>
            {onPickServer ? (
              <Button disabled={busy} onClick={onPickServer} type="button">
                <Server aria-hidden="true" data-icon="inline-start" size={16} />Browse server
              </Button>
            ) : null}
          </div>
          <input
            accept={extensions.join(",")}
            aria-describedby={formatsId}
            aria-label="Import a file"
            className="fm-start-visually-hidden"
            disabled={busy}
            name="modelFile"
            onChange={(event) => {
              onChoose(event.target.files);
              event.target.value = "";
            }}
            ref={inputRef}
            tabIndex={-1}
            type="file"
          />
          <p><ShieldCheck aria-hidden="true" size={15} />Local review keeps your file in this tab.</p>
        </section>
        <section className="fm-data-panel fm-data-pad fm-data-samples">
          <div className="fm-data-row fm-data-spread">
            <h2>Try a sample</h2><span>{samples.length} Python studies</span>
          </div>
          <div className="fm-data-list">
            {samples.map(({ title, script }, index) => {
              const Icon = sampleIcons[index] ?? Radio;
              return (
                <button className="fm-data-pick" disabled={busy} key={script.fileName} onClick={() => onExample(script)} type="button">
                  <span className="fm-data-glyph"><Icon aria-hidden="true" data-icon="inline-start" size={19} /></span>
                  <span><strong>{title}</strong><span>{script.fileName}</span></span>
                  <ChevronRight aria-hidden="true" data-icon="inline-end" size={16} />
                </button>
              );
            })}
          </div>
        </section>
      </div>
      {onCreateWorkspace ? (
        <div className="fm-data-row fm-data-spread fm-data-note">
          <span>STL surfaces need an open FEM workspace. Import adds geometry only.</span>
          <Button disabled={busy} onClick={onCreateWorkspace} size="sm" type="button">Create FEM workspace…</Button>
        </div>
      ) : unconfirmed ? (
        <p className="fm-data-note" role="status">STL import becomes available once Fullmag confirms the active workspace.</p>
      ) : null}
      <section className="fm-data-panel fm-data-formats">
        <div className="fm-data-row fm-data-spread">
          <h2>Supported formats</h2>
          <ImportFormatGuide compact />
        </div>
        <FormatTable />
      </section>
    </>
  );
}
