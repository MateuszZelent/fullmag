"use client";

import {
  AlertTriangle,
  Database,
  FileCode2,
  FolderOpen,
  Layers,
  ShieldCheck,
} from "lucide-react";
import { useEffect, useId, useState } from "react";

import type {
  OutputStorageDefaultsRequest,
  OutputStorageDefaultsResource,
  OutputStorageSettings,
} from "@/kernel/api/apiTypes";
import { useOptionalKernel } from "@/kernel/KernelContext";
import {
  joinStoragePath,
  newSimulationStorage,
  simulationTimestamp,
  suggestedProjectFolder,
  validateProjectFolder,
  validateStorageParent,
  validateStorageSeparation,
} from "@/kernel/layout/newProblemStorage";
import { tauriInvoke } from "@/kernel/persistence/ProjectDocumentController";
import { useProjectDocumentSnapshot } from "@/kernel/persistence/ProjectDocumentStatus";
import { useOutputStorageDefaults } from "@/kernel/resources/useOutputStorageDefaults";
import { useSessionCollection } from "@/kernel/resources/useSessionCollection";
import {
  useOptionalCanUseLocalDesktopFs,
  useOptionalRuntimeContext,
} from "@/kernel/runtime/useRuntimeContext";
import { GridSample } from "@/shared/domain/mesh/GridSample";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { Input } from "@/shared/ui/Input";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/shared/ui/Select";

import {
  buildTemplateProjectSource,
  scriptHashPrefix,
  utf8Length,
  type ProjectCreator,
  type ScriptProjectSource,
} from "../model/scriptProject";
import {
  estimateFor,
  templateVariant,
  type StudyTemplate,
} from "../model/templates";
import type { ComputeProbeState, SolverKind } from "../model/types";
import { SolverBadge } from "./SolverBadge";

export interface TemplateConfigureDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly source: ScriptProjectSource | null;
  readonly template?: StudyTemplate | null;
  readonly initialSolver?: SolverKind;
  readonly compute?: ComputeProbeState;
  readonly creator: ProjectCreator | null;
}

interface StorageDefaultsSnapshot {
  readonly hasKernel: boolean;
  readonly status: "idle" | "loading" | "ready" | "stale" | "error";
  readonly data: OutputStorageDefaultsResource | null;
  readonly errorMessage: string | null;
  readonly refetch: () => void;
  readonly hasActiveSession: boolean;
  readonly hasDirtyProject: boolean;
}

const HEADLESS_DEFAULTS: StorageDefaultsSnapshot = {
  hasKernel: false,
  status: "idle",
  data: null,
  errorMessage: null,
  refetch: () => undefined,
  hasActiveSession: false,
  hasDirtyProject: false,
};

/**
 * Connected wrapper that reads canonical kernel resources (`useOutputStorageDefaults`,
 * `useSessionCollection`, `useProjectDocumentSnapshot`) when mounted inside `KernelProvider`.
 */
function ConnectedTemplateConfigureDialog(props: TemplateConfigureDialogProps) {
  const defaults = useOutputStorageDefaults(props.open);
  const sessions = useSessionCollection();
  const projectDocument = useProjectDocumentSnapshot();
  const hasActiveSession = Boolean(
    sessions.resource.data?.sessions.some((session) => session.current),
  );
  const hasDirtyProject =
    projectDocument.state === "ready" && projectDocument.resource.dirty;

  return (
    <TemplateConfigureDialogBody
      {...props}
      storageContext={{
        hasKernel: true,
        status: defaults.status,
        data: defaults.data,
        errorMessage:
          defaults.status === "error" && defaults.error?.message?.trim()
            ? defaults.error.message.trim()
            : null,
        refetch: defaults.refetch,
        hasActiveSession,
        hasDirtyProject,
      }}
    />
  );
}

/**
 * Full configuration dialog for creating a project from a study template or script.
 * Lets the user set the project name, discretization (FDM / FEM for templates),
 * execution device/precision intent, results & temporary directories, project folder,
 * and data format, alongside explicit Python execution consent and provenance.
 */
export function TemplateConfigureDialog(props: TemplateConfigureDialogProps) {
  const kernel = useOptionalKernel();
  if (kernel) {
    return <ConnectedTemplateConfigureDialog {...props} />;
  }
  return <TemplateConfigureDialogBody {...props} storageContext={HEADLESS_DEFAULTS} />;
}

function TemplateConfigureDialogBody({
  open,
  onOpenChange,
  source,
  template = null,
  initialSolver,
  compute = null,
  creator,
  storageContext,
}: TemplateConfigureDialogProps & { readonly storageContext: StorageDefaultsSnapshot }) {
  const kernel = useOptionalKernel();
  const runtimeContext = useOptionalRuntimeContext();
  const canUseLocalDesktopFs = useOptionalCanUseLocalDesktopFs();
  const canBrowseServer = Boolean(
    kernel?.hasServerFileBrowserHost?.() &&
      kernel.requestServerFileBrowser &&
      (runtimeContext?.capabilities.server_file_browser ?? true),
  );
  const canBrowse = canBrowseServer || canUseLocalDesktopFs;

  const descriptionId = useId();
  const [timestamp] = useState(() => simulationTimestamp(new Date()));
  const [solver, setSolver] = useState<SolverKind>(
    initialSolver ?? template?.solver ?? source?.solver ?? "FDM",
  );
  const [projectName, setProjectName] = useState(
    () => template?.name ?? source?.projectName ?? "",
  );
  const [nameTouched, setNameTouched] = useState(false);
  const [requestedDevice, setRequestedDevice] = useState<"auto" | "cpu" | "gpu">("auto");
  const [requestedPrecision, setRequestedPrecision] = useState<"double" | "single">("double");
  const [outputTouched, setOutputTouched] = useState(false);
  const [tempTouched, setTempTouched] = useState(false);
  const [folderOverride, setFolderOverride] = useState<string | null>(null);
  const [overrides, setOverrides] = useState<Partial<OutputStorageDefaultsRequest>>({});
  const [remember, setRemember] = useState(true);
  const [busy, setBusy] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [hash, setHash] = useState<string | null>(null);

  const activeSource = template
    ? buildTemplateProjectSource(template, solver)
    : source;
  const activeVariant = template ? templateVariant(template, solver) : null;
  const activeEstimate = template ? estimateFor(template, compute, solver) : null;
  const activeText = activeSource?.text ?? null;

  useEffect(() => {
    if (!open || activeText === null) return;
    let cancelled = false;
    void scriptHashPrefix(activeText).then((prefix) => {
      if (!cancelled) setHash(prefix);
    });
    return () => {
      cancelled = true;
    };
  }, [open, activeText]);

  const base = storageContext.data;
  const settings: Required<OutputStorageDefaultsRequest> = {
    output_parent: overrides.output_parent ?? base?.output_parent ?? "",
    temp_parent: overrides.temp_parent ?? base?.temp_parent ?? null,
    data_format: overrides.data_format ?? base?.data_format ?? "zarr",
    cleanup: overrides.cleanup ?? base?.cleanup ?? "on_success",
    existing_output: overrides.existing_output ?? base?.existing_output ?? "timestamp",
  };
  const folder =
    folderOverride ??
    suggestedProjectFolder(
      projectName.trim() || activeSource?.projectName || "project",
      timestamp,
    );
  const tempParent =
    settings.temp_parent ||
    (settings.output_parent
      ? joinStoragePath(settings.output_parent, ".fullmag-tmp")
      : "");
  const hasExplicitStorageInput = Boolean(
    base ||
      overrides.output_parent !== undefined ||
      overrides.temp_parent !== undefined ||
      storageContext.hasKernel,
  );
  const storage: OutputStorageSettings | null = settings.output_parent.trim()
    ? newSimulationStorage({ ...settings, temp_parent: tempParent }, folder)
    : null;

  const hdf5Supported = Boolean(base?.supported_formats.includes("hdf5"));
  const formatAvailable = base
    ? base.supported_formats.includes(settings.data_format)
    : settings.data_format === "zarr";

  const nameError = !projectName.trim() ? "Enter a project name." : null;
  const folderError = validateProjectFolder(folder);
  const outputError = hasExplicitStorageInput
    ? validateStorageParent(settings.output_parent)
    : null;
  const tempError = hasExplicitStorageInput
    ? validateStorageParent(tempParent) ||
      validateStorageSeparation(storage?.output_dir || "", tempParent)
    : null;

  const loadingDefaults =
    storageContext.hasKernel &&
    storageContext.status === "loading" &&
    !base &&
    !overrides.output_parent?.trim();
  const disabled = busy || browsing;
  const femSelected = Boolean(template && solver === "FEM");
  const effectivePrecision = femSelected ? "double" : requestedPrecision;

  const nameInvalid = Boolean(nameError && (nameTouched || failure));
  const outputInvalid = Boolean(
    outputError &&
      (settings.output_parent.trim() ||
        outputTouched ||
        storageContext.status === "error"),
  );
  const tempInvalid = Boolean(tempError && (tempParent.trim() || tempTouched));

  const canSubmit =
    !disabled &&
    !loadingDefaults &&
    !storageContext.hasDirtyProject &&
    Boolean(activeSource && creator) &&
    !nameError &&
    !folderError &&
    !outputError &&
    !tempError &&
    formatAvailable;

  const update = <K extends keyof OutputStorageDefaultsRequest>(
    key: K,
    value: OutputStorageDefaultsRequest[K],
  ) => {
    setOverrides((current) => ({ ...current, [key]: value }));
  };

  const browse = async (target: "output_parent" | "temp_parent") => {
    setBrowsing(true);
    setFailure(null);
    try {
      if (kernel?.hasServerFileBrowserHost?.() && kernel.requestServerFileBrowser) {
        const selection = await kernel.requestServerFileBrowser({
          allowCreateFolder: true,
          allowUpload: false,
          confirmLabel: "Select Folder",
          initialPath:
            target === "output_parent"
              ? settings.output_parent.trim() || null
              : tempParent.trim() || null,
          mode: "select-dir",
          title:
            target === "output_parent"
              ? "Choose Results Directory"
              : "Choose Temporary Directory",
        });
        if (selection) {
          if (target === "output_parent") setOutputTouched(true);
          else setTempTouched(true);
          update(target, selection.path);
        }
        return;
      }
      if (!canUseLocalDesktopFs) return;
      const invoke = tauriInvoke();
      if (!invoke) return;
      const selected = await invoke<string | null>("pick_output_directory");
      if (selected) {
        if (target === "output_parent") setOutputTouched(true);
        else setTempTouched(true);
        update(target, selected);
      }
    } catch (cause) {
      setFailure(
        cause instanceof Error ? cause.message : "Unable to select the directory.",
      );
    } finally {
      setBrowsing(false);
    }
  };

  const confirm = async () => {
    setNameTouched(true);
    setOutputTouched(true);
    setTempTouched(true);
    if (!canSubmit || !activeSource || !creator) return;
    setBusy(true);
    setFailure(null);
    try {
      const outcome = await creator(activeSource, {
        projectName: projectName.trim(),
        outputStorage: storage,
        createNewSlot: storageContext.hasActiveSession,
        requestedDevice,
        requestedPrecision: effectivePrecision,
        rememberStorageDefaults: remember && Boolean(storage),
        storageDefaultsToSave: storage
          ? { ...settings, temp_parent: tempParent }
          : null,
      });
      if (outcome.kind === "failed") {
        setFailure(outcome.message);
        return;
      }
      onOpenChange(false);
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  };

  const title = template ? `Configure ${template.name}` : "Configure project from script";
  const description = template
    ? "Choose the discretization, project folder and file locations before running the template script."
    : "Choose the project name, folder and file locations before running the Python script.";

  return (
    <Dialog
      onOpenChange={(next) => {
        if (!disabled) onOpenChange(next);
      }}
      open={open && activeSource !== null}
    >
      {activeSource ? (
        <DialogContent
          aria-describedby={descriptionId}
          className="fm-new-problem fm-template-config"
        >
          <DialogHeader className="fm-new-problem__header">
            <div className="fm-new-problem__heading-icon" aria-hidden="true">
              {template ? <Layers size={20} /> : <FileCode2 size={20} />}
            </div>
            <div>
              <DialogTitle>{title}</DialogTitle>
              <DialogDescription id={descriptionId}>{description}</DialogDescription>
            </div>
            {template ? (
              <span className="fm-new-problem__profile">
                <SolverBadge solver={solver} />
              </span>
            ) : null}
          </DialogHeader>
          <form
            className="fm-new-problem__form"
            noValidate
            onSubmit={(event) => {
              event.preventDefault();
              void confirm();
            }}
          >
            <div className="fm-dialog__body fm-new-problem__body">
              {loadingDefaults ? (
                <p className="fm-new-problem__notice" role="status">
                  Loading your storage settings…
                </p>
              ) : null}
              {storageContext.status === "error" ? (
                <div
                  className="fm-new-problem__storage-alert"
                  data-manual-ready={!outputError && !tempError ? "true" : undefined}
                  role="alert"
                >
                  <AlertTriangle
                    className="fm-new-problem__storage-alert-icon"
                    size={16}
                    aria-hidden="true"
                  />
                  <div className="fm-new-problem__storage-alert-copy">
                    <strong>Saved storage defaults could not be loaded.</strong>
                    <p>
                      {!outputError && !tempError
                        ? "Using your manually entered directories with Zarr."
                        : "Enter Results and Temporary directories below to continue with Zarr, or retry loading defaults."}
                    </p>
                    {storageContext.errorMessage ? (
                      <p className="fm-new-problem__storage-alert-detail">
                        {storageContext.errorMessage}
                      </p>
                    ) : null}
                  </div>
                  <Button
                    disabled={disabled}
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => storageContext.refetch()}
                  >
                    Try again
                  </Button>
                </div>
              ) : null}
              {storageContext.hasDirtyProject ? (
                <p className="fm-new-problem__error" role="alert">
                  The active project has unsaved changes. Save or close it before creating a new
                  project from a script.
                </p>
              ) : null}
              {!formatAvailable ? (
                <p className="fm-new-problem__error" role="alert">
                  The selected data format is unavailable in this runtime. Switch to Zarr to
                  continue.
                </p>
              ) : null}
              {failure ? (
                <p className="fm-new-problem__error" role="alert">
                  {failure}
                </p>
              ) : null}

              <div className="fm-new-problem__fields">
                <section className="fm-new-problem__section" aria-label="Project setup">
                  <div className="fm-new-problem__field">
                    <label htmlFor="fm-template-config-name">Project name</label>
                    <Input
                      aria-describedby={nameInvalid ? "fm-template-config-name-error" : undefined}
                      aria-invalid={nameInvalid ? "true" : "false"}
                      autoFocus
                      disabled={disabled}
                      id="fm-template-config-name"
                      maxLength={128}
                      placeholder="Name your project"
                      required
                      value={projectName}
                      onBlur={() => setNameTouched(true)}
                      onChange={(event) => {
                        setNameTouched(true);
                        setProjectName(event.target.value);
                      }}
                    />
                    {nameInvalid ? (
                      <p
                        className="fm-new-problem__field-error"
                        id="fm-template-config-name-error"
                      >
                        {nameError}
                      </p>
                    ) : null}
                  </div>

                  {template ? (
                    <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                      <legend className="fm-new-problem__legend">Discretization</legend>
                      <SegmentedControl
                        aria-label="Template discretization"
                        className="fm-new-problem__methods"
                        disabled={disabled}
                        options={[
                          { label: "FDM", value: "FDM", leadingIcon: <GridSample fem={false} /> },
                          { label: "FEM", value: "FEM", leadingIcon: <GridSample fem /> },
                        ]}
                        value={solver}
                        onValueChange={(nextSolver) => {
                          setSolver(nextSolver);
                          setHash(null);
                          if (nextSolver === "FEM" && requestedPrecision === "single") {
                            setRequestedPrecision("double");
                          }
                        }}
                      />
                      {activeVariant ? (
                        <p className="fm-new-problem__hint">{activeVariant.note}</p>
                      ) : null}
                    </fieldset>
                  ) : null}

                  <div className="fm-template-config__exec-grid">
                    <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                      <legend className="fm-new-problem__legend">Execution device</legend>
                      <SegmentedControl
                        aria-label="Execution device"
                        disabled={disabled}
                        options={[
                          { label: "Auto", value: "auto" },
                          { label: "CPU", value: "cpu" },
                          { label: "GPU", value: "gpu" },
                        ]}
                        value={requestedDevice}
                        onValueChange={(value) =>
                          setRequestedDevice(value as "auto" | "cpu" | "gpu")
                        }
                      />
                    </fieldset>
                    <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                      <legend className="fm-new-problem__legend">Precision</legend>
                      <SegmentedControl
                        aria-label="Floating-point precision"
                        disabled={disabled}
                        options={[
                          { label: "Double (f64)", value: "double" },
                          {
                            accessibleLabel: femSelected
                              ? "Single (f32), unavailable for FEM"
                              : undefined,
                            disabled: femSelected,
                            label: "Single (f32)",
                            value: "single",
                          },
                        ]}
                        value={effectivePrecision}
                        onValueChange={(value) =>
                          setRequestedPrecision(value as "double" | "single")
                        }
                      />
                    </fieldset>
                  </div>
                </section>

                <section className="fm-new-problem__section" aria-label="File locations and storage">
                  <div className="fm-new-problem__section-heading">
                    <FolderOpen size={15} aria-hidden="true" />
                    <h3>Project folder &amp; file locations</h3>
                  </div>

                  <div className="fm-new-problem__field">
                    <label htmlFor="fm-template-config-output">Results directory</label>
                    <div className="fm-new-problem__path-control">
                      <Input
                        aria-describedby={
                          outputInvalid
                            ? "fm-template-config-output-error fm-template-config-output-hint"
                            : "fm-template-config-output-hint"
                        }
                        aria-invalid={outputInvalid ? "true" : "false"}
                        disabled={disabled}
                        id="fm-template-config-output"
                        placeholder="Choose a directory…"
                        value={settings.output_parent}
                        onBlur={() => setOutputTouched(true)}
                        onChange={(event) => {
                          setOutputTouched(true);
                          update("output_parent", event.target.value);
                        }}
                      />
                      {canBrowse ? (
                        <Button
                          aria-label="Browse results directory"
                          disabled={disabled}
                          size="sm"
                          type="button"
                          variant="ghost"
                          onClick={() => void browse("output_parent")}
                        >
                          Browse…
                        </Button>
                      ) : null}
                    </div>
                    {outputInvalid && outputError ? (
                      <p
                        className="fm-new-problem__field-error"
                        id="fm-template-config-output-error"
                      >
                        {outputError}
                      </p>
                    ) : null}
                    <p className="fm-new-problem__hint" id="fm-template-config-output-hint">
                      An absolute directory on the machine running Fullmag.
                    </p>
                  </div>

                  <div className="fm-new-problem__field">
                    <div className="fm-new-problem__label-row">
                      <label htmlFor="fm-template-config-folder">Project folder</label>
                      <Button
                        disabled={disabled || folderOverride === null}
                        size="sm"
                        type="button"
                        variant="ghost"
                        onClick={() => setFolderOverride(null)}
                      >
                        Use suggested
                      </Button>
                    </div>
                    <Input
                      aria-describedby={
                        folderError
                          ? "fm-template-config-folder-error fm-template-config-folder-hint"
                          : "fm-template-config-folder-hint"
                      }
                      aria-invalid={folderError ? "true" : "false"}
                      aria-label="Project folder"
                      disabled={disabled}
                      id="fm-template-config-folder"
                      value={folder}
                      onChange={(event) => setFolderOverride(event.target.value)}
                    />
                    {folderError ? (
                      <p
                        className="fm-new-problem__field-error"
                        id="fm-template-config-folder-error"
                      >
                        {folderError}
                      </p>
                    ) : null}
                    <p className="fm-new-problem__hint" id="fm-template-config-folder-hint">
                      Subfolder inside Results directory; includes a timestamp by default.
                    </p>
                  </div>

                  <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                    <legend className="fm-new-problem__legend">Field &amp; table data</legend>
                    <SegmentedControl
                      aria-label="Data format"
                      disabled={disabled}
                      options={[
                        { label: "Zarr", value: "zarr" },
                        { label: "HDF5", value: "hdf5", disabled: !hdf5Supported },
                      ]}
                      value={settings.data_format}
                      onValueChange={(value) => update("data_format", value)}
                    />
                    <p className="fm-new-problem__hint">
                      {settings.data_format === "zarr"
                        ? "Chunked Zarr arrays suited to large runs and Python analysis."
                        : "Field and table datasets stored in HDF5 files."}
                    </p>
                  </fieldset>

                  <div className="fm-new-problem__field">
                    <label htmlFor="fm-template-config-temp">Temporary directory</label>
                    <div className="fm-new-problem__path-control">
                      <Input
                        aria-describedby={
                          tempInvalid
                            ? "fm-template-config-temp-error fm-template-config-temp-hint"
                            : "fm-template-config-temp-hint"
                        }
                        aria-invalid={tempInvalid ? "true" : "false"}
                        disabled={disabled}
                        id="fm-template-config-temp"
                        placeholder="Choose a temporary directory…"
                        value={tempParent}
                        onBlur={() => setTempTouched(true)}
                        onChange={(event) => {
                          setTempTouched(true);
                          update("temp_parent", event.target.value);
                        }}
                      />
                      {canBrowse ? (
                        <Button
                          aria-label="Browse temporary directory"
                          disabled={disabled}
                          size="sm"
                          type="button"
                          variant="ghost"
                          onClick={() => void browse("temp_parent")}
                        >
                          Browse…
                        </Button>
                      ) : null}
                    </div>
                    {tempInvalid && tempError ? (
                      <p
                        className="fm-new-problem__field-error"
                        id="fm-template-config-temp-error"
                      >
                        {tempError}
                      </p>
                    ) : null}
                    <p className="fm-new-problem__hint" id="fm-template-config-temp-hint">
                      Each run uses its own scratch folder separate from saved results.
                    </p>
                  </div>

                  <details className="fm-new-problem__advanced">
                    <summary>Cleanup &amp; existing results</summary>
                    <div className="fm-new-problem__advanced-fields">
                      <label
                        className="fm-new-problem__field"
                        htmlFor="fm-template-config-cleanup"
                      >
                        <span>Remove temporary files</span>
                        <Select
                          disabled={disabled}
                          value={settings.cleanup}
                          onValueChange={(value) =>
                            update(
                              "cleanup",
                              value as OutputStorageDefaultsRequest["cleanup"],
                            )
                          }
                        >
                          <SelectTrigger id="fm-template-config-cleanup">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value="on_success">After successful runs</SelectItem>
                            <SelectItem value="always">After every run</SelectItem>
                            <SelectItem value="never">Keep temporary files</SelectItem>
                          </SelectContent>
                        </Select>
                      </label>
                      <label
                        className="fm-new-problem__field"
                        htmlFor="fm-template-config-existing"
                      >
                        <span>If a destination already exists</span>
                        <Select
                          disabled={disabled}
                          value={settings.existing_output}
                          onValueChange={(value) =>
                            update(
                              "existing_output",
                              value as OutputStorageDefaultsRequest["existing_output"],
                            )
                          }
                        >
                          <SelectTrigger id="fm-template-config-existing">
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value="timestamp">Add a unique suffix</SelectItem>
                            <SelectItem value="error">Stop if destination exists</SelectItem>
                          </SelectContent>
                        </Select>
                      </label>
                    </div>
                  </details>

                  {storageContext.hasKernel ? (
                    <label className="fm-new-problem__check">
                      <Checkbox
                        checked={remember}
                        disabled={disabled}
                        onChange={(event) => setRemember(event.target.checked)}
                      />
                      <span>Use these storage settings for new projects</span>
                    </label>
                  ) : null}
                </section>
              </div>

              <aside className="fm-new-problem__preview" aria-label="Project and script summary">
                <div className="fm-new-problem__section-heading">
                  <Database size={16} aria-hidden="true" />
                  <h3>Project summary</h3>
                </div>
                <strong className="fm-new-problem__preview-name">
                  {projectName.trim() || "Untitled project"}
                </strong>
                <p className="fm-new-problem__preview-execution">
                  {template ? `${solver} · ` : ""}
                  {requestedDevice === "auto"
                    ? "Device: Auto"
                    : requestedDevice === "gpu"
                      ? "Device: GPU"
                      : "Device: CPU"}{" "}
                  · {effectivePrecision === "double" ? "f64" : "f32"}
                </p>
                {activeEstimate ? (
                  <p className="fm-new-problem__hint">
                    {activeEstimate.text} — {activeEstimate.note}
                  </p>
                ) : null}

                <div className="fm-new-problem__destination">
                  <span>Results location</span>
                  <code>
                    {storage?.output_dir ?? "Server default storage directory"}
                  </code>
                  <span className="fm-new-problem__format-badge">
                    {settings.data_format === "zarr" ? "Zarr arrays" : "HDF5 datasets"}
                  </span>
                </div>
                <div className="fm-new-problem__destination">
                  <span>Temporary files</span>
                  <code>{tempParent || "Server default temporary directory"}</code>
                </div>

                <div className="fm-new-problem__destination">
                  <span>Python execution consent</span>
                  <p className="fm-new-problem__hint">
                    Creating a project runs the script once in the Python helper to export its
                    model. Only continue if you trust it. The original script is stored in the
                    project.
                  </p>
                  <dl className="fm-template-config__facts">
                    <div>
                      <dt>File</dt>
                      <dd><code>{activeSource.fileName}</code></dd>
                    </div>
                    {template ? (
                      <div>
                        <dt>Method</dt>
                        <dd>{solver}</dd>
                      </div>
                    ) : null}
                    <div>
                      <dt>SHA-256</dt>
                      <dd>
                        <code>{hash ? `${hash}…` : "computing…"}</code>
                      </dd>
                    </div>
                    <div>
                      <dt>Size</dt>
                      <dd>{utf8Length(activeSource.text)} bytes</dd>
                    </div>
                  </dl>
                </div>

                {storageContext.hasActiveSession ? (
                  <div className="fm-new-problem__assurance">
                    <ShieldCheck size={16} aria-hidden="true" />
                    <p>
                      An active simulation is open. This project will open in a new session tab
                      without replacing your existing tab.
                    </p>
                  </div>
                ) : (
                  <div className="fm-new-problem__assurance">
                    <ShieldCheck size={16} aria-hidden="true" />
                    <p>
                      Results are kept. Cleanup removes only temporary folders created by Fullmag.
                    </p>
                  </div>
                )}
              </aside>
            </div>

            <div className="fm-new-problem__footer-wrap">
              <DialogFooter className="fm-new-problem__footer">
                <span className="fm-new-problem__footer-note">
                  {busy
                    ? "Evaluating script and creating project…"
                    : browsing
                      ? "Waiting for directory picker…"
                      : "The solver stays idle until you click Compute."}
                </span>
                <Button
                  disabled={disabled}
                  size="sm"
                  type="button"
                  variant="ghost"
                  onClick={() => onOpenChange(false)}
                >
                  Cancel
                </Button>
                <Button
                  disabled={!canSubmit}
                  size="sm"
                  type="submit"
                  variant="primary"
                >
                  {busy ? "Running the script…" : "Run script and create project"}
                </Button>
              </DialogFooter>
            </div>
          </form>
        </DialogContent>
      ) : null}
    </Dialog>
  );
}
