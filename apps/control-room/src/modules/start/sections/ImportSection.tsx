"use client";

import { ArrowLeft, CircleAlert, CircleCheck } from "lucide-react";
import { useRef, useState } from "react";

import { STL_IMPORT_MAX_BYTES, type StlLengthUnit } from "@/kernel/authoring/importedStlImport";
import { createCommandContext } from "@/kernel/commands/commandContext";
import { useOptionalKernel } from "@/kernel/KernelContext";
import { Button } from "@/shared/ui/Button";

import { classifyImportFile } from "../model/importFormats";
import { translateMx3 } from "../model/mx3Import";
import { readPythonImport } from "../model/pythonImport";
import { copyScript, saveScriptFile } from "../model/scriptExport";
import { buildImportSaveRequest, saveTranslatedMx3, type ScriptSaver } from "../model/scriptOpen";
import { SCRIPT_PROJECT_MAX_BYTES, type ProjectCreator } from "../model/scriptProject";

import { inspectArchive, inspectSurface, scriptError, type ImportReview } from "./ImportSection.model";
import { ImportFormatGuide, ImportLanding } from "./ImportSectionLanding";
import { ImportFacts, ImportProgress, PythonReview, SurfaceReview } from "./ImportSectionReview";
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
  readonly onOpenFile: (file: File, sessionArchive?: boolean) => Promise<ImportOpenFileOutcome>;
  readonly onOpenServerProject?: (path: string) => Promise<ImportOpenFileOutcome>;
  readonly sessionImportKey: string | null;
  readonly sessionName: string | null;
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

type Recovery = Exclude<ImportOpenFileOutcome, string | null>;
type Notice = { text: string; tone: "error" | "success" | "info"; analyze?: boolean };

function translate(fileName: string, text: string, origin: string): ImportReview {
  const studyName = fileName.replace(/\.[^.]*$/, "").replace(/[^A-Za-z0-9_-]+/g, "_") || "mx3_import";
  return { kind: "mx3", fileName, text, origin, translation: translateMx3(text, { studyName }) };
}

export function ImportSection({
  onOpenFile,
  onOpenServerProject,
  onImportStagedSession,
  sessionImportKey,
  sessionName,
  openDisabledReason,
  scriptSaver = null,
  projectCreator = null,
  previewCreator = null,
  onImportStl,
  onCreateFemWorkspace,
  stlWorkspaceState,
}: ImportSectionProps) {
  const kernel = useOptionalKernel();
  const [notice, setNotice] = useState<Notice | null>(null);
  const [recovery, setRecovery] = useState<(Recovery & { readonly targetKey: string | null }) | null>(null);
  const [busy, setBusy] = useState(false);
  const [review, setReview] = useState<ImportReview | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);

  function stage(next: ImportReview | null) {
    setNotice(null);
    setRecovery(null);
    setReview(next);
    heading.current?.focus();
  }

  function report(text: string | null, tone: Notice["tone"] = "error") {
    setNotice(text ? { text, tone } : null);
  }

  async function run(action: () => Promise<void>) {
    if (busy) return;
    setBusy(true);
    setNotice(null);
    try {
      await action();
    } catch (error) {
      report(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  }

  async function readScript(file: File, origin: string, python: boolean) {
    if (python) {
      const source = await readPythonImport(file);
      const error = scriptError(source.text);
      if (error) return report(error);
      stage({ kind: "python", source, origin });
    } else {
      const bytes = await file.arrayBuffer();
      let text: string;
      try {
        text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
      } catch {
        return report("The MuMax3 script must be valid UTF-8.");
      }
      const error = scriptError(text);
      if (error) return report(error);
      stage(translate(file.name, text, origin));
    }
  }

  function choose(files: FileList | null) {
    if (!files?.length || busy) return;
    if (files.length !== 1) return report("Choose one file at a time. No files have been added.");
    const file = files[0]!;
    if (/\.(zarr(\.zip)?|h5|hdf5)$/i.test(file.name)) {
      setNotice({ text: "This is a result dataset. Use Analyze Studio to open its path or folder.", tone: "info", analyze: true });
      return;
    }
    const verdict = classifyImportFile(file.name);
    if (verdict.kind !== "supported") return report(verdict.reason);
    if (file.size === 0) return report("The selected file is empty. Choose a non-empty source.");
    const { id } = verdict.format;
    void run(async () => {
      if (id === "stl") {
        if (stlWorkspaceState !== "active") {
          return report(stlWorkspaceState === "none"
            ? "Create a FEM workspace first. Then return to Import and choose the STL file again."
            : "Fullmag could not confirm the active workspace. Refresh the session list before importing STL.");
        }
        if (file.size > STL_IMPORT_MAX_BYTES) return report("STL files must be smaller than 96 MiB for upload.");
        stage({ kind: "stl", file, summary: await inspectSurface(file) });
      } else if (id === "fms") {
        if (openDisabledReason) return report(openDisabledReason);
        stage({ kind: "archive", fileName: file.name, source: file, summary: await inspectArchive(file) });
      } else {
        await readScript(file, "Local file", id === "python");
      }
    });
  }

  function pickFromServer() {
    if (!kernel?.requestServerFileBrowser) return;
    const browse = kernel.requestServerFileBrowser;
    void run(async () => {
      const choice = await browse({
        allowCreateFolder: false,
        allowUpload: true,
        confirmLabel: "Select",
        extensions: onOpenServerProject ? [".fms", ".py", ".mx3"] : [".py", ".mx3"],
        mode: "open-file",
        title: "Browse server or session",
      });
      if (!choice) return;
      const verdict = classifyImportFile(choice.name);
      if (verdict.kind !== "supported") return report(verdict.reason);
      const { id } = verdict.format;
      if (id === "fms" && onOpenServerProject) {
        stage({ kind: "archive", fileName: choice.name, source: choice.path, summary: null });
      } else if (id === "python" || id === "mx3") {
        const response = await kernel.api.fs.readText({
          path: choice.path,
          ...(id === "python" ? { max_bytes: SCRIPT_PROJECT_MAX_BYTES } : {}),
        });
        if (response.truncated) return report("Only part of this script was returned. Choose a local copy to review the full source.");
        await readScript(new File([response.content], choice.name), "Server", id === "python");
      } else {
        report("Choose a Python or MuMax3 script, or select a local file.");
      }
    });
  }

  function openArchive() {
    if (review?.kind !== "archive") return;
    void run(async () => {
      if (recovery && (archiveDisabled || !onImportStagedSession)) return;
      if (recovery && onImportStagedSession) {
        const error = await onImportStagedSession({
          serverPath: recovery.serverPath,
          stagedImportToken: recovery.stagedImportToken,
        });
        if (error) return report(error);
        stage(null);
        return;
      }
      const outcome = typeof review.source === "string"
        ? await onOpenServerProject?.(review.source)
        : review.summary?.manifest === "session"
          ? await onOpenFile(review.source, true)
          : await onOpenFile(review.source);
      if (outcome && typeof outcome === "object") {
        setRecovery({ ...outcome, targetKey: sessionImportKey });
        report(outcome.message, "info");
      } else if (outcome) {
        report(outcome);
      }
    });
  }

  function copy(text: string) {
    void run(async () => {
      if (await copyScript(text)) report("Python copied to the clipboard.", "success");
      else report("The clipboard is not available here.");
    });
  }

  const discard = () => stage(null);
  const isArchive = review?.kind === "archive";
  const archiveDisabled = isArchive && (recovery
    ? !onImportStagedSession || !(recovery.serverPath || recovery.stagedImportToken) || !sessionImportKey || sessionImportKey !== recovery.targetKey
    : typeof review.source === "string" ? !onOpenServerProject : Boolean(openDisabledReason));

  return (
    <>
      <header className="fm-start-page-head">
        <div className="fm-start-page-head__copy">
          <h1 ref={heading} tabIndex={-1}>Import</h1>
          <p>{review ? "Check the source and its destination before continuing." :
            "Review a project, script or surface before it enters the workspace."}</p>
        </div>
        <div className="fm-start-page-head__actions"><ImportFormatGuide /></div>
      </header>
      <div className="fm-data-stack">
        {review ? (
          <div className="fm-data-row fm-data-spread">
            <ImportProgress finished={Boolean(recovery)} />
            <Button disabled={busy} onClick={discard} size="sm" type="button" variant="ghost">
              <ArrowLeft aria-hidden="true" data-icon="inline-start" size={15} />Choose another file
            </Button>
          </div>
        ) : null}
        {busy ? <progress aria-label="Processing import" className="fm-start-progress" /> : null}
        {notice ? (
          <div className="fm-data-row fm-data-note" data-tone={notice.tone} role={notice.tone === "error" ? "alert" : "status"}>
            {notice.tone === "success" ? <CircleCheck aria-hidden="true" size={17} /> : <CircleAlert aria-hidden="true" size={17} />}
            <span>{notice.text}</span>
            {notice.analyze && kernel ? (
              <Button onClick={() => void kernel.commands.execute("start.section.analyze", createCommandContext("menu", kernel))} size="sm" type="button">
                Open Analyze Studio
              </Button>
            ) : null}
            {!recovery ? <Button onClick={() => setNotice(null)} size="sm" type="button" variant="ghost">Dismiss</Button> : null}
          </div>
        ) : null}
        {!review ? (
          <ImportLanding
            busy={busy}
            onChoose={choose}
            onCreateWorkspace={stlWorkspaceState === "none" ? () => void run(async () => {
              const error = await onCreateFemWorkspace();
              if (error) report(error);
              else report("After creating the workspace, return to Import and choose the STL file again.", "info");
            }) : undefined}
            onExample={(source) => stage({ kind: "python", source, origin: "Template" })}
            onPickServer={kernel?.hasServerFileBrowserHost?.() && kernel.requestServerFileBrowser ? pickFromServer : undefined}
            unconfirmed={stlWorkspaceState === "unconfirmed"}
          />
        ) : (
          <div className="fm-data-review">
            <ImportFacts review={review} />
            {review.kind === "stl" ? (
              <SurfaceReview
                active={stlWorkspaceState === "active"}
                busy={busy}
                onDiscard={discard}
                onImport={(file, units, scale) => void run(async () => {
                  const error = await onImportStl(file, units, scale);
                  if (error) report(error);
                  else stage(null);
                })}
                review={review}
              />
            ) : review.kind === "python" ? (
              <PythonReview
                busy={busy}
                creator={projectCreator}
                onCopy={() => copy(review.source.text)}
                onDiscard={discard}
                onEdit={(text) => stage({ ...review, source: { ...review.source, origin: "python:" + review.source.fileName, text }, origin: "Edited copy" })}
                preview={previewCreator}
                source={review.source}
              />
            ) : review.kind === "mx3" ? (
              <Mx3ImportReport
                busy={busy}
                fileName={review.fileName}
                onCopy={() => copy(review.translation.script)}
                onCreate={() => void run(async () => report(await saveTranslatedMx3(review.fileName, review.translation, scriptSaver)))}
                onDiscard={discard}
                onEdit={(text) => stage(translate(review.fileName, text, "Edited copy"))}
                onSave={() => {
                  const request = buildImportSaveRequest(review.fileName, review.translation);
                  if (saveScriptFile(request.suggestedName, request.text)) report("Python download started.", "success");
                  else report("Saving a file is not available here.");
                }}
                projectCreator={projectCreator}
                saver={scriptSaver}
                source={review.text}
                translation={review.translation}
              />
            ) : (
              <section className="fm-data-panel fm-data-pad">
                <h2>{recovery || review.summary?.manifest === "session" ? "Session archive" : "Fullmag archive"}</h2>
                {review.summary ? (
                  <dl>
                    <div><dt>Archive manifest</dt><dd><code>manifest/{review.summary.manifest}.json</code></dd></div>
                    <div><dt>Saved run manifests</dt><dd>{review.summary.runs.toLocaleString("en-US")}</dd></div>
                  </dl>
                ) : null}
                {recovery ? (
                  <div className="fm-data-note" data-tone={sessionName ? "error" : "info"} role="alert">
                    <p>
                      {sessionName && <>This will replace <strong>{sessionName}</strong>. Unsaved work will be lost. </>}
                      The archive opens for viewing only. Computation cannot resume from this snapshot.
                    </p>
                  </div>
                ) : <p>Fullmag validates the archive when you open it. A saved session requires a separate confirmation.</p>}
                {typeof review.source !== "string" && !recovery ? (
                  <p>{review.summary ? "This preview reads only the archive directory." : "A local preview is unavailable."} Opening may upload the file to the connected server.</p>
                ) : null}
                {archiveDisabled ? <p role="alert">{recovery ? "The session target changed or is unavailable. Check your connection and choose the file again." : openDisabledReason ?? "Opening is unavailable."}</p> : null}
                <div className="fm-data-row fm-data-actions">
                  <Button disabled={busy} onClick={discard} type="button" variant="ghost">{recovery && sessionName ? "Keep current session" : "Discard"}</Button>
                  <Button disabled={busy || archiveDisabled} onClick={openArchive} type="button" variant={recovery && sessionName ? "danger" : "primary"}>
                    {recovery ? (sessionName ? "Replace session for viewing" : "Import for viewing") : review.summary?.manifest === "session" ? "Check session archive" : "Open project"}
                  </Button>
                </div>
              </section>
            )}
          </div>
        )}
      </div>
    </>
  );
}
