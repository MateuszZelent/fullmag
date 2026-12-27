"use client";

import { Cpu, Lock, Play, RefreshCw, Unlock } from "lucide-react";
import { useCallback, useState } from "react";

import {
  PLATFORM_GPUS_PATH,
  SESSION_GPU_RESERVATION_PATH,
} from "@/kernel/api/apiPaths";
import { useKernel } from "@/kernel/KernelContext";
import {
  usePlatformGpuInventoryResource,
  useSessionGpuReservationResource,
} from "@/kernel/resources/runtimeExplorerResources";
import { useComputeForeground } from "@/kernel/resources/useComputeSampling";
import { sessionRequestScopeKey } from "@/kernel/resources/sessionResourceIdentity";
import {
  SESSION_STATUS_RESOURCE_KEY,
  useSessionResourceIdentity,
  useSessionStatusSelector,
} from "@/kernel/resources/useSessionStatus";
import { Button } from "@/shared/ui/Button";
import { Popover, PopoverContent, PopoverTrigger } from "@/shared/ui/Popover";

import {
  DEFAULT_GPU_SELECTION_DRAFT,
  formatGpuShortName,
  gpuSelectionDraftToWire,
  parseMinVramGiB,
  summarizeGpuSelection,
  validateGpuSelectionDraft,
  type GpuSelectionDraft,
} from "./gpuSelectionModel";
import { GpuTargetPicker } from "./GpuTargetPicker";

function createClientIntentId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `ui-gpu-compute-${crypto.randomUUID()}`;
  }
  return `ui-gpu-compute-${Date.now()}-${Math.random().toString(16).slice(2, 10)}`;
}

export function ComputeGpuPopover() {
  const kernel = useKernel();
  const sessionIdentity = useSessionResourceIdentity();
  const sessionScopeKey = sessionRequestScopeKey(sessionIdentity);
  const statusReservation = useSessionStatusSelector(
    (state) => state.data?.gpu_reservation ?? null,
    { enabled: sessionIdentity !== null },
  );
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<GpuSelectionDraft>(DEFAULT_GPU_SELECTION_DRAFT);
  const [busyAction, setBusyAction] = useState<"compute" | "reserve" | "release" | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const foreground = useComputeForeground();
  const inventory = usePlatformGpuInventoryResource({
    enabled: open || Boolean(statusReservation?.gpu_uuid),
    pollIntervalMs: open && foreground ? 4_000 : 0,
  });
  const sessionReservation = useSessionGpuReservationResource({
    enabled: open && sessionIdentity !== null,
  });

  const activeReservation = sessionReservation.data?.reservation ?? null;
  const reservedGpuName =
    activeReservation?.gpu_name ?? statusReservation?.gpu_name ?? null;
  const reservedGpuUuid =
    activeReservation?.gpu_uuid ?? statusReservation?.gpu_uuid ?? null;
  const isReserved = Boolean(reservedGpuUuid);

  const handleOpenChange = useCallback((nextOpen: boolean) => {
    setOpen(nextOpen);
    if (!nextOpen) {
      setActionError(null);
    }
  }, []);

  const invalidateReservationViews = useCallback(() => {
    const revision = `gpu-res:${Date.now()}`;
    kernel.resources.invalidate(PLATFORM_GPUS_PATH, revision);
    kernel.resources.invalidate(SESSION_STATUS_RESOURCE_KEY, revision);
    kernel.resources.invalidate(SESSION_GPU_RESERVATION_PATH, revision);
  }, [kernel.resources]);

  const validationError = validateGpuSelectionDraft(
    draft,
    inventory.data,
    sessionIdentity?.sessionId ?? null,
  );

  const handleReserve = async () => {
    if (busyAction || validationError) return;
    setBusyAction("reserve");
    setActionError(null);
    try {
      const vram = parseMinVramGiB(draft.minVramGiB);
      await kernel.api.sessions.current.reserveGpu(
        {
          selector: draft.selector,
          device_uuids: draft.selector === "any_compatible" ? [] : [...draft.deviceUuids],
          selection_policy: draft.selectionPolicy,
          min_vram_bytes: vram.bytes ?? null,
        },
        { sessionScopeKey: sessionScopeKey ?? undefined },
      );
      invalidateReservationViews();
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : "Unable to reserve GPU for this session.",
      );
    } finally {
      setBusyAction(null);
    }
  };

  const handleRelease = async () => {
    if (busyAction) return;
    setBusyAction("release");
    setActionError(null);
    try {
      await kernel.api.sessions.current.releaseGpu({
        sessionScopeKey: sessionScopeKey ?? undefined,
      });
      invalidateReservationViews();
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : "Unable to release session GPU reservation.",
      );
    } finally {
      setBusyAction(null);
    }
  };

  const handleComputeOnGpu = async () => {
    if (busyAction || validationError) return;
    setBusyAction("compute");
    setActionError(null);
    try {
      const wire = gpuSelectionDraftToWire(draft);
      await kernel.api.commands.submit(
        {
          kind: "solve",
          client_intent_id: createClientIntentId(),
          gpu_override: {
            selector: wire.selector,
            device_uuids: wire.device_uuids,
            selection_policy: wire.selection_policy,
            allocation_mode: isReserved ? "session_reserved" : wire.allocation_mode,
            vram_per_device_bytes: wire.vram_per_device_bytes ?? null,
          },
        },
        { sessionScopeKey: sessionScopeKey ?? undefined },
      );
      invalidateReservationViews();
      setOpen(false);
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : "Unable to submit GPU compute command.",
      );
    } finally {
      setBusyAction(null);
    }
  };

  const triggerLabel = isReserved
    ? `${formatGpuShortName(reservedGpuName ?? "GPU")} · Reserved`
    : `GPU: ${summarizeGpuSelection(draft, inventory.data)}`;

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className="fm-compute-gpu-trigger"
          data-reserved={isReserved ? "true" : undefined}
          data-testid="compute-gpu-popover-trigger"
          aria-label={
            isReserved
              ? `GPU target: ${reservedGpuName ?? "Reserved GPU"} reserved for session`
              : `GPU target: ${triggerLabel}`
          }
          title={
            isReserved && reservedGpuUuid
              ? `Reserved for this session: ${reservedGpuName ?? reservedGpuUuid} (${reservedGpuUuid})`
              : "Choose or reserve a CUDA GPU for Compute"
          }
        >
          {isReserved ? (
            <Lock size={12} aria-hidden="true" />
          ) : (
            <Cpu size={12} aria-hidden="true" />
          )}
          <span>{triggerLabel}</span>
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        sideOffset={8}
        className="fm-compute-gpu-popover"
        aria-label="Compute GPU target and session reservation"
      >
        <div className="fm-compute-gpu-popover__title">
          <span>Compute GPU</span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={inventory.status === "loading"}
            aria-label="Refresh GPU telemetry"
            onClick={() => inventory.refetch()}
          >
            <RefreshCw size={12} aria-hidden="true" />
            Refresh
          </Button>
        </div>

        <GpuTargetPicker
          compact
          showMinVram={false}
          legend="Target GPU for Compute"
          value={draft}
          onChange={setDraft}
          inventory={inventory.data}
          loading={inventory.status === "loading"}
          disabled={busyAction !== null}
          currentSessionId={sessionIdentity?.sessionId ?? null}
        />

        {actionError ? (
          <div className="fm-gpu-picker__error" role="alert">
            <span>{actionError}</span>
          </div>
        ) : null}

        <div className="fm-compute-gpu-popover__actions">
          {isReserved ? (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={busyAction !== null}
              onClick={() => void handleRelease()}
            >
              <Unlock size={12} aria-hidden="true" />
              {busyAction === "release" ? "Releasing…" : "Release GPU"}
            </Button>
          ) : (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              disabled={
                busyAction !== null ||
                Boolean(validationError) ||
                (inventory.data?.devices.length ?? 0) === 0
              }
              onClick={() => void handleReserve()}
            >
              <Lock size={12} aria-hidden="true" />
              {busyAction === "reserve" ? "Reserving…" : "Reserve for Session"}
            </Button>
          )}
          <Button
            type="button"
            size="sm"
            variant="primary"
            disabled={
              busyAction !== null ||
              Boolean(validationError) ||
              (inventory.data?.devices.length ?? 0) === 0
            }
            onClick={() => void handleComputeOnGpu()}
          >
            <Play size={12} aria-hidden="true" />
            {busyAction === "compute" ? "Submitting…" : "Compute on GPU"}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  );
}
