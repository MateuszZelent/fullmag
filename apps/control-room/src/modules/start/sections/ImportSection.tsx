"use client";

import { Boxes, FileUp, FolderOpen } from "lucide-react";
import { useReducer, useRef, useState, type DragEvent, type FormEvent } from "react";

import { useOptionalKernel } from "@/kernel/KernelContext";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";
import { cn } from "@/shared/utils/className";

import { stlScaleToSi, type StlLengthUnit } from "@/kernel/authoring/importedStlImport";
import { IMPORT_ACCEPT, IMPORT_FORMATS, classifyImportFile } from "../model/importFormats";
import { translateMx3, type Mx3Translation } from "../model/mx3Import";
import { readPythonImport } from "../model/pythonImport";
import { copyScript, saveScriptFile } from "../model/scriptExport";
import { buildImportSaveRequest, saveTranslatedMx3, type ScriptSaver } from "../model/scriptOpen";
import type { ProjectCreator, ScriptProjectSource } from "../model/scriptProject";
import { CreateProjectAction } from "../ui/CreateProjectAction";

import { Mx3ImportReport } from "./Mx3ImportReport";

export type ImportOpenFileOutcome =
  | string
  | null
  | {
      readonly message: string;
      readonly stagedImportToken: string | null;
      readonly serverPath: string | null;
    };

export interface ImportSectionProps {
  /** Resolves to why the file did not open, a structured 422 session-import recovery, or null on success. */
  readonly onOpenFile: (file: File) => Promise<ImportOpenFileOutcome>;
  readonly onOpenServerProject?: (path: string) => Promise<ImportOpenFileOutcome>;
  readonly onImportStagedSession?: (target: {
    readonly stagedImportToken?: string | null;
    readonly serverPath?: string | null;
  }) => Promise<string | null>;
  readonly openDisabledReason: string | null;
  /** Saves a translated script as a new file; null where there is no desktop host. */
  readonly scriptSaver?: ScriptSaver | null;
  /** Creates a project from reviewed Python source after consent; null without a project document service. */
  readonly projectCreator?: ProjectCreator | null;
  readonly previewCreator?: ProjectCreator | null;
  readonly onImportStl: (file: File, units: StlLengthUnit, scale: number) => Promise<string | null>;
  readonly onCreateFemWorkspace: () => Promise<string | null>;
  readonly stlWorkspaceState: "active" | "none" | "unconfirmed";
}

interface StagedImport {
  readonly fileName: string;
  readonly translation: Mx3Translation;
}

type ImportReview =
  | { kind: "none" }
  | { kind: "mx3"; staged: StagedImport }
  | { kind: "python"; source: ScriptProjectSource }
  | { kind: "stl"; file: File; units: string; scale: string; invalidScale: boolean };

type ImportReviewAction =
  | { type: "clear" }
  | { type: "mx3"; staged: StagedImport }
  | { type: "python"; source: ScriptProjectSource }
  | { type: "stl"; file: File }
  | { type: "units"; units: string }
  | { type: "scale"; scale: string }
  | { type: "scaleValidity"; invalid: boolean };

function updateImportReview(review: ImportReview, action: ImportReviewAction): ImportReview {
  switch (action.type) {
    case "clear":
      return { kind: "none" };
    case "mx3":
      return { kind: "mx3", staged: action.staged };
    case "python":
      return { kind: "python", source: action.source };
    case "stl":
      return { kind: "stl", file: action.file, units: "", scale: "1", invalidScale: false };
    case "units":
      return review.kind === "stl" ? { ...review, units: action.units } : review;
    case "scale":
      return review.kind === "stl" ? { ...review, scale: action.scale, invalidScale: false } : review;
    case "scaleValidity":
      return review.kind === "stl" ? { ...review, invalidScale: action.invalid } : review;
  }
}

const studyNameFor = (fileName: string): string =>
  fileName.replace(/\.[^.]*$/, "").replace(/[^A-Za-z0-9_-]+/g, "_") || "mx3_import";

const DROPZONE_FORMATS = [".fms", ".py", ".mx3", ".stl"] as const;

export function ImportSection({
  onOpenFile,
  onOpenServerProject,
  onImportStagedSession,
  openDisabledReason,
  scriptSaver = null,
  projectCreator = null,
  previewCreator = null,
  onImportStl,
  onCreateFemWorkspace,
  stlWorkspaceState,
}: ImportSectionProps) {
  const kernel = useOptionalKernel();
  const [dragging, setDragging] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [stagedSessionRecovery, setStagedSessionRecovery] = useState<{
    readonly serverPath: string | null;
    readonly stagedImportToken: string | null;
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const [review, dispatch] = useReducer(updateImportReview, { kind: "none" });
  const staged = review.kind === "mx3" ? review.staged : null;
  const pythonSource = review.kind === "python" ? review.source : null;
  const stl = review.kind === "stl" ? review : null;
  const scaleRef = useRef<HTMLInputElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const handle = async (file: File | undefined) => {
    if (!file || busy) return;
    dispatch({ type: "clear" });
    const verdict = classifyImportFile(file.name);
    if (verdict.kind !== "supported") {
      setMessage(verdict.reason);
      return;
    }
    if (verdict.format.id === "stl") {
      if (stlWorkspaceState !== "active") {
        setMessage(
          stlWorkspaceState === "none"
            ? "Create a FEM workspace first. Then return to Import and choose the STL file again."
            : "Fullmag could not confirm the active workspace. Refresh the session list before importing STL.",
        );
        return;
      }
      dispatch({ type: "stl", file });
      setMessage(null);
      return;
    }
    if (verdict.format.id === "python") {
      setBusy(true);
      setMessage(null);
      try {
        dispatch({ type: "python", source: await readPythonImport(file) });
      } catch (error) {
        setMessage(error instanceof Error ? error.message : `Could not read ${file.name}.`);
      } finally {
        setBusy(false);
      }
      return;
    }
    if (verdict.format.id === "mx3") {
      setBusy(true);
      setMessage(null);
      try {
        const translation = translateMx3(await file.text(), { studyName: studyNameFor(file.name) });
        dispatch({ type: "mx3", staged: { fileName: file.name, translation } });
      } catch {
        setMessage(`Could not read ${file.name}.`);
      } finally {
        setBusy(false);
      }
      return;
    }
    if (openDisabledReason) {
      setMessage(openDisabledReason);
      return;
    }
    setBusy(true);
    setMessage(null);
    setStagedSessionRecovery(null);
    try {
      const outcome = await onOpenFile(file);
      if (outcome && typeof outcome === "object") {
        setMessage(outcome.message);
        setStagedSessionRecovery({
          serverPath: outcome.serverPath,
          stagedImportToken: outcome.stagedImportToken,
        });
      } else {
        setMessage(outcome);
      }
    } catch (error) {
      setMessage(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  const pickFromServer = async () => {
    if (!kernel?.requestServerFileBrowser || busy) return;
    setMessage(null);
    setStagedSessionRecovery(null);
    try {
      const selection = await kernel.requestServerFileBrowser({
        allowCreateFolder: false,
        allowUpload: true,
        confirmLabel: "Select",
        extensions: [".fms", ".py", ".mx3"],
        mode: "open-file",
        title: "Pick File from Server or Session",
      });
      if (!selection) return;
      const verdict = classifyImportFile(selection.name);
      if (verdict.kind !== "supported") {
        setMessage(verdict.reason);
        return;
      }
      setBusy(true);
      try {
        if (verdict.format.id === "python") {
          const text = (await kernel.api.fs.readText({ path: selection.path })).content;
          const file = new File([text], selection.name, { type: "text/x-python" });
          dispatch({ type: "python", source: await readPythonImport(file) });
          return;
        }
        if (verdict.format.id === "mx3") {
          const text = (await kernel.api.fs.readText({ path: selection.path })).content;
          const translation = translateMx3(text, { studyName: studyNameFor(selection.name) });
          dispatch({ type: "mx3", staged: { fileName: selection.name, translation } });
          return;
        }
        if (onOpenServerProject) {
          const outcome = await onOpenServerProject(selection.path);
          if (outcome && typeof outcome === "object") {
            setMessage(outcome.message);
            setStagedSessionRecovery({
              serverPath: outcome.serverPath,
              stagedImportToken: outcome.stagedImportToken,
            });
          } else {
            setMessage(outcome);
          }
        }
      } finally {
        setBusy(false);
      }
    } catch (error) {
      setMessage(error instanceof Error ? error.message : String(error));
    }
  };

  const commitStagedSessionImport = async () => {
    if (!stagedSessionRecovery || !onImportStagedSession || busy) return;
    setBusy(true);
    try {
      const failure = await onImportStagedSession(stagedSessionRecovery);
      if (failure) {
        setMessage(failure);
      } else {
        setStagedSessionRecovery(null);
        setMessage(null);
      }
    } finally {
      setBusy(false);
    }
  };

  const createStaged = async () => {
    if (!staged) return;
    setBusy(true);
    try {
      const failure = await saveTranslatedMx3(staged.fileName, staged.translation, scriptSaver);
      setMessage(failure);
    } catch (error) {
      setMessage(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  const saveStaged = () => {
    if (!staged) return;
    const request = buildImportSaveRequest(staged.fileName, staged.translation);
    setMessage(
      saveScriptFile(request.suggestedName, request.text)
        ? null
        : "Saving a file is not available here.",
    );
  };

  const copyStaged = async () => {
    if (!staged) return;
    setMessage(
      (await copyScript(staged.translation.script))
        ? null
        : "The clipboard is not available here.",
    );
  };

  const submitStl = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!stl || busy) return;
    const units = stl.units as StlLengthUnit;
    const scale = Number(stl.scale);
    if (!Number.isFinite(scale) || scale <= 0 || stlScaleToSi(scale, units) === null) {
      dispatch({ type: "scaleValidity", invalid: true });
      setMessage("Choose a positive scale that remains finite and greater than zero in metres.");
      scaleRef.current?.focus();
      return;
    }
    dispatch({ type: "scaleValidity", invalid: false });
    setBusy(true);
    setMessage(null);
    try {
      const failure = await onImportStl(stl.file, units, scale);
      setMessage(failure);
      if (!failure) dispatch({ type: "clear" });
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "The STL surface could not be imported.");
    } finally {
      setBusy(false);
    }
  };

  const createFemWorkspace = async () => {
    if (busy) return;
    setBusy(true);
    setMessage(null);
    try {
      const failure = await onCreateFemWorkspace();
      setMessage(
        failure ??
          "FEM workspace setup was requested. After creating the workspace, return to Import and choose the STL file again.",
      );
    } catch (error) {
      setMessage(error instanceof Error ? error.message : "Could not open FEM workspace setup.");
    } finally {
      setBusy(false);
    }
  };

  const onDragLeave = (event: DragEvent<HTMLDivElement>) => {
    if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
    setDragging(false);
  };

  const onDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    setDragging(false);
    void handle(event.dataTransfer.files[0]);
  };

  return (
    <>
      <header className="fm-start-page-head">
        <div className="fm-start-page-head__copy">
          <span className="fm-start-page-head__eyebrow">Migration &amp; Geometry Ingest</span>
          <h1>Import</h1>
          <p>
            Open a Fullmag archive, review a <code>.py</code> study before evaluation, translate a
            MuMax3 <code>.mx3</code> script with line-by-line fidelity diagnostics, or ingest an STL
            triangle surface into a FEM workspace.
          </p>
        </div>
      </header>

      <div className="fm-authoring-stack">
        {/* ── Card 1: Unified Glass Dropzone ── */}
        <section aria-labelledby="fm-import-drop-title" className="fm-authoring-card">
          <div className="fm-authoring-card__head">
            <div className="fm-authoring-card__copy">
              <h2 className="fm-authoring-card__title" id="fm-import-drop-title">
                Select or drop a model file
              </h2>
              <p className="fm-authoring-card__desc">
                Nothing is executed or written without review. Untranslated statements and explicit
                unit requirements are reported upfront.
              </p>
            </div>
            <div
              aria-label="Accepted file extensions"
              className="fm-authoring-dropzone__formats"
              id="fm-import-drop-formats"
            >
              {DROPZONE_FORMATS.map((ext) => (
                <Badge key={ext} variant="secondary">
                  <code>{ext}</code>
                </Badge>
              ))}
            </div>
          </div>

          <div
            className={cn("fm-authoring-dropzone", dragging && "fm-authoring-dropzone--active")}
            onDragLeave={onDragLeave}
            onDragOver={(event) => {
              event.preventDefault();
              if (!dragging) setDragging(true);
            }}
            onDrop={onDrop}
          >
            <span aria-hidden="true" className="fm-authoring-dropzone__glyph">
              <FileUp size={20} />
            </span>
            <p className="fm-authoring-dropzone__lead">Drop a file here, or choose one.</p>
            <p className="fm-authoring-dropzone__hint">
              Accepts Fullmag project archives (<code>.fms</code>), canonical Python studies (
              <code>.py</code>), MuMax3 scripts (<code>.mx3</code>), and STL triangle meshes (
              <code>.stl</code>).
            </p>
            <div className="fm-authoring-dropzone__actions">
              <Button
                disabled={busy}
                onClick={() => inputRef.current?.click()}
                type="button"
                variant="primary"
              >
                Choose file…
              </Button>
              {kernel?.hasServerFileBrowserHost?.() && kernel.requestServerFileBrowser ? (
                <Button
                  disabled={busy}
                  onClick={() => void pickFromServer()}
                  type="button"
                  variant="secondary"
                >
                  <FolderOpen aria-hidden="true" size={14} />
                  Pick from server / session…
                </Button>
              ) : null}
            </div>
            <input
              accept={IMPORT_ACCEPT}
              aria-describedby="fm-import-drop-formats"
              aria-label="Import a file"
              className="fm-start-visually-hidden"
              onChange={(event) => {
                void handle(event.target.files?.[0]);
                event.target.value = "";
              }}
              ref={inputRef}
              tabIndex={-1}
              type="file"
            />
          </div>

          {busy ? (
            <progress
              aria-label="Reading and staging import file"
              className="fm-start-progress"
            />
          ) : null}

          <div aria-live="polite" id="fm-start-import-status" role="status">
            {message ? <p className="fm-start-notice fm-start-notice--warning">{message}</p> : null}
            {stagedSessionRecovery && onImportStagedSession ? (
              <div className="mt-2 flex flex-wrap items-center gap-2">
                <Button
                  disabled={busy}
                  onClick={() => void commitStagedSessionImport()}
                  size="sm"
                  type="button"
                  variant="primary"
                >
                  Import as Session
                </Button>
                <Button
                  disabled={busy}
                  onClick={() => setStagedSessionRecovery(null)}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  Dismiss
                </Button>
              </div>
            ) : null}
          </div>

          {stlWorkspaceState === "none" ? (
            <div className="fm-authoring-stl-helper">
              <span>
                <Boxes aria-hidden="true" className="mr-1.5 inline align-text-bottom" size={14} />
                Importing an STL surface requires an open FEM workspace (geometry only; no solver starts).
              </span>
              <Button
                disabled={busy}
                onClick={() => void createFemWorkspace()}
                size="sm"
                type="button"
                variant="secondary"
              >
                Create FEM workspace…
              </Button>
            </div>
          ) : stlWorkspaceState === "unconfirmed" ? (
            <p className="fm-start-inspector__note" role="status">
              STL surface import becomes available once Fullmag confirms the active workspace.
            </p>
          ) : null}
        </section>

        {/* ── Card 2: Conditional Staged Review (Python / MuMax3 / STL) ── */}
        {stl ? (
          <section aria-labelledby="fm-stl-import-title" className="fm-authoring-card">
            <div className="fm-authoring-card__head">
              <div className="fm-authoring-card__copy">
                <h2 className="fm-authoring-card__title" id="fm-stl-import-title">
                  STL surface settings: {stl.file.name}
                </h2>
                <p className="fm-authoring-card__desc">
                  STL stores raw vertex coordinates without length units. Specify the coordinate unit
                  and positive scale multiplier explicitly (adds geometry only; no material or physics
                  module is activated).
                </p>
              </div>
              <Badge variant="accent">FEM Geometry</Badge>
            </div>
            <form
              aria-label="STL import settings"
              className="grid gap-3"
              onSubmit={(event) => void submitStl(event)}
            >
              <fieldset className="fm-start-run-fieldset grid gap-3 border-0 p-0 m-0">
                <legend className="fm-start-visually-hidden">
                  Surface settings for {stl.file.name}
                </legend>
                <div className="fm-authoring-stl-grid">
                  <div className="grid gap-1.5">
                    <label className="fm-start-run-field" htmlFor="fm-stl-units">
                      Coordinate length unit
                      <select
                        aria-describedby="fm-stl-units-help"
                        className="fm-authoring-select"
                        id="fm-stl-units"
                        name="stl_units"
                        onChange={(event) =>
                          dispatch({ type: "units", units: event.currentTarget.value })
                        }
                        required
                        value={stl.units}
                      >
                        <option value="">Choose a unit…</option>
                        <option value="m">Metres (m)</option>
                        <option value="mm">Millimetres (mm)</option>
                        <option value="um">Micrometres (µm)</option>
                        <option value="nm">Nanometres (nm)</option>
                      </select>
                    </label>
                    <p className="fm-start-inspector__note" id="fm-stl-units-help">
                      Pick the unit used by the coordinates stored in this STL. Fullmag does not
                      infer it from the filename.
                    </p>
                  </div>
                  <div className="grid gap-1.5">
                    <label className="fm-start-run-field" htmlFor="fm-stl-scale">
                      Positive scale multiplier
                      <Input
                        aria-describedby="fm-stl-scale-help fm-start-import-status"
                        aria-invalid={stl.invalidScale || undefined}
                        id="fm-stl-scale"
                        min="5e-324"
                        name="stl_scale"
                        onChange={(event) => {
                          dispatch({ type: "scale", scale: event.currentTarget.value });
                        }}
                        ref={scaleRef}
                        required
                        step="any"
                        type="number"
                        value={stl.scale}
                      />
                    </label>
                    <p className="fm-start-inspector__note" id="fm-stl-scale-help">
                      Multiplies every STL coordinate after conversion from the selected unit.
                      Default: 1.
                    </p>
                  </div>
                </div>
                <div className="fm-start-report__actions">
                  <Button disabled={busy} type="submit" variant="primary">
                    Import surface
                  </Button>
                  <Button
                    disabled={busy}
                    onClick={() => {
                      dispatch({ type: "clear" });
                      setMessage(null);
                    }}
                    type="button"
                    variant="ghost"
                  >
                    Choose another file
                  </Button>
                </div>
              </fieldset>
            </form>
          </section>
        ) : null}

        {pythonSource ? (
          <section aria-label="Python source review" className="fm-authoring-card">
            <div className="fm-authoring-card__head">
              <div className="fm-authoring-card__copy">
                <h2 className="fm-authoring-card__title">Review: {pythonSource.fileName}</h2>
                <p className="fm-authoring-card__desc">
                  Self-contained scripts only. Companion files and relative assets are not included.
                  Opening a model preview or creating a project requires explicit evaluation consent.
                </p>
              </div>
              <Badge variant="accent">Python DSL</Badge>
            </div>
            <pre
              aria-label="Python source"
              className="fm-authoring-code-well"
              role="region"
              tabIndex={0}
            >
              <code>{pythonSource.text}</code>
            </pre>
            <div className="fm-start-report__actions">
              <CreateProjectAction creator={projectCreator} disabled={busy} source={pythonSource} />
              <CreateProjectAction
                creator={previewCreator}
                disabled={busy}
                label="Open model preview…"
                preview
                source={pythonSource}
                variant="secondary"
              />
              <Button onClick={() => dispatch({ type: "clear" })} type="button" variant="ghost">
                Discard
              </Button>
            </div>
          </section>
        ) : null}

        {staged ? (
          <Mx3ImportReport
            busy={busy}
            fileName={staged.fileName}
            onCopy={() => void copyStaged()}
            onCreate={() => void createStaged()}
            onDiscard={() => {
              dispatch({ type: "clear" });
              setMessage(null);
            }}
            onSave={saveStaged}
            projectCreator={projectCreator}
            saver={scriptSaver}
            translation={staged.translation}
          />
        ) : null}

        {/* ── Card 3: Supported Formats Matrix ── */}
        <section aria-labelledby="fm-import-formats-title" className="fm-authoring-card">
          <div className="fm-authoring-card__head">
            <div className="fm-authoring-card__copy">
              <h2 className="fm-authoring-card__title" id="fm-import-formats-title">
                Supported formats &amp; fidelity
              </h2>
              <p className="fm-authoring-card__desc">
                Reference support matrix across project archives, canonical Python DSL, and
                external micromagnetic packages.
              </p>
            </div>
          </div>
          <div
            aria-labelledby="fm-import-formats-title"
            className="fm-authoring-table-region"
            role="region"
            tabIndex={0}
          >
            <table className="fm-authoring-table fm-start-formats">
              <caption className="fm-start-visually-hidden">Supported import formats</caption>
              <thead>
                <tr>
                  <th scope="col">Source</th>
                  <th scope="col">Extension</th>
                  <th scope="col">Fidelity</th>
                  <th scope="col">Status</th>
                </tr>
              </thead>
              <tbody>
                {IMPORT_FORMATS.map((format) => {
                  const statusLabel = format.unavailableReason
                    ? "Not yet supported"
                    : format.partial
                      ? "Supported (subset)"
                      : "Supported";
                  const badgeVariant = format.unavailableReason
                    ? "secondary"
                    : format.partial
                      ? "warning"
                      : "success";
                  return (
                    <tr key={format.id}>
                      <th scope="row">{format.label}</th>
                      <td className="fm-start-formats__ext" data-label="Extension">
                        {format.extensions.join(" ")}
                      </td>
                      <td data-label="Fidelity">{format.fidelity}</td>
                      <td data-label="Status">
                        <Badge variant={badgeVariant}>{statusLabel}</Badge>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </section>
      </div>
    </>
  );
}
