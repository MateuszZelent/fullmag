"use client";

import { SlidersHorizontal, X } from "lucide-react";
import { useCallback, useState } from "react";

import {
  ANALYZE_MODULE_REGISTRY,
  useAnalyzeWorkspaceSelector,
  type AnalysisTargetScope,
  type AnalyzeWorkspaceStore,
  type CreateDraftInstanceIntentInput,
} from "@/kernel/analysis";
import { SignalRecordingField } from "@/shared/analysis/SignalRecordingField";
import { resetRecordingParams, resolveSignalRecording } from "@/shared/domain/analysis/signalRecording";
import { AnalysisTargetScopeSection } from "@/shared/analysis/AnalysisTargetScopeSection";
import { SignalSettingsFields } from "@/shared/analysis/SignalSettingsFields";
import {
  isSignalAnalysis, signalOperation, signalSettingsProblem, type SignalParams,
} from "@/shared/domain/analysis/signalSettings";
import { createDefaultTargetScopeFromCatalog } from "@/shared/domain/analysis/targetScopeModel";
import { Button } from "@/shared/ui/Button";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/shared/ui/Dialog";

interface SetupRequest {
  readonly input: CreateDraftInstanceIntentInput;
  readonly revision: string | null;
  readonly generation: number;
  readonly submit: (configured: CreateDraftInstanceIntentInput) => void;
}

/** Keep an unconfirmed configuration local to the launching surface, outside the persisted tree. */
export function useSignalSetup(workspace: AnalyzeWorkspaceStore) {
  const [request, setRequest] = useState<SetupRequest | null>(null);
  const configure = useCallback((input: CreateDraftInstanceIntentInput, submit: SetupRequest["submit"]) => {
    if (!isSignalAnalysis(input.moduleId)) {
      submit(input);
      return;
    }
    const revision = input.source ? workspace.get().sourceRevisions[input.source.id] ?? null : null;
    setRequest({ input, revision, generation: workspace.getResetGeneration(), submit });
  }, [workspace]);
  const dialog = request ? (
    <SignalSetupDialog request={request} workspace={workspace} close={() => setRequest(null)} />
  ) : null;
  return { configure, dialog };
}

function SignalSetupDialog({ request, workspace, close }: {
  readonly request: SetupRequest;
  readonly workspace: AnalyzeWorkspaceStore;
  readonly close: () => void;
}) {
  const { input } = request;
  const definition = ANALYZE_MODULE_REGISTRY.getDefinition(input.moduleId);
  const record = useAnalyzeWorkspaceSelector(
    state => input.source ? state.sourceInspections[input.source.id] : undefined, { store: workspace },
  );
  const [bindings, setBindings] = useState(input.inputBindings);
  const [params, setParams] = useState<SignalParams>(() => ({
    ...definition?.defaultDraftParams, ...input.draftParams,
  }));
  const recording = resolveSignalRecording(input.source, record, params, bindings);
  const inspection = recording.inspection;
  const meta = inspection?.trajectoryInspect;
  const catalog = inspection?.targetCatalog ?? meta?.target_catalog;
  const [target, setTarget] = useState<AnalysisTargetScope>(() =>
    input.targetScope ?? createDefaultTargetScopeFromCatalog(catalog));
  const [sourceError, setSourceError] = useState<string | null>(null);
  const issue = sourceError ?? recording.problem ?? signalSettingsProblem(input.moduleId, params, target, inspection);
  const fields = {
    moduleId: input.moduleId, params, target, inspection,
    onPatch: (changes: SignalParams) => setParams(current => ({ ...current, ...changes })),
  };
  const accept = () => {
    if (issue) return;
    const revision = input.source ? workspace.get().sourceRevisions[input.source.id] ?? null : null;
    if (workspace.getResetGeneration() !== request.generation || revision !== request.revision) {
      setSourceError("The source changed. Close settings and select the new recording.");
      return;
    }
    request.submit({
      ...input, inputBindings: bindings, draftParams: { ...params, arrayName: recording.arrayName }, targetScope: target,
    });
    close();
  };
  return (
    <Dialog open onOpenChange={open => { if (!open) close(); }}>
      <DialogContent
        data-signal-setup={input.moduleId}
        style={{ width: "min(890px, calc(100vw - 32px))", maxHeight: "min(860px, calc(100dvh - 32px))" }}
      >
        <DialogHeader>
          <div className="flex items-center justify-between gap-2">
            <DialogTitle className="flex items-center gap-2">
              <SlidersHorizontal aria-hidden="true" size={17} />
              {definition?.title ?? "Analysis"} settings
            </DialogTitle>
            <Button aria-label="Close settings" size="sm" type="button" variant="ghost" onClick={close}>
              <X aria-hidden="true" size={15} />
            </Button>
          </div>
          <DialogDescription className="truncate">
            {input.source?.label ?? "Choose a source in the Inspector before computing."}
          </DialogDescription>
        </DialogHeader>
        <div className="fm-dialog__body grid min-h-0 items-start gap-5 overflow-y-auto p-5 md:grid-cols-2">
          <div className="grid min-w-0 gap-2">
            <SignalRecordingField workspace={workspace} selection={recording} bindings={bindings}
              onChange={change => {
                if (change.inputBindings) setBindings(change.inputBindings);
                setParams(current => resetRecordingParams(current, change.arrayName, Boolean(change.inputBindings)));
                setTarget({ kind: "all_recorded_samples" });
              }} />
            <SignalSettingsFields {...fields} part="transform" />
            <h4 className="text-xs font-semibold">Spatial selection</h4>
            {meta ? <p className="text-xs tabular-nums text-fm-muted">
              {meta.grid_shape?.join(" × ")}{meta.total_frames ? ` · ${meta.total_frames} frames` : ""}
              {meta.dt_s > 0 ? ` · Δt ${Number((meta.dt_s * 1e12).toPrecision(6))} ps` : ""}
            </p> : null}
            <AnalysisTargetScopeSection
              axisOrder={meta?.axis_order ?? (inspection?.isFemNodalTrajectory ? "fem_nodal" : undefined)}
              catalog={catalog} gridShape={meta?.grid_shape}
              operation={signalOperation(input.moduleId, params)}
              onChange={setTarget} value={target}
            />
            <p className="text-xs leading-relaxed text-fm-muted">
              Index ranges crop the recorded grid. Physical bounds mask samples in the original coordinates.
            </p>
          </div>
          <SignalSettingsFields {...fields} part="filters" />
        </div>
        <DialogFooter className="flex-wrap">
          <p className="mr-auto min-w-0 flex-1 text-xs text-fm-muted" role={issue ? "alert" : "status"}>
            {issue ?? "Create a draft, then use Compute in the Inspector."}
          </p>
          <Button type="button" variant="ghost" onClick={close}>Cancel</Button>
          <Button type="button" variant="primary" disabled={Boolean(issue)} onClick={accept}>
            Create analysis
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
