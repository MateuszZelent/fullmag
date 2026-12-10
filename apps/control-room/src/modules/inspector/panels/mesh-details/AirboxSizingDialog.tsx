"use client";

import { Calculator, LoaderCircle } from "lucide-react";
import { useRef, useState } from "react";
import type { MeshAirboxEstimateResource } from "@/kernel/api/apiTypes";
import { useAirboxEstimate } from "@/kernel/resources/useAirboxEstimate";
import { Button } from "@/shared/ui/Button";
import { Checkbox } from "@/shared/ui/Checkbox";
import {
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
} from "@/shared/ui/Dialog";
import { formatLengthSmart } from "../airbox/airboxSpecShared";
import {
  extentFromBounds, sameUniverseExtent, type UniverseExtent,
} from "./automaticMeshPreparationSettings";

type Proposal = NonNullable<MeshAirboxEstimateResource["mesh_proposal"]>;

interface AirboxSizingDialogProps {
  mode: "size" | "mesh";
  sessionScopeKey: string | undefined;
  revision: number | null;
  current: UniverseExtent | null;
  previous?: UniverseExtent | null;
  disabled?: boolean;
  saving?: boolean;
  error?: string | null;
  onApply: (extent: UniverseExtent) => boolean | Promise<boolean>;
  onUseDimensions?: (extent: UniverseExtent) => boolean;
}

function ExtentRow({ title, values, proposed }: {
  title: string;
  values: number[];
  proposed?: boolean;
}) {
  return (
    <tr className={proposed ? "bg-fm-accent/10 font-medium text-fm-accent" : "text-fm-muted"}>
      <th scope="row" className="px-2 py-1.5 text-left font-medium">{title}</th>
      {values.map((value, axis) => (
        <td className="px-2 py-1.5 text-right tabular-nums" key={["x", "y", "z"][axis]}>
          {formatLengthSmart(value)}
        </td>
      ))}
    </tr>
  );
}

function ExtentComparison({ current, previous, proposed }: {
  current: UniverseExtent | null;
  previous?: UniverseExtent | null;
  proposed: UniverseExtent;
}) {
  const reference = current ?? previous;
  const source = current ? "Current" : "Previous mesh";
  return (
    <div>
      <table className="w-full text-fm-sm" aria-label="Universe dimensions and center">
        <thead>
          <tr className="text-right text-fm-muted">
            <th scope="col" className="px-2 pb-1 text-left font-semibold">Universe</th>
            {["X", "Y", "Z"].map(axis => <th scope="col" className="px-2 pb-1" key={axis}>{axis}</th>)}
          </tr>
        </thead>
        <tbody>
          {reference && <ExtentRow title={source + " size"} values={reference.size} />}
          <ExtentRow title="Proposed size" values={proposed.size} proposed />
          {reference && <ExtentRow title={source + " center"} values={reference.center} />}
          <ExtentRow title="Proposed center" values={proposed.center} proposed />
        </tbody>
      </table>
      {!current && <p className="mt-2 text-fm-help text-fm-muted">The current Universe has no fixed dimensions.</p>}
    </div>
  );
}

function MeshTargets({ proposal }: { proposal: Proposal }) {
  const bodies = proposal.body_targets;
  return (
    <section className="grid gap-2 border-t border-fm-subtle pt-3" aria-label="Proposed mesh settings">
      <h3 className="m-0 text-fm-sm font-semibold">Proposed mesh settings</h3>
      <dl className="grid grid-cols-[1fr_auto] gap-x-3 gap-y-1 text-fm-sm tabular-nums">
        <dt className="text-fm-muted">Far-field max size</dt>
        <dd className="text-right">{formatLengthSmart(proposal.far_element_size_m)}</dd>
        <dt className="text-fm-muted">Smallest local air target</dt>
        <dd className="text-right">{formatLengthSmart(proposal.minimum_local_size_m)}</dd>
        <dt className="text-fm-muted">Growth factors to test</dt>
        <dd className="text-right">{proposal.growth_rates.map(rate => rate.toFixed(2)).join(" · ")}</dd>
        <dt className="text-fm-muted">Curvature factor</dt>
        <dd className="text-right">{proposal.curvature_factor}</dd>
        {proposal.minimum_gap_m != null && <>
          <dt className="text-fm-muted">Smallest sampled gap</dt>
          <dd className="text-right">{formatLengthSmart(proposal.minimum_gap_m)} · {proposal.gap_cells} cells</dd>
        </>}
        <dt className="text-fm-muted">Local air refinements</dt>
        <dd className="text-right">{proposal.gap_refinements} gap · {proposal.field_refinements} field</dd>
      </dl>
      {bodies.length > 0 && (
        <table className="w-full text-fm-sm" aria-label="Magnetic layer targets">
          <thead>
            <tr className="text-right text-fm-muted">
              <th scope="col" className="text-left">Body</th>
              <th scope="col">Max size</th>
              <th scope="col">Local min</th>
              <th scope="col">Regions</th>
            </tr>
          </thead>
          <tbody>
            {bodies.map(body => (
              <tr className="text-right tabular-nums" key={body.object_id}>
                <th scope="row" className="max-w-40 break-words py-1 text-left font-medium">{body.object_id}</th>
                <td>{formatLengthSmart(body.maximum_element_size_m)}</td>
                <td>{formatLengthSmart(body.minimum_local_size_m)}</td>
                <td>{body.refinement_count}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <p className="m-0 text-fm-help text-fm-muted">
        {proposal.pilot_tetrahedra.toLocaleString("en-US")} pilot tetrahedra · {proposal.field_probes} field probes
        {bodies.length > 0 && <> · {proposal.layer_cells} cells per layer</>}.
        {" "}FEM preparation tests the growth factors and verifies local resolution.
      </p>
    </section>
  );
}

function PilotResults({ state, mesh, current, previous, extent, valid }: {
  state: ReturnType<typeof useAirboxEstimate>["state"];
  mesh: boolean;
  current: UniverseExtent | null;
  previous?: UniverseExtent | null;
  extent: UniverseExtent | null;
  valid: boolean;
}) {
  const result = state?.status === "ready" ? state.result : null;
  const pending = state?.status === "pending";
  return (
    <>
      <div role="status" aria-atomic="true" className={pending ? "flex items-center gap-2 py-4 text-fm-sm" : "sr-only"}>
        {pending && <>
          <LoaderCircle className="size-4 motion-safe:animate-spin" aria-hidden="true" />
          {mesh ? "Sampling the field, gaps and layer thickness…" : "Estimating the boundary field…"}
        </>}
        {valid && extent && <>
          Size {extent.size.map(formatLengthSmart).join(" × ")}. Center {extent.center.map(formatLengthSmart).join(", ")}.
        </>}
      </div>
      {state?.status === "error" && <p role="alert">{state.message}</p>}
      {result && extent && <>
        <ExtentComparison current={current} previous={previous} proposed={extent} />
        {result.maximum_ratio != null && (
          <div className="grid gap-1 text-fm-sm">
            <div className="flex justify-between gap-2">
              <span>Estimated boundary error</span>
              <strong className="tabular-nums">{Number((result.maximum_ratio * 100).toFixed(2))}% of tolerance</strong>
            </div>
            <progress
              aria-label="Boundary tolerance used"
              className="h-1.5 w-full accent-fm-accent"
              max={1}
              value={Math.min(1, Math.max(0, result.maximum_ratio))}
            />
          </div>
        )}
        {result.mesh_proposal && <MeshTargets proposal={result.mesh_proposal} />}
      </>}
      {result && !valid && (
        <p role="alert">No valid box met the boundary tolerance. Review the model and padding.</p>
      )}
    </>
  );
}

function proposalForReview(state: ReturnType<typeof useAirboxEstimate>["state"], current: UniverseExtent | null) {
  if (state?.status !== "ready") return { extent: null, valid: false, needsApproval: false };
  const { bounds_min_m, bounds_max_m, converged, maximum_ratio } = state.result;
  const extent = extentFromBounds([bounds_min_m, bounds_max_m]);
  const valid = Boolean(converged && extent && maximum_ratio != null && maximum_ratio >= 0 && maximum_ratio <= 1);
  const needsApproval = valid && extent !== null && !sameUniverseExtent(current, extent);
  return { extent, valid, needsApproval };
}

export function AirboxSizingDialog({
  mode, sessionScopeKey, revision, current, previous, disabled, saving, error, onApply, onUseDimensions,
}: AirboxSizingDialogProps) {
  const mesh = mode === "mesh";
  const { state, request, dismiss } = useAirboxEstimate(sessionScopeKey, revision, mesh);
  const [accepted, setAccepted] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const { extent, valid, needsApproval } = proposalForReview(state, current);
  const locked = disabled || saving;
  const blocked = locked || !valid || (needsApproval && !accepted);

  function open() {
    setAccepted(false);
    void request();
  }

  async function apply(action: AirboxSizingDialogProps["onApply"]) {
    if (!extent || blocked) return;
    if (await action(extent)) dismiss();
  }

  return (
    <>
      <Button
        ref={opener}
        type="button"
        size="sm"
        aria-haspopup="dialog"
        onClick={open}
        disabled={locked || state !== null || !sessionScopeKey || revision === null}
      >
        <Calculator data-icon="inline-start" aria-hidden="true" />
        {mesh ? "Preview automatic mesh" : "Estimate airbox size"}
      </Button>
      <Dialog open={state !== null} onOpenChange={next => { if (!next && !saving) dismiss(); }}>
        <DialogContent onCloseAutoFocus={event => { event.preventDefault(); opener.current?.focus(); }}>
          <DialogHeader>
            <DialogTitle>{mesh ? "Airbox & FEM mesh" : "Airbox size estimate"}</DialogTitle>
            <DialogDescription>
              {mesh
                ? "Review the Universe bounds and initial mesh targets before applying automatic sizing."
                : "Copy the proposed dimensions into the editable draft. Mesh settings stay as configured."}
            </DialogDescription>
          </DialogHeader>
          <div className="fm-dialog__body">
            <PilotResults
              state={state} mesh={mesh} current={current} previous={previous} extent={extent} valid={valid}
            />
            {needsApproval && (
              <label className="flex cursor-pointer items-start gap-2 border-t border-fm-subtle pt-3 text-fm-sm">
                <Checkbox checked={accepted} disabled={saving}
                  onChange={event => setAccepted(event.currentTarget.checked)} />
                I accept the proposed Universe size and center.
              </label>
            )}
            {error && <p role="alert">{error}</p>}
          </div>
          <DialogFooter>
            <Button type="button" variant="ghost" disabled={saving} onClick={dismiss}>Cancel</Button>
            {state?.status === "error" && <Button type="button" onClick={open}>Retry</Button>}
            {valid && onUseDimensions && (
              <Button type="button" disabled={blocked} onClick={() => void apply(onUseDimensions)}>
                Use dimensions
              </Button>
            )}
            {valid && (
              <Button type="button" variant="primary" disabled={blocked} onClick={() => void apply(onApply)}>
                {mesh ? "Apply automatic sizing" : "Use dimensions"}
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
