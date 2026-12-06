import type { PlatformCapabilitiesResource } from "../api/apiTypes";
import type { ResourceStatus } from "../resources/resourceTypes";

export type NewProblemBackend = "fdm" | "fem";
export type NewProblemPrecision = "double" | "single";
export type NewProblemDevice = "cpu" | "gpu";
export type NewProblemDevicePreference = "auto" | "cpu" | "gpu";

export interface NewProblemDeviceSupport {
  readonly available: boolean;
  readonly device: NewProblemDevice;
  readonly experimental: boolean;
  readonly label: string;
  readonly note: string;
  readonly runtimeFamily: string | null;
  readonly scratchSupported: boolean;
  readonly selectedForCreation: boolean;
}

export interface NewProblemPrecisionSummary {
  readonly available: boolean;
  readonly availableDevices: readonly NewProblemDevice[];
  readonly badge: string;
  readonly precision: NewProblemPrecision;
  readonly shortLabel: string;
}

export interface NewProblemExecutionResolution {
  readonly backend: NewProblemBackend;
  readonly blockingDetail: string | null;
  readonly blockingTitle: string | null;
  readonly canCreate: boolean;
  readonly creationDevice: NewProblemDevice | null;
  readonly sessionRequestDevice: NewProblemDevicePreference | null;
  readonly devices: readonly [NewProblemDeviceSupport, NewProblemDeviceSupport];
  readonly headerProfileLabel: string;
  readonly precision: NewProblemPrecision;
  readonly precisionLabel: string;
  readonly precisionSummaries: readonly [
    NewProblemPrecisionSummary,
    NewProblemPrecisionSummary,
  ];
  readonly previewExecutionLine: string;
  readonly previewExecutionNote: string;
  readonly source: "fallback" | "runtime";
}

export type NewProblemQuickAction =
  | { readonly kind: "retry-storage"; readonly label: string }
  | { readonly kind: "switch-double"; readonly label: string }
  | { readonly kind: "switch-zarr"; readonly label: string }
  | { readonly kind: "focus-field"; readonly fieldId: string; readonly label: string };

export interface NewProblemBlockingReason {
  readonly detail?: string;
  readonly id: string;
  readonly message: string;
  readonly quickAction?: NewProblemQuickAction;
  readonly severity: "error" | "info" | "warning";
}

export interface NewProblemBlockingInput {
  readonly creationAccepted: boolean;
  readonly execution: NewProblemExecutionResolution;
  readonly folderError: string | null;
  readonly formatAvailable: boolean;
  readonly gpuSelectionError?: string | null;
  readonly hasManualOutputParent: boolean;
  readonly hasStorageBase: boolean;
  readonly mustConfirmReplacement: boolean;
  readonly name: string;
  readonly outputError: string | null;
  readonly outputParent: string;
  readonly pendingOrBrowsing: boolean;
  readonly projectDocumentLoading: boolean;
  readonly replaceConfirmed: boolean;
  readonly replaceIdentityUnavailable?: boolean;
  readonly storageDefaultsStatus: ResourceStatus;
  readonly tempError: string | null;
  readonly tempParentExplicit: string | null;
}

type HostEngineEntry = PlatformCapabilitiesResource["engines"][number];

const DEVICES: readonly [NewProblemDevice, NewProblemDevice] = ["cpu", "gpu"];
const PRECISIONS: readonly [NewProblemPrecision, NewProblemPrecision] = ["double", "single"];

/**
 * Matches `fullmag_runner::scratch_authoring_capabilities` in the backend
 * (`POST /v2/sessions` accepts `fdm|fem cpu|gpu|auto double` or `fdm gpu|auto single`).
 */
export function isScratchExecutionSupported(
  backend: NewProblemBackend,
  device: NewProblemDevice,
  precision: NewProblemPrecision,
): boolean {
  if (backend === "fdm") {
    if (device === "cpu") return precision === "double";
    return precision === "double" || precision === "single";
  }
  return precision === "double";
}

function defaultFallbackDeviceSupport(
  backend: NewProblemBackend,
  device: NewProblemDevice,
  precision: NewProblemPrecision,
): Omit<NewProblemDeviceSupport, "selectedForCreation"> {
  const label = device.toUpperCase();
  const scratchSupported = isScratchExecutionSupported(backend, device, precision);

  if (backend === "fdm" && precision === "double") {
    return device === "cpu"
      ? {
          available: true,
          device,
          experimental: false,
          label,
          note: "cpu-reference · default preparation target",
          runtimeFamily: "cpu-reference",
          scratchSupported,
        }
      : {
          available: true,
          device,
          experimental: false,
          label,
          note: "fdm-cuda · select per run in Study > Execution",
          runtimeFamily: "fdm-cuda",
          scratchSupported,
        };
  }

  if (backend === "fdm" && precision === "single") {
    return device === "cpu"
      ? {
          available: false,
          device,
          experimental: false,
          label,
          note: "CPU solver supports Double (f64) only.",
          runtimeFamily: null,
          scratchSupported,
        }
      : {
          available: true,
          device,
          experimental: false,
          label,
          note: "fdm-cuda · required for Single (f32)",
          runtimeFamily: "fdm-cuda",
          scratchSupported,
        };
  }

  if (backend === "fem" && precision === "double") {
    return device === "cpu"
      ? {
          available: true,
          device,
          experimental: true,
          label,
          note: "fem-cpu-native · experimental",
          runtimeFamily: "fem-cpu-native",
          scratchSupported,
        }
      : {
          available: true,
          device,
          experimental: true,
          label,
          note: "fem-gpu · experimental · select in Study > Execution",
          runtimeFamily: "fem-gpu",
          scratchSupported,
        };
  }

  return {
    available: false,
    device,
    experimental: false,
    label,
    note:
      device === "cpu"
        ? "FEM solvers currently require Double (f64)."
        : "FEM Single (f32) is not available yet.",
    runtimeFamily: null,
    scratchSupported,
  };
}

function defaultUnavailableReason(
  backend: NewProblemBackend,
  device: NewProblemDevice,
  precision: NewProblemPrecision,
): string {
  if (backend === "fdm" && device === "cpu" && precision === "single") {
    return "CPU solver supports Double (f64) only.";
  }
  if (backend === "fem" && precision === "single") {
    return device === "cpu"
      ? "FEM solvers currently require Double (f64)."
      : "FEM Single (f32) is not available yet.";
  }
  if (backend === "fdm" && device === "gpu" && precision === "single") {
    return "CUDA Single (f32) GPU solver is unavailable in this runtime.";
  }
  if (device === "gpu") {
    return `${backend.toUpperCase()} GPU solver is unavailable in this runtime.`;
  }
  return `${backend.toUpperCase()} CPU solver is unavailable in this runtime.`;
}

function findMatchingEngine(
  engines: readonly HostEngineEntry[],
  backend: NewProblemBackend,
  device: NewProblemDevice,
  precision: NewProblemPrecision,
): HostEngineEntry | null {
  const matches = engines.filter(
    (engine) =>
      engine.backend.toLowerCase() === backend &&
      engine.device.toLowerCase() === device &&
      engine.precision.toLowerCase() === precision,
  );
  if (matches.length === 0) return null;
  return (
    matches.find((engine) => engine.status.toLowerCase() === "available") ??
    matches[0] ??
    null
  );
}

function resolveDeviceSupportForPair(
  backend: NewProblemBackend,
  device: NewProblemDevice,
  precision: NewProblemPrecision,
  capabilities: PlatformCapabilitiesResource | null,
): Omit<NewProblemDeviceSupport, "selectedForCreation"> {
  if (!capabilities) {
    return defaultFallbackDeviceSupport(backend, device, precision);
  }

  const label = device.toUpperCase();
  const scratchSupported = isScratchExecutionSupported(backend, device, precision);
  const entry = findMatchingEngine(capabilities.engines, backend, device, precision);

  if (!entry) {
    return {
      available: false,
      device,
      experimental: false,
      label,
      note: defaultUnavailableReason(backend, device, precision),
      runtimeFamily: null,
      scratchSupported,
    };
  }

  const available = entry.status.toLowerCase() === "available";
  const experimental = entry.stability.toLowerCase() === "experimental";
  const runtimeFamily = entry.runtime_family || null;

  if (!available) {
    return {
      available: false,
      device,
      experimental,
      label,
      note: entry.status_reason?.trim() || defaultUnavailableReason(backend, device, precision),
      runtimeFamily,
      scratchSupported,
    };
  }

  const detailParts: string[] = [];
  if (runtimeFamily) detailParts.push(runtimeFamily);
  if (experimental) detailParts.push("experimental");
  if (!scratchSupported && device === "gpu") {
    detailParts.push("select in Study > Execution");
  } else if (backend === "fdm" && precision === "single" && device === "gpu") {
    detailParts.push("initial target");
  }

  return {
    available: true,
    device,
    experimental,
    label,
    note: detailParts.join(" · ") || "Available",
    runtimeFamily,
    scratchSupported,
  };
}

function pickCreationDevice(
  cpu: Omit<NewProblemDeviceSupport, "selectedForCreation">,
  gpu: Omit<NewProblemDeviceSupport, "selectedForCreation">,
  preferredDevice?: NewProblemDevicePreference,
): {
  readonly creationDevice: NewProblemDevice | null;
  readonly sessionRequestDevice: NewProblemDevicePreference | null;
} {
  if (preferredDevice === "gpu") {
    if (gpu.available && gpu.scratchSupported) {
      return { creationDevice: "gpu", sessionRequestDevice: "gpu" };
    }
    return { creationDevice: null, sessionRequestDevice: null };
  }
  if (preferredDevice === "cpu") {
    if (cpu.available && cpu.scratchSupported) {
      return { creationDevice: "cpu", sessionRequestDevice: "cpu" };
    }
    return { creationDevice: null, sessionRequestDevice: null };
  }
  if (preferredDevice === "auto") {
    if (gpu.available && gpu.scratchSupported) {
      return { creationDevice: "gpu", sessionRequestDevice: "auto" };
    }
    if (cpu.available && cpu.scratchSupported) {
      return { creationDevice: "cpu", sessionRequestDevice: "auto" };
    }
    return { creationDevice: null, sessionRequestDevice: null };
  }
  if (cpu.available && cpu.scratchSupported) {
    return { creationDevice: "cpu", sessionRequestDevice: "cpu" };
  }
  if (gpu.available && gpu.scratchSupported) {
    return { creationDevice: "gpu", sessionRequestDevice: "gpu" };
  }
  return { creationDevice: null, sessionRequestDevice: null };
}

function buildPrecisionSummary(
  backend: NewProblemBackend,
  precision: NewProblemPrecision,
  capabilities: PlatformCapabilitiesResource | null,
): NewProblemPrecisionSummary {
  const cpu = resolveDeviceSupportForPair(backend, "cpu", precision, capabilities);
  const gpu = resolveDeviceSupportForPair(backend, "gpu", precision, capabilities);
  const availableDevices = DEVICES.filter((device) =>
    device === "cpu" ? cpu.available : gpu.available,
  );
  const { creationDevice } = pickCreationDevice(cpu, gpu);
  const available = creationDevice !== null;
  const badge = !available
    ? "Unavailable"
    : availableDevices.length === 2
      ? "CPU & GPU"
      : availableDevices[0] === "gpu"
        ? "GPU only"
        : "CPU only";

  return {
    available,
    availableDevices,
    badge,
    precision,
    shortLabel: precision === "double" ? "Double (f64)" : "Single (f32)",
  };
}

export function resolveNewProblemExecution(
  backend: NewProblemBackend,
  precision: NewProblemPrecision,
  capabilities: PlatformCapabilitiesResource | null,
  preferredDevice?: NewProblemDevicePreference,
): NewProblemExecutionResolution {
  const cpuRaw = resolveDeviceSupportForPair(backend, "cpu", precision, capabilities);
  const gpuRaw = resolveDeviceSupportForPair(backend, "gpu", precision, capabilities);
  const { creationDevice, sessionRequestDevice } = pickCreationDevice(
    cpuRaw,
    gpuRaw,
    preferredDevice,
  );
  const canCreate = creationDevice !== null;

  const devices: readonly [NewProblemDeviceSupport, NewProblemDeviceSupport] = [
    { ...cpuRaw, selectedForCreation: creationDevice === "cpu" },
    { ...gpuRaw, selectedForCreation: creationDevice === "gpu" },
  ];

  const precisionSummaries: readonly [
    NewProblemPrecisionSummary,
    NewProblemPrecisionSummary,
  ] = [
    buildPrecisionSummary(backend, PRECISIONS[0], capabilities),
    buildPrecisionSummary(backend, PRECISIONS[1], capabilities),
  ];

  const precisionLabel =
    precision === "double" ? "Double precision" : "Single precision";
  const deviceLabel =
    sessionRequestDevice === "auto"
      ? creationDevice === "gpu"
        ? "Auto → GPU"
        : "Auto → CPU"
      : creationDevice === "cpu"
        ? "CPU"
        : creationDevice === "gpu"
          ? "GPU"
          : "Unavailable";

  let blockingTitle: string | null = null;
  let blockingDetail: string | null = null;
  if (!canCreate) {
    if (backend === "fem" && precision === "single") {
      blockingTitle = "Single precision (f32) is not available for FEM yet.";
      blockingDetail =
        "FEM solvers currently require Double precision (f64). Switch to Double (f64) or choose FDM with GPU.";
    } else if (preferredDevice === "gpu") {
      blockingTitle = `${backend.toUpperCase()} GPU solver is unavailable in this runtime.`;
      blockingDetail =
        `${gpuRaw.note} Fullmag never silently falls back to CPU when GPU is explicitly requested.`;
    } else if (backend === "fdm" && precision === "single") {
      blockingTitle = "Single precision (f32) requires an available GPU solver.";
      blockingDetail =
        `${gpuRaw.note} Switch to Double (f64) to run on CPU.`;
    } else {
      blockingTitle = `${backend.toUpperCase()} ${precisionLabel.toLowerCase()} is unavailable in this runtime.`;
      blockingDetail =
        "Choose an available discretization or precision to continue.";
    }
  }

  const previewExecutionNote = !canCreate
    ? (blockingDetail ?? "Choose an available solver precision to continue.")
    : sessionRequestDevice === "auto"
      ? creationDevice === "gpu"
        ? "Auto picks the best compatible CUDA GPU and keeps your intent explicit in provenance."
        : "Auto resolves to CPU on this host because no compatible GPU lane is active."
      : preferredDevice === "gpu"
        ? "Explicit GPU execution. Fullmag never silently falls back to CPU when GPU is requested."
        : creationDevice === "cpu" && precision === "double"
          ? "CPU and double precision are preparation defaults. Choose the device per run in Study > Execution."
          : creationDevice === "gpu" && precision === "single"
            ? "Single precision (f32) starts on GPU (FDM CUDA). CPU solvers require Double (f64)."
            : "Starts on GPU because the CPU solver is unavailable in this runtime. Choose the device per run in Study > Execution.";

  return {
    backend,
    blockingDetail,
    blockingTitle,
    canCreate,
    creationDevice,
    sessionRequestDevice,
    devices,
    headerProfileLabel: `Preparation preview · ${deviceLabel} · ${precisionLabel}`,
    precision,
    precisionLabel,
    precisionSummaries,
    previewExecutionLine: `${backend.toUpperCase()} · ${deviceLabel} · ${precisionLabel}`,
    previewExecutionNote,
    source: capabilities ? "runtime" : "fallback",
  };
}

export function resolveNewProblemBlockingReasons(
  input: NewProblemBlockingInput,
): readonly NewProblemBlockingReason[] {
  if (input.creationAccepted || input.pendingOrBrowsing) {
    return [];
  }

  const reasons: NewProblemBlockingReason[] = [];

  if (!input.execution.canCreate) {
    const doubleAvailable = input.execution.precisionSummaries[0].available;
    reasons.push({
      detail: input.execution.blockingDetail ?? undefined,
      id: "execution",
      message:
        input.execution.blockingTitle ??
        "The selected discretization and precision combination is unavailable.",
      quickAction:
        input.execution.precision === "single" && doubleAvailable
          ? { kind: "switch-double", label: "Switch to Double (f64)" }
          : undefined,
      severity: "error",
    });
  }

  if (input.gpuSelectionError) {
    reasons.push({
      id: "gpu-selection",
      message: input.gpuSelectionError,
      severity: "error",
    });
  }

  if (
    input.storageDefaultsStatus === "loading" &&
    !input.hasStorageBase &&
    !input.hasManualOutputParent
  ) {
    reasons.push({
      detail: "Wait for saved storage settings to load, or enter a Results directory manually.",
      id: "storage-loading",
      message: "Loading saved storage settings…",
      severity: "info",
    });
  }

  if (input.projectDocumentLoading) {
    reasons.push({
      id: "project-loading",
      message: "Waiting for the current project status to finish loading…",
      severity: "info",
    });
  }

  if (!input.name.trim()) {
    reasons.push({
      id: "name",
      message: "Enter a simulation name.",
      quickAction: {
        fieldId: "fm-new-problem-name",
        kind: "focus-field",
        label: "Edit name",
      },
      severity: "error",
    });
  }

  if (input.outputError) {
    if (input.storageDefaultsStatus === "error" && !input.outputParent.trim()) {
      reasons.push({
        detail: "Enter an absolute Results directory manually to continue with Zarr, or click Try again.",
        id: "output-parent",
        message: "Results directory is empty and saved storage defaults failed to load.",
        quickAction: { kind: "retry-storage", label: "Try again" },
        severity: "error",
      });
    } else if (
      !(
        input.storageDefaultsStatus === "loading" &&
        !input.hasStorageBase &&
        !input.hasManualOutputParent
      )
    ) {
      reasons.push({
        id: "output-parent",
        message: `Results directory: ${input.outputError}`,
        quickAction: {
          fieldId: "fm-new-problem-output",
          kind: "focus-field",
          label: "Edit directory",
        },
        severity: "error",
      });
    }
  }

  if (input.folderError) {
    reasons.push({
      id: "project-folder",
      message: `Project folder: ${input.folderError}`,
      quickAction: {
        fieldId: "fm-new-problem-folder",
        kind: "focus-field",
        label: "Edit folder",
      },
      severity: "error",
    });
  }

  const suppressDuplicateEmptyTempError =
    Boolean(input.outputError) &&
    !input.outputParent.trim() &&
    !(input.tempParentExplicit ?? "").trim();

  if (input.tempError && !suppressDuplicateEmptyTempError) {
    const waitingForInitialDefaults =
      input.storageDefaultsStatus === "loading" &&
      !input.hasStorageBase &&
      !input.hasManualOutputParent &&
      !(input.tempParentExplicit ?? "").trim();
    if (!waitingForInitialDefaults) {
      reasons.push({
        id: "temp-parent",
        message: `Temporary directory: ${input.tempError}`,
        quickAction: {
          fieldId: "fm-new-problem-temp",
          kind: "focus-field",
          label: "Edit directory",
        },
        severity: "error",
      });
    }
  }

  if (!input.formatAvailable) {
    reasons.push({
      detail: "Switch to Zarr to create this simulation.",
      id: "data-format",
      message: "The selected data format is unavailable in this runtime.",
      quickAction: { kind: "switch-zarr", label: "Switch to Zarr" },
      severity: "error",
    });
  }

  if (input.replaceIdentityUnavailable) {
    reasons.push({
      detail:
        "Wait for the active simulation identity to finish loading before replacing it, or switch to Open as new concurrent session.",
      id: "replace-identity-unavailable",
      message: "Waiting for the active simulation identity before replacing…",
      severity: "info",
    });
  } else if (input.mustConfirmReplacement && !input.replaceConfirmed) {
    reasons.push({
      detail:
        "Use the “Replace the active simulation and its unsaved project changes” checkbox before creating a new simulation.",
      id: "replace-confirmation",
      message: "Confirm replacing the active simulation to continue.",
      quickAction: {
        fieldId: "fm-new-problem-replace",
        kind: "focus-field",
        label: "Go to replacement confirmation",
      },
      severity: "warning",
    });
  }

  return reasons;
}
