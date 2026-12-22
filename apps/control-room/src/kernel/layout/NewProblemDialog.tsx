"use client";

import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import {
  AlertCircle,
  AlertTriangle,
  CheckCircle2,
  Cpu,
  Database,
  FolderOpen,
  Layers,
  Lock,
  ShieldCheck,
  XCircle,
} from "lucide-react";

import {
  MODEL_READINESS_PATH,
  MODEL_SCENE_PATH,
  PLATFORM_GPUS_PATH,
  PLATFORM_OUTPUT_STORAGE_PATH,
  SESSION_CURRENT_PATH,
  SESSIONS_PATH,
} from "../api/apiPaths";
import type {
  OutputStorageDefaultsRequest,
  PlatformCapabilitiesResource,
  PlatformGpuInventoryResource,
} from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import { remoteBackends } from "../remote/remoteBackends";
import { analyzeSessionTabs } from "./analyzeSessionTabs";
import { createProblemWithPendingFormGuard } from "./createProblemWithPendingFormGuard";
import { homeView } from "./homeView";
import { markPendingTabSessionReplacement } from "./tabRoutes";
import { sessionRequestScopeKey } from "../resources/sessionResourceIdentity";
import {
  SESSION_STATUS_RESOURCE_KEY,
  useSessionResourceIdentity,
} from "../resources/useSessionStatus";
import { requestDomainSetupNavigation } from "./domainSetupNavigation";
import { useOutputStorageDefaults } from "../resources/useOutputStorageDefaults";
import { tauriInvoke } from "../persistence/ProjectDocumentController";
import { createProjectAuthoringSessionBinding } from "../persistence/ProjectAuthoringSessionBinding";
import { useProjectDocumentSnapshot } from "../persistence/ProjectDocumentStatus";
import {
  useOptionalCanUseLocalDesktopFs,
  useOptionalRuntimeContext,
} from "../runtime/useRuntimeContext";
import {
  resolveNewProblemBlockingReasons,
  resolveNewProblemExecution,
  type NewProblemBackend,
  type NewProblemDevicePreference,
  type NewProblemPrecision,
  type NewProblemQuickAction,
} from "./newProblemExecution";
import { GpuAllocationModeControl } from "@/shared/compute/GpuAllocationModeControl";
import {
  DEFAULT_GPU_SELECTION_DRAFT,
  formatGpuShortName,
  gpuSelectionDraftToWire,
  validateGpuSelectionDraft,
  type GpuSelectionDraft,
} from "@/shared/compute/gpuSelectionModel";
import { GpuTargetPicker } from "@/shared/compute/GpuTargetPicker";
import {
  joinStoragePath,
  newSimulationStorage,
  simulationTimestamp,
  suggestedProjectFolder,
  validateProjectFolder,
  validateStorageParent,
  validateStorageSeparation,
} from "./newProblemStorage";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/shared/ui/Dialog";
import { GridSample } from "@/shared/domain/mesh/GridSample";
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
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";

export type { NewProblemBackend, NewProblemPrecision };

export interface NewProblemRequest {
  readonly backend?: NewProblemBackend;
  /** Changes on every request, so the dialog remounts with fresh defaults. */
  readonly key: number;
  readonly open: boolean;
}

let pendingNewProblemRequest: { readonly backend?: NewProblemBackend } | null = null;
const pendingNewProblemListeners = new Set<() => void>();

/**
 * Opens the local New Simulation dialog even if triggered while transitioning
 * away from a remote tab whose local `AppMenuBar` is about to remount.
 */
export function requestNewProblemDialog(backend?: NewProblemBackend): void {
  pendingNewProblemRequest = { backend };
  for (const listener of pendingNewProblemListeners) listener();
}

export function resetNewProblemDialogRequestForTests(): void {
  pendingNewProblemRequest = null;
}

export function useNewProblemRequest(): readonly [NewProblemRequest, (open: boolean) => void] {
  const kernel = useKernel();
  const [request, setRequest] = useState<NewProblemRequest>(() => {
    if (pendingNewProblemRequest !== null) {
      const pending = pendingNewProblemRequest;
      pendingNewProblemRequest = null;
      return { backend: pending.backend, key: 1, open: true };
    }
    return { key: 0, open: false };
  });
  useEffect(() => {
    const consumePending = () => {
      if (pendingNewProblemRequest === null) return;
      const pending = pendingNewProblemRequest;
      pendingNewProblemRequest = null;
      setRequest((current) => ({
        backend: pending.backend,
        key: current.key + 1,
        open: true,
      }));
    };
    pendingNewProblemListeners.add(consumePending);
    consumePending();
    const unsubscribe = kernel.bus.on("workspace:new-problem-requested", ({ solver }) => {
      setRequest((current) => ({
        backend: solver === "FEM" ? "fem" : solver === "FDM" ? "fdm" : undefined,
        key: current.key + 1,
        open: true,
      }));
    });
    return () => {
      pendingNewProblemListeners.delete(consumePending);
      unsubscribe();
    };
  }, [kernel.bus]);
  const setOpen = useCallback((open: boolean) => {
    setRequest((current) => (current.open === open ? current : { ...current, open }));
  }, []);
  return [request, setOpen] as const;
}

function useNewProblemCapabilities(open: boolean): PlatformCapabilitiesResource | null {
  const kernel = useKernel();
  const [capabilities, setCapabilities] = useState<PlatformCapabilitiesResource | null>(null);
  const fetchCapabilities = kernel.api?.platform?.capabilities;

  useEffect(() => {
    if (!open || typeof fetchCapabilities !== "function") return;
    const controller = new AbortController();
    let active = true;
    void fetchCapabilities({ signal: controller.signal })
      .then((result) => {
        if (active && result && Array.isArray(result.engines)) {
          setCapabilities(result);
        }
      })
      .catch(() => {
        // Keep honest built-in capability defaults when runtime probing fails or is unserved.
      });
    return () => {
      active = false;
      controller.abort();
    };
  }, [open, fetchCapabilities]);

  return open ? capabilities : null;
}

function useNewProblemGpuInventory(open: boolean): PlatformGpuInventoryResource | null {
  const kernel = useKernel();
  const [inventory, setInventory] = useState<PlatformGpuInventoryResource | null>(null);
  const fetchGpus = kernel.api?.platform?.gpus;

  useEffect(() => {
    if (!open || typeof fetchGpus !== "function") return;
    const controller = new AbortController();
    let active = true;
    void fetchGpus({ signal: controller.signal })
      .then((result) => {
        if (active && result && Array.isArray(result.devices)) {
          setInventory(result);
        }
      })
      .catch(() => {
        // Keep GPU picker optional when the endpoint is unavailable or unserved in mocks.
      });
    return () => {
      active = false;
      controller.abort();
    };
  }, [open, fetchGpus]);

  return open ? inventory : null;
}

export function NewProblemDialog({
  hasActiveSession,
  initialBackend = "fdm",
  onOpenChange,
  open,
}: {
  readonly hasActiveSession: boolean;
  readonly initialBackend?: NewProblemBackend;
  readonly onOpenChange: (open: boolean) => void;
  readonly open: boolean;
}) {
  const kernel = useKernel();
  const activeSessionIdentity = useSessionResourceIdentity();
  const defaults = useOutputStorageDefaults(open);
  const capabilities = useNewProblemCapabilities(open);
  const gpuInventory = useNewProblemGpuInventory(open);
  const projectDocument = useProjectDocumentSnapshot();
  const blockingSummaryId = useId();
  const [timestamp] = useState(() => simulationTimestamp(new Date()));
  const [backend, setBackend] = useState<NewProblemBackend>(initialBackend);
  const [precision, setPrecision] = useState<NewProblemPrecision>("double");
  const [preferredDevice, setPreferredDevice] = useState<
    NewProblemDevicePreference | undefined
  >(undefined);
  const [gpuSelection, setGpuSelection] = useState<GpuSelectionDraft>(
    DEFAULT_GPU_SELECTION_DRAFT,
  );
  const [name, setName] = useState(() => `Simulation ${timestamp.replace("_", " ")}`);
  const [nameTouched, setNameTouched] = useState(false);
  const [outputTouched, setOutputTouched] = useState(false);
  const [tempTouched, setTempTouched] = useState(false);
  const [folderOverride, setFolderOverride] = useState<string | null>(null);
  const [overrides, setOverrides] = useState<Partial<OutputStorageDefaultsRequest>>({});
  const [remember, setRemember] = useState(true);
  const [sessionMode, setSessionMode] = useState<"replace" | "concurrent">("concurrent");
  const [confirmedReplaceTarget, setConfirmedReplaceTarget] = useState<{
    readonly scope: string | null;
    readonly sessionId: string | null;
    readonly sessionEpoch: number | null;
    readonly confirmedForReplace: boolean;
  } | null>(null);
  const [pending, setPending] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const runtimeContext = useOptionalRuntimeContext();
  const canUseLocalDesktopFs = useOptionalCanUseLocalDesktopFs();
  const canBrowseServer = Boolean(
    kernel.hasServerFileBrowserHost?.() &&
      kernel.requestServerFileBrowser &&
      (runtimeContext?.capabilities.server_file_browser ?? true),
  );
  const canBrowse = canBrowseServer || canUseLocalDesktopFs;
  const [creationAccepted, setCreationAccepted] = useState(false);
  const [domainSetupChoice, setDomainSetupChoice] = useState<"now" | "later">("later");
  const [error, setError] = useState<string | null>(null);

  const requestOpenChange = (nextOpen: boolean) => {
    if (pending || browsing) return;
    onOpenChange(nextOpen);
  };

  const base = defaults.data;
  const storageDefaultsErrorMessage =
    defaults.status === "error" && defaults.error?.message?.trim()
      ? defaults.error.message.trim()
      : null;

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
      name.replace(timestamp.replace("_", " "), "").trim(),
      timestamp,
    );
  const tempParent =
    settings.temp_parent ||
    (settings.output_parent
      ? joinStoragePath(settings.output_parent, ".fullmag-tmp")
      : "");
  const storage = newSimulationStorage(
    { ...settings, temp_parent: tempParent },
    folder,
  );
  const outputError = validateStorageParent(settings.output_parent);
  const folderError = validateProjectFolder(folder);
  const tempError =
    validateStorageParent(tempParent) ||
    validateStorageSeparation(storage.output_dir || "", tempParent);
  const hdf5Supported = Boolean(base?.supported_formats.includes("hdf5"));
  // Zarr is always supported by the backend even when saved workspace storage defaults fail to load.
  const formatAvailable = base
    ? base.supported_formats.includes(settings.data_format)
    : settings.data_format === "zarr";
  const hasManualOutputParent = Boolean(overrides.output_parent?.trim());
  const hasDirtyProject =
    projectDocument.state === "ready" && projectDocument.resource.dirty;
  // Preserve explicit Replace mode across transient identity loss (never silently
  // flipping an open Replace form to create_new_slot=true while identity reloads).
  const replaceCurrent = sessionMode === "replace";
  const targetSessionId =
    activeSessionIdentity?.sessionId ??
    (typeof kernel.api.getActiveSessionId === "function"
      ? kernel.api.getActiveSessionId()
      : null);
  const currentReplaceScope = activeSessionIdentity
    ? sessionRequestScopeKey(activeSessionIdentity)
    : (kernel.commands?.getSessionScopeKey?.() ?? null);
  const rawScopeEpoch = activeSessionIdentity?.requestScopeEpoch ?? null;
  const scopeEpochTail =
    rawScopeEpoch && rawScopeEpoch.includes(":")
      ? rawScopeEpoch.slice(rawScopeEpoch.lastIndexOf(":") + 1)
      : rawScopeEpoch;
  const parsedScopeEpoch = scopeEpochTail ? Number(scopeEpochTail.trim()) : Number.NaN;
  const currentReplaceEpoch =
    Number.isSafeInteger(parsedScopeEpoch) && parsedScopeEpoch >= 0 ? parsedScopeEpoch : null;
  const hasConfirmedReplaceTarget = Boolean(
    hasActiveSession && activeSessionIdentity && targetSessionId && currentReplaceScope,
  );
  const liveIdentityKey = hasConfirmedReplaceTarget
    ? `${targetSessionId}\u0000${currentReplaceScope}\u0000${currentReplaceEpoch ?? ""}`
    : null;
  const [lastLiveIdentityKey, setLastLiveIdentityKey] = useState<string | null>(liveIdentityKey);
  if (lastLiveIdentityKey !== liveIdentityKey) {
    setLastLiveIdentityKey(liveIdentityKey);
    if (confirmedReplaceTarget !== null) {
      setConfirmedReplaceTarget(null);
    }
  }
  const replaceIdentityUnavailable = replaceCurrent && !hasConfirmedReplaceTarget;
  const replaceConfirmed =
    confirmedReplaceTarget !== null &&
    confirmedReplaceTarget.confirmedForReplace === replaceCurrent &&
    (!replaceCurrent ||
      (hasConfirmedReplaceTarget &&
        confirmedReplaceTarget.scope === currentReplaceScope &&
        confirmedReplaceTarget.sessionId === targetSessionId &&
        confirmedReplaceTarget.sessionEpoch === currentReplaceEpoch));
  const gpuReservationOwnerId = replaceCurrent ? targetSessionId : null;
  const mustConfirmReplacement = replaceCurrent || (!hasActiveSession && hasDirtyProject);
  const disabled = pending || browsing || creationAccepted;
  const execution = resolveNewProblemExecution(
    backend,
    precision,
    capabilities,
    preferredDevice,
  );
  const detectedGpuCount = gpuInventory?.devices.length ?? 0;
  const recommendedGpuDevice = gpuInventory?.devices.find(
    (d) => d.uuid === gpuInventory.recommended_gpu_uuid,
  );
  const gpuControlsActive =
    preferredDevice === "gpu" ||
    preferredDevice === "auto" ||
    (execution.creationDevice === "gpu" && detectedGpuCount > 0);
  const gpuSelectionError =
    gpuControlsActive && execution.canCreate
      ? validateGpuSelectionDraft(gpuSelection, gpuInventory, gpuReservationOwnerId)
      : null;

  const blockingReasons = resolveNewProblemBlockingReasons({
    creationAccepted,
    execution,
    folderError,
    formatAvailable,
    gpuSelectionError,
    hasManualOutputParent,
    hasStorageBase: Boolean(base),
    mustConfirmReplacement,
    name,
    outputError,
    outputParent: settings.output_parent,
    pendingOrBrowsing: pending || browsing,
    projectDocumentLoading: projectDocument.state === "loading",
    replaceConfirmed,
    replaceIdentityUnavailable,
    storageDefaultsStatus: defaults.status,
    tempError,
    tempParentExplicit: settings.temp_parent,
  });

  const canCreate = !disabled && blockingReasons.length === 0;
  const primaryBlocker = blockingReasons[0] ?? null;
  const blockerSeverity = blockingReasons.some((item) => item.severity === "error")
    ? "error"
    : blockingReasons.some((item) => item.severity === "warning")
      ? "warning"
      : "info";

  const createDisabledTooltip = creationAccepted
    ? "This simulation has already been created."
    : pending
      ? "Creating simulation…"
      : browsing
        ? "Finish choosing a directory to continue."
        : primaryBlocker
          ? blockingReasons.length > 1
            ? `${primaryBlocker.message} (+${blockingReasons.length - 1} more)`
            : primaryBlocker.message
          : null;

  const footerNote = creationAccepted
    ? "Simulation created."
    : pending
      ? "Creating simulation…"
      : browsing
        ? "Waiting for directory picker…"
        : blockingReasons.length === 1
          ? "Resolve the item above to enable Create simulation."
          : blockingReasons.length > 1
            ? `Resolve ${blockingReasons.length} items above to enable Create simulation.`
            : "You can refine the model after creation.";

  const nameInvalid = !name.trim() && (nameTouched || Boolean(error));
  const outputInvalid = Boolean(
    outputError &&
      (settings.output_parent.trim() ||
        outputTouched ||
        defaults.status === "error"),
  );
  const tempInvalid = Boolean(
    tempError && (tempParent.trim() || tempTouched),
  );

  // Validation can reveal a hidden field. Only a user action should collapse
  // the disclosure again, including while the first valid character is typed.
  const storagePanel = useRef<HTMLDetailsElement>(null);
  const revealStorage = outputInvalid || tempInvalid || !!folderError || !formatAvailable || defaults.status === "error";
  useEffect(() => {
    if (open && revealStorage) storagePanel.current?.setAttribute("open", "");
  }, [open, revealStorage]);

  const update = <K extends keyof OutputStorageDefaultsRequest>(
    key: K,
    value: OutputStorageDefaultsRequest[K],
  ) => {
    setOverrides((current) => ({ ...current, [key]: value }));
  };

  const runQuickAction = (action: NewProblemQuickAction) => {
    if (disabled) return;
    if (action.kind === "retry-storage") {
      defaults.refetch();
      return;
    }
    if (action.kind === "switch-double") {
      setPrecision("double");
      return;
    }
    if (action.kind === "switch-zarr") {
      update("data_format", "zarr");
      return;
    }
    if (action.kind === "focus-field" && typeof document !== "undefined") {
      const target = document.getElementById(action.fieldId);
      if (target && "focus" in target && typeof target.focus === "function") {
        const storage = target.closest?.<HTMLDetailsElement>("details.fm-new-problem__storage");
        if (storage) storage.open = true;
        target.focus();
      }
    }
  };

  const browse = async (target: "output_parent" | "temp_parent") => {
    setBrowsing(true);
    setError(null);
    try {
      if (kernel.hasServerFileBrowserHost?.() && kernel.requestServerFileBrowser) {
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
      setError(
        cause instanceof Error ? cause.message : "Unable to select the directory.",
      );
    } finally {
      setBrowsing(false);
    }
  };

  const create = async () => {
    if (!canCreate || !execution.creationDevice) return;
    if (
      replaceCurrent &&
      (!replaceConfirmed ||
        !hasConfirmedReplaceTarget ||
        !confirmedReplaceTarget?.scope ||
        !confirmedReplaceTarget.sessionId)
    ) {
      return;
    }
    setPending(true);
    setError(null);
    try {
      const submitSessionId = replaceCurrent
        ? (confirmedReplaceTarget?.sessionId ?? targetSessionId)
        : null;
      const submitSessionEpoch = replaceCurrent
        ? (confirmedReplaceTarget?.sessionEpoch ?? currentReplaceEpoch)
        : null;
      const submitSessionScope = replaceCurrent
        ? (confirmedReplaceTarget?.scope ?? null)
        : null;
      const requestDevice = execution.sessionRequestDevice ?? execution.creationDevice;
      const includeGpuSelection =
        requestDevice !== "cpu" &&
        (preferredDevice === "gpu" ||
          preferredDevice === "auto" ||
          gpuSelection.selector !== "any_compatible" ||
          gpuSelection.allocationMode === "session_reserved" ||
          gpuSelection.selectionPolicy !== "auto" ||
          gpuSelection.minVramGiB.trim().length > 0);
      const gpuWire = includeGpuSelection ? gpuSelectionDraftToWire(gpuSelection) : null;
      const outcome = await createProblemWithPendingFormGuard(
        kernel.api.sessions,
        kernel.pendingForms,
        {
          backend,
          device: requestDevice,
          name: name.trim(),
          precision,
          create_new_slot: !replaceCurrent,
          replace_current: replaceCurrent,
          output_storage: storage,
          ...(replaceCurrent
            ? {
                ...(submitSessionId ? { replace_session_id: submitSessionId } : {}),
                ...(submitSessionEpoch !== null ? { replace_session_epoch: submitSessionEpoch } : {}),
                ...(submitSessionScope ? { replace_session_scope: submitSessionScope } : {}),
              }
            : {}),
          ...(gpuWire
            ? {
                gpu_selection: {
                  selector: gpuWire.selector,
                  device_uuids: gpuWire.device_uuids,
                  selection_policy: gpuWire.selection_policy,
                  allocation_mode: gpuWire.allocation_mode,
                  ...(gpuWire.vram_per_device_bytes !== undefined
                    ? { vram_per_device_bytes: gpuWire.vram_per_device_bytes }
                    : {}),
                },
              }
            : {}),
        },
        () => kernel.authoringHistory?.clear(),
      );
      // The ACK is final. Subsequent archive/defaults errors must never enable
      // a second session create with the same form.
      setCreationAccepted(true);
      // Leave any active standalone Analyze tab in the tab strip while moving
      // focus to the newly created live simulation tab.
      analyzeSessionTabs.deactivate();
      const isLocalWorkspace = remoteBackends.getSnapshot().activeRemoteId === null;
      if (isLocalWorkspace) {
        homeView.close();
      }
      const response = outcome.response;
      if (replaceCurrent && isLocalWorkspace) {
        markPendingTabSessionReplacement(targetSessionId, response.session_id);
      }
      if (typeof kernel.api.setActiveSessionId === "function") {
        kernel.api.setActiveSessionId(response.session_id);
      }
      // Recorded before the session readback can confirm the new session;
      // the session connectors apply it once the identity is confirmed.
      requestDomainSetupNavigation(
        response.session_id,
        domainSetupChoice === "now" ? "universe" : "model",
      );
      const revision = `session:${response.session_id}`;
      kernel.resources.invalidate(SESSIONS_PATH, revision);
      kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, revision);
      kernel.resources.invalidatePrefix(SESSION_CURRENT_PATH, revision);
      kernel.resources.invalidate(MODEL_SCENE_PATH, revision);
      kernel.resources.invalidate(MODEL_READINESS_PATH, revision);
      if (gpuWire) {
        kernel.resources.invalidate(PLATFORM_GPUS_PATH, revision);
      }
      const warnings: string[] = [];
      if (outcome.draftsPreserved || outcome.finalizationError) {
        warnings.push("Review your preserved Inspector changes before continuing.");
      } else if (kernel.projectDocument) {
        try {
          const project = await kernel.projectDocument.create(name.trim());
          const binding = createProjectAuthoringSessionBinding(
            kernel.api,
            project.project_id,
            response.session_id,
          );
          kernel.projectDocument.bindAuthoringSession(binding);
          const sceneDocument = await binding.readSceneDocument();
          await kernel.projectDocument.synchronizeAuthoring(
            sceneDocument,
            binding.verifyCurrent,
          );
        } catch (cause) {
          warnings.push(`The project document could not be prepared: ${message(cause)}`);
        }
      }
      if (remember) {
        try {
          await kernel.api.platform.saveOutputStorageDefaults({
            ...settings,
            temp_parent: tempParent,
          });
          kernel.resources.invalidate(
            PLATFORM_OUTPUT_STORAGE_PATH,
            `saved:${response.session_id}`,
          );
        } catch (cause) {
          warnings.push(`Storage defaults could not be saved: ${message(cause)}`);
        }
      }
      if (warnings.length) {
        setError(`The simulation was created. ${warnings.join(" ")}`);
      } else {
        requestOpenChange(false);
      }
    } catch (cause) {
      setError(message(cause));
    } finally {
      setPending(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={requestOpenChange}>
      <DialogContent className="fm-new-problem">
        <DialogHeader className="fm-new-problem__header">
          <div className="fm-new-problem__heading-icon" aria-hidden="true">
            <Layers size={20} />
          </div>
          <div>
            <DialogTitle>New simulation</DialogTitle>
            <DialogDescription>
              Set up your model and choose where its results will live.
            </DialogDescription>
          </div>
          <span
            className="fm-new-problem__profile"
            data-unavailable={!execution.canCreate || undefined}
          >
            {execution.headerProfileLabel}
          </span>
        </DialogHeader>
        <form
          className="fm-new-problem__form"
          noValidate
          onSubmit={(event) => {
            event.preventDefault();
            void create();
          }}
        >
          <div className="fm-dialog__body fm-new-problem__body">
            {defaults.status === "loading" && !base ? (
              <p className="fm-new-problem__notice" role="status">
                Loading your storage settings…
              </p>
            ) : null}
            {defaults.status === "error" ? (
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
                      ? "Using your manually entered directories with Zarr. HDF5 availability could not be verified."
                      : "Enter Results and Temporary directories manually below to continue with Zarr, or retry loading defaults."}
                  </p>
                  {storageDefaultsErrorMessage ? (
                    <p className="fm-new-problem__storage-alert-detail">
                      {storageDefaultsErrorMessage}
                    </p>
                  ) : null}
                </div>
                <Button
                  disabled={disabled}
                  size="sm"
                  type="button"
                  variant="secondary"
                  onClick={() => defaults.refetch()}
                >
                  Try again
                </Button>
              </div>
            ) : null}
            {!formatAvailable ? (
              <p className="fm-new-problem__error" role="alert">
                The selected data format is unavailable in this runtime. Switch to Zarr to
                continue.
              </p>
            ) : null}
            {error ? (
              <p className="fm-new-problem__error" role="alert">
                {error}
              </p>
            ) : null}
            <div className="fm-new-problem__fields">
              <section className="fm-new-problem__section" aria-label="Simulation setup">
                <div className="fm-new-problem__field">
                  <label htmlFor="fm-new-problem-name">Simulation name</label>
                  <Input
                    aria-describedby={nameInvalid ? "fm-new-problem-name-error" : undefined}
                    aria-invalid={nameInvalid ? "true" : "false"}
                    autoFocus
                    disabled={disabled}
                    id="fm-new-problem-name"
                    placeholder="Name your study"
                    maxLength={128}
                    required
                    value={name}
                    onBlur={() => setNameTouched(true)}
                    onChange={(event) => {
                      setNameTouched(true);
                      setName(event.target.value);
                    }}
                  />
                  {nameInvalid ? (
                    <p
                      className="fm-new-problem__field-error"
                      id="fm-new-problem-name-error"
                    >
                      Enter a simulation name.
                    </p>
                  ) : null}
                </div>
                <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                  <legend className="fm-new-problem__legend">Discretization</legend>
                  <SegmentedControl
                    aria-label="Discretization"
                    className="fm-new-problem__methods"
                    disabled={disabled}
                    options={[
                      { label: "FDM", value: "fdm", leadingIcon: <GridSample fem={false} /> },
                      { label: "FEM", value: "fem", leadingIcon: <GridSample fem /> },
                    ]}
                    value={backend}
                    onValueChange={(nextBackend) => {
                      setBackend(nextBackend);
                      if (nextBackend === "fem" && precision === "single") {
                        setPrecision("double");
                      }
                    }}
                  />
                  <p className="fm-new-problem__hint">
                    {backend === "fdm"
                      ? "A regular grid for finite difference simulations. Configure Universe bounds and grid settings now or later; automatic bounds are derived after geometry is added."
                      : "A mesh for finite element simulations. Configure Universe domain policy now or later; automatic bounds are derived after geometry is added."}
                  </p>
                </fieldset>
                <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                  <legend className="fm-new-problem__legend">Floating-point precision</legend>
                  <SegmentedControl
                    aria-label="Floating-point precision"
                    disabled={disabled}
                    options={[
                      { label: "Double (f64)", value: "double" },
                      {
                        accessibleLabel:
                          backend === "fem"
                            ? "Single (f32), unavailable for FEM"
                            : undefined,
                        disabled: backend === "fem",
                        label: "Single (f32)",
                        value: "single",
                      },
                    ]}
                    value={precision}
                    onValueChange={(nextPrecision) => {
                      setPrecision(nextPrecision);
                      if (nextPrecision === "single" && preferredDevice === "cpu") {
                        setPreferredDevice(undefined);
                      }
                    }}
                  />
                  {backend === "fem" ? (
                    <p className="fm-new-problem__hint">
                      Single precision (f32) is not available for FEM yet.
                    </p>
                  ) : null}
                  <div
                    className="fm-new-problem__precision-overview"
                    aria-label={`${backend.toUpperCase()} precision support overview`}
                  >
                    {execution.precisionSummaries.map((summary) => (
                      <div
                        className="fm-new-problem__precision-chip"
                        data-available={summary.available ? "true" : "false"}
                        data-selected={summary.precision === precision ? "true" : "false"}
                        key={summary.precision}
                      >
                        {summary.available ? (
                          <CheckCircle2 size={13} aria-hidden="true" />
                        ) : (
                          <XCircle size={13} aria-hidden="true" />
                        )}
                        <span className="fm-new-problem__precision-chip-name">
                          {summary.shortLabel}
                        </span>
                        <span className="fm-new-problem__precision-chip-badge">
                          {summary.badge}
                        </span>
                      </div>
                    ))}
                  </div>
                  <div
                    className="fm-new-problem__availability"
                    aria-label={`${backend.toUpperCase()} ${execution.precisionLabel} solver availability`}
                  >
                    {execution.devices.map((device) => (
                      <div
                        className="fm-new-problem__device-card"
                        data-available={device.available ? "true" : "false"}
                        data-selected={device.selectedForCreation ? "true" : "false"}
                        key={device.device}
                      >
                        <div className="fm-new-problem__device-header">
                          <span className="fm-new-problem__device-name">
                            {device.available ? (
                              <CheckCircle2 size={14} aria-hidden="true" />
                            ) : (
                              <XCircle size={14} aria-hidden="true" />
                            )}
                            {device.label}
                          </span>
                          <span className="fm-new-problem__device-status">
                            {device.available
                              ? device.selectedForCreation
                                ? "Available · initial"
                                : "Available"
                              : "Unavailable"}
                          </span>
                        </div>
                        <p className="fm-new-problem__device-note">{device.note}</p>
                      </div>
                    ))}
                  </div>
                  {!execution.canCreate && execution.blockingTitle ? (
                    <p className="fm-new-problem__field-error" role="status">
                      {execution.blockingTitle} {execution.blockingDetail}
                    </p>
                  ) : null}
                </fieldset>
                <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                  <legend className="fm-new-problem__legend">Execution device</legend>
                  <SegmentedControl
                    aria-label="Execution device"
                    disabled={disabled}
                    options={[
                      {
                        label: "CPU",
                        value: "cpu",
                        disabled: !execution.devices[0].available,
                      },
                      { label: "Auto", value: "auto" },
                      {
                        label: "GPU (CUDA)",
                        value: "gpu",
                        disabled: !execution.devices[1].available,
                      },
                    ]}
                    value={preferredDevice ?? execution.sessionRequestDevice ?? "cpu"}
                    onValueChange={(value) =>
                      setPreferredDevice(value as NewProblemDevicePreference)
                    }
                  />
                  {!gpuControlsActive && detectedGpuCount > 0 ? (
                    <div className="fm-gpu-picker__recommendation" role="status">
                      <Cpu size={14} className="fm-gpu-picker__recommendation-icon" aria-hidden="true" />
                      <div style={{ display: "flex", flexDirection: "column", gap: 6, flex: 1 }}>
                        <span>
                          {detectedGpuCount} NVIDIA {detectedGpuCount === 1 ? "GPU" : "GPUs"} detected
                          {recommendedGpuDevice
                            ? ` (recommended: ${formatGpuShortName(recommendedGpuDevice.name)})`
                            : ""}
                          .
                        </span>
                        <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                          <Button
                            type="button"
                            size="sm"
                            variant="secondary"
                            disabled={disabled}
                            onClick={() => {
                              setPreferredDevice("auto");
                              setGpuSelection((current) => ({
                                ...current,
                                allocationMode: "on_compute",
                              }));
                            }}
                          >
                            Use GPU (Auto)
                          </Button>
                          <Button
                            type="button"
                            size="sm"
                            variant="secondary"
                            disabled={disabled}
                            onClick={() => {
                              setPreferredDevice("gpu");
                              setGpuSelection((current) => ({
                                ...current,
                                allocationMode: "session_reserved",
                              }));
                            }}
                          >
                            <Lock size={11} aria-hidden="true" />
                            Reserve GPU for session
                          </Button>
                        </div>
                      </div>
                    </div>
                  ) : null}
                  {gpuControlsActive ? (
                    <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                      <GpuTargetPicker
                        value={gpuSelection}
                        onChange={setGpuSelection}
                        inventory={gpuInventory}
                        disabled={disabled}
                        currentSessionId={gpuReservationOwnerId}
                        legend="CUDA GPU selection"
                      />
                      <GpuAllocationModeControl
                        mode={gpuSelection.allocationMode}
                        onModeChange={(allocationMode) =>
                          setGpuSelection((current) => ({ ...current, allocationMode }))
                        }
                        disabled={disabled}
                      />
                    </div>
                  ) : null}
                </fieldset>
                <fieldset className="fm-new-problem__field fm-new-problem__fieldset">
                  <legend className="fm-new-problem__legend">Domain setup</legend>
                  <SegmentedControl
                    aria-label="Domain setup timing"
                    disabled={disabled}
                    options={[
                      { label: "Configure later", value: "later" },
                      { label: "Configure now", value: "now" },
                    ]}
                    value={domainSetupChoice}
                    onValueChange={(value) =>
                      setDomainSetupChoice(value as "now" | "later")
                    }
                  />
                  <p className="fm-new-problem__hint">
                    Configure now opens the existing Universe Inspector after this
                    simulation is created. You can keep automatic bounds until geometry is
                    added.
                  </p>
                </fieldset>
              </section>
              <details ref={storagePanel} className="fm-new-problem__storage">
                <summary>Output and storage</summary>
                <section className="fm-new-problem__section" aria-label="Results storage">
                  <div className="fm-new-problem__section-heading">
                    <FolderOpen size={15} aria-hidden="true" />
                    <h3>Results storage</h3>
                  </div>
                  <PathField
                    canBrowse={canBrowse}
                    description="An absolute directory on the machine running Fullmag (for example /state/runs/projects)."
                    disabled={disabled}
                    error={outputError}
                    id="fm-new-problem-output"
                    invalid={outputInvalid}
                    label="Results directory"
                    value={settings.output_parent}
                    onBlur={() => setOutputTouched(true)}
                    onBrowse={() => void browse("output_parent")}
                    onChange={(value) => {
                      setOutputTouched(true);
                      update("output_parent", value);
                    }}
                  />
                  <div className="fm-new-problem__field">
                    <div className="fm-new-problem__label-row">
                      <label htmlFor="fm-new-problem-folder">Project folder</label>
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
                          ? "fm-new-problem-folder-error fm-new-problem-folder-hint"
                          : "fm-new-problem-folder-hint"
                      }
                      aria-invalid={folderError ? "true" : "false"}
                      aria-label="Project folder"
                      disabled={disabled}
                      id="fm-new-problem-folder"
                      value={folder}
                      onChange={(event) => setFolderOverride(event.target.value)}
                    />
                    {folderError ? (
                      <p
                        className="fm-new-problem__field-error"
                        id="fm-new-problem-folder-error"
                      >
                        {folderError}
                      </p>
                    ) : null}
                    <p className="fm-new-problem__hint" id="fm-new-problem-folder-hint">
                      The suggested name includes a timestamp.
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
                        ? "Chunked arrays, suited to large simulations and Python analysis."
                        : "Field and table datasets stored in HDF5 files."}
                    </p>
                    {base?.hdf5_unavailable_reason ? (
                      <p className="fm-new-problem__hint">{base.hdf5_unavailable_reason}</p>
                    ) : !base && defaults.status === "error" ? (
                      <p className="fm-new-problem__hint">
                        HDF5 availability requires storage defaults to load; Zarr is ready.
                      </p>
                    ) : null}
                  </fieldset>
                </section>
                <section className="fm-new-problem__section" aria-label="Temporary storage">
                  <PathField
                    canBrowse={canBrowse}
                    description="Each run uses its own folder inside this directory."
                    disabled={disabled}
                    error={tempError}
                    id="fm-new-problem-temp"
                    invalid={tempInvalid}
                    label="Temporary directory"
                    value={tempParent}
                    onBlur={() => setTempTouched(true)}
                    onBrowse={() => void browse("temp_parent")}
                    onChange={(value) => {
                      setTempTouched(true);
                      update("temp_parent", value);
                    }}
                  />
                  <details className="fm-new-problem__advanced">
                    <summary>Cleanup &amp; existing results</summary>
                    <div className="fm-new-problem__advanced-fields">
                      <label
                        className="fm-new-problem__field"
                        htmlFor="fm-new-problem-cleanup"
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
                          <SelectTrigger id="fm-new-problem-cleanup">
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
                        htmlFor="fm-new-problem-existing"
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
                          <SelectTrigger id="fm-new-problem-existing">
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
                  <label className="fm-new-problem__check">
                    <Checkbox
                      checked={remember}
                      disabled={disabled}
                      onChange={(event) => setRemember(event.target.checked)}
                    />
                    <span>Use these storage settings for new simulations</span>
                  </label>
                  {defaults.status === "error" && remember ? (
                    <p className="fm-new-problem__hint">
                      Workspace defaults are currently unavailable; creation still proceeds
                      even if saving defaults fails.
                    </p>
                  ) : null}
                </section>
              </details>
            </div>
            <aside className="fm-new-problem__preview" aria-label="Storage preview">
              <div className="fm-new-problem__section-heading">
                <Database size={16} aria-hidden="true" />
                <h3>Your simulation</h3>
              </div>
              <strong className="fm-new-problem__preview-name">
                {name.trim() || "Untitled simulation"}
              </strong>
              <p
                className="fm-new-problem__preview-execution"
                data-unavailable={!execution.canCreate || undefined}
              >
                {execution.previewExecutionLine}
              </p>
              <p className="fm-new-problem__hint">{execution.previewExecutionNote}</p>
              <div className="fm-new-problem__destination">
                <span>Results</span>
                <code>
                  {settings.output_parent
                    ? storage.output_dir
                    : "Choose a results directory"}
                </code>
                <span className="fm-new-problem__format-badge">
                  {settings.data_format === "zarr" ? "Zarr arrays" : "HDF5 datasets"}
                </span>
              </div>
              <div className="fm-new-problem__destination">
                <span>Temporary files</span>
                <code>{tempParent || "Choose a temporary directory"}</code>
                <p className="fm-new-problem__hint">
                  {settings.cleanup === "on_success"
                    ? "Removed after success. Kept if a run fails."
                    : settings.cleanup === "always"
                      ? "Removed after a run finishes, including failures."
                      : "Kept until you remove them."}
                </p>
              </div>
              <div className="fm-new-problem__assurance">
                <ShieldCheck size={16} aria-hidden="true" />
                <p>
                  Results are kept. Cleanup removes only temporary folders created by
                  Fullmag.
                </p>
              </div>
            </aside>
            {(hasActiveSession || replaceCurrent) && !creationAccepted ? (
              <div className="fm-new-problem__field fm-new-problem__replacement">
                <span>Active simulation</span>
                <SegmentedControl
                  aria-label="Active simulation behavior"
                  disabled={disabled}
                  options={[
                    { label: "Replace current", value: "replace" },
                    { label: "Open as new concurrent session", value: "concurrent" },
                  ]}
                  value={sessionMode}
                  onValueChange={(value) => {
                    setSessionMode(value as "replace" | "concurrent");
                    setConfirmedReplaceTarget(null);
                  }}
                />
              </div>
            ) : null}
            {mustConfirmReplacement && !creationAccepted ? (
              <label
                className="fm-new-problem__check fm-new-problem__replacement"
                htmlFor="fm-new-problem-replace"
              >
                <Checkbox
                  checked={replaceConfirmed}
                  disabled={disabled || replaceIdentityUnavailable}
                  id="fm-new-problem-replace"
                  onChange={(event) => {
                    if (event.target.checked && !replaceIdentityUnavailable) {
                      setConfirmedReplaceTarget({
                        scope: currentReplaceScope,
                        sessionId: targetSessionId,
                        sessionEpoch: currentReplaceEpoch,
                        confirmedForReplace: replaceCurrent,
                      });
                    } else {
                      setConfirmedReplaceTarget(null);
                    }
                  }}
                />
                <span>
                  Replace the active simulation and its unsaved project changes.
                </span>
              </label>
            ) : null}
          </div>
          <div className="fm-new-problem__footer-wrap">
            {blockingReasons.length > 0 ? (
              <div
                aria-live="polite"
                className="fm-new-problem__blocker"
                data-severity={blockerSeverity}
                role="status"
              >
                <AlertCircle
                  className="fm-new-problem__blocker-icon"
                  size={16}
                  aria-hidden="true"
                />
                <div className="fm-new-problem__blocker-copy" id={blockingSummaryId}>
                  <strong className="fm-new-problem__blocker-title">
                    Cannot create simulation yet
                  </strong>
                  {blockingReasons.length === 1 && primaryBlocker ? (
                    <p className="fm-new-problem__blocker-text">
                      {primaryBlocker.message}
                      {primaryBlocker.detail ? ` ${primaryBlocker.detail}` : ""}
                    </p>
                  ) : (
                    <ul className="fm-new-problem__blocker-list">
                      {blockingReasons.map((reason) => (
                        <li key={reason.id}>{reason.message}</li>
                      ))}
                    </ul>
                  )}
                </div>
                {primaryBlocker?.quickAction ? (
                  <div className="fm-new-problem__blocker-actions">
                    <Button
                      disabled={disabled}
                      size="sm"
                      type="button"
                      variant="secondary"
                      onClick={() => runQuickAction(primaryBlocker.quickAction!)}
                    >
                      {primaryBlocker.quickAction.label}
                    </Button>
                  </div>
                ) : null}
              </div>
            ) : null}
            <DialogFooter className="fm-new-problem__footer">
              <span className="fm-new-problem__footer-note">{footerNote}</span>
              <DialogClose asChild>
                <Button
                  disabled={pending || browsing}
                  size="sm"
                  type="button"
                  variant="ghost"
                >
                  {creationAccepted ? "Close" : "Cancel"}
                </Button>
              </DialogClose>
              <TooltipProvider delayDuration={250}>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <span
                      className="fm-disabled-reason"
                      data-disabled-reason={!canCreate && createDisabledTooltip ? "" : undefined}
                      tabIndex={!canCreate && createDisabledTooltip ? 0 : undefined}
                    >
                      <Button
                        aria-describedby={
                          blockingReasons.length > 0 ? blockingSummaryId : undefined
                        }
                        disabled={!canCreate}
                        size="sm"
                        type="submit"
                        variant="primary"
                      >
                        {pending ? "Creating…" : "Create simulation"}
                      </Button>
                    </span>
                  </TooltipTrigger>
                  {!canCreate && createDisabledTooltip ? (
                    <TooltipContent align="end">{createDisabledTooltip}</TooltipContent>
                  ) : null}
                </Tooltip>
              </TooltipProvider>
            </DialogFooter>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function PathField({
  label,
  id,
  value,
  onChange,
  onBlur,
  onBrowse,
  canBrowse,
  description,
  disabled,
  invalid,
  error,
}: {
  readonly label: string;
  readonly id: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly onBlur?: () => void;
  readonly onBrowse: () => void;
  readonly canBrowse: boolean;
  readonly description: string;
  readonly disabled: boolean;
  readonly invalid: boolean;
  readonly error?: string | null;
}) {
  const resolvedError = invalid ? error || validateStorageParent(value) : null;
  const describedBy = resolvedError ? `${id}-error ${id}-hint` : `${id}-hint`;
  return (
    <div className="fm-new-problem__field">
      <label htmlFor={id}>{label}</label>
      <div className="fm-new-problem__path-control">
        <Input
          aria-describedby={describedBy}
          aria-invalid={invalid ? "true" : "false"}
          disabled={disabled}
          id={id}
          placeholder="Choose a directory…"
          value={value}
          onBlur={onBlur}
          onChange={(event) => onChange(event.target.value)}
        />
        {canBrowse ? (
          <Button
            aria-label={`Browse ${label.toLowerCase()}`}
            disabled={disabled}
            size="sm"
            type="button"
            variant="ghost"
            onClick={onBrowse}
          >
            Browse…
          </Button>
        ) : null}
      </div>
      {resolvedError ? (
        <p className="fm-new-problem__field-error" id={`${id}-error`}>
          {resolvedError}
        </p>
      ) : null}
      <p className="fm-new-problem__hint" id={`${id}-hint`}>
        {description}
      </p>
    </div>
  );
}

function message(cause: unknown): string {
  return cause instanceof Error ? cause.message : "Unable to create the simulation.";
}
