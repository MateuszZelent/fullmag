"use client";

import { Activity, Copy, Play, ScanLine } from "lucide-react";
import { useCallback, useContext, useMemo, useState, type JSX } from "react";

import type {
  MfmLiftScanRequest,
  MfmLiftScanResource,
} from "@/kernel/api/apiTypes";
import { KernelContext } from "@/kernel/KernelContext";
import { useSceneResource } from "@/kernel/resources/geometryLifecycleResources";
import { ScientificEChart } from "@/shared/charts/ScientificEChart";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import { Input } from "@/shared/ui/Input";

import {
  buildMfmLiftScanRequest,
  buildMfmPythonReproductionSnippet,
  buildMfmSignalChartOption,
  buildMfmTerrainChartOption,
  createDefaultMfmLiftScanDraft,
  MFM_DISPLAY_QUANTITIES,
  validateMfmLiftScanDraft,
  type MfmDisplayQuantity,
  type MfmLiftScanDraft,
  type MfmScanMode,
} from "../mfmLiftScanModel";

export interface MfmLiftScanPanelProps {
  readonly initialResult?: MfmLiftScanResource | null;
  readonly onEvaluate?: (request: MfmLiftScanRequest) => Promise<MfmLiftScanResource>;
}

export function MfmLiftScanPanel({
  initialResult = null,
  onEvaluate,
}: MfmLiftScanPanelProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const scene = useSceneResource();
  const [draft, setDraft] = useState<MfmLiftScanDraft>(() =>
    createDefaultMfmLiftScanDraft(),
  );
  const [result, setResult] = useState<MfmLiftScanResource | null>(initialResult);
  const [busy, setBusy] = useState(false);
  const [requestError, setRequestError] = useState<string | null>(null);
  const [copyMessage, setCopyMessage] = useState<string | null>(null);

  const validationError = useMemo(
    () => validateMfmLiftScanDraft(draft),
    [draft],
  );

  const objectOptions = useMemo(
    () =>
      (scene.data?.objects ?? []).map((obj) => ({
        id: obj.id,
        label: obj.name?.trim() || obj.id,
      })),
    [scene.data?.objects],
  );

  const patchDraft = useCallback((patch: Partial<MfmLiftScanDraft>) => {
    setDraft((prev) => ({ ...prev, ...patch }));
  }, []);

  const handleCompute = useCallback(async () => {
    const err = validateMfmLiftScanDraft(draft);
    if (err) {
      setRequestError(err);
      return;
    }
    const evaluator =
      onEvaluate ??
      (kernel?.api?.analysis?.extensions?.mfmLiftScan
        ? (req: MfmLiftScanRequest) =>
            kernel.api.analysis.extensions.mfmLiftScan(req)
        : null);
    if (!evaluator) {
      setRequestError("Control Room API client is unavailable in this context.");
      return;
    }
    setBusy(true);
    setRequestError(null);
    try {
      const req = buildMfmLiftScanRequest(draft);
      const next = await evaluator(req);
      setResult(next);
    } catch (cause) {
      setRequestError(
        cause instanceof Error
          ? cause.message
          : "MFM dual-pass lift scan request failed.",
      );
    } finally {
      setBusy(false);
    }
  }, [draft, kernel, onEvaluate]);

  const handleCopyPython = useCallback(async () => {
    const snippet = buildMfmPythonReproductionSnippet(draft);
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(snippet);
      }
      setCopyMessage("Copied fm.analysis.compute_mfm_lift_scan(...) snippet.");
    } catch {
      setCopyMessage("Prepared Python snippet.");
    }
  }, [draft]);

  const signalOptionBuilder = useMemo(
    () =>
      result && result.status === "ready"
        ? (palette: Parameters<typeof buildMfmSignalChartOption>[2]) =>
            buildMfmSignalChartOption(result, draft.selectedQuantity, palette)
        : null,
    [draft.selectedQuantity, result],
  );

  const terrainOptionBuilder = useMemo(
    () =>
      result && result.status === "ready"
        ? (palette: Parameters<typeof buildMfmTerrainChartOption>[1]) =>
            buildMfmTerrainChartOption(result, palette)
        : null,
    [result],
  );

  const parseNum = (raw: string, fallback: number): number => {
    const n = Number(raw);
    return Number.isFinite(n) ? n : fallback;
  };

  return (
    <section
      className="flex min-w-0 flex-col gap-fm-3 rounded-fm-section border border-fm-border bg-fm-panel p-fm-4 shadow-none"
      data-slot="mfm-lift-scan-panel"
    >
      <div className="flex flex-wrap items-center justify-between gap-fm-2">
        <div className="flex min-w-0 items-center gap-fm-2">
          <ScanLine
            aria-hidden="true"
            className="shrink-0 text-fm-analyze-accent-text"
            size={16}
          />
          <div className="min-w-0">
            <h3 className="truncate text-fm-sm font-semibold text-fm-primary">
              Dual-Pass Terrain-Following MFM Lift Scan
            </h3>
            <p className="truncate text-fm-2xs text-fm-muted">
              Δφ = −(Q_c / k_c) ∂F_z/∂z along r_scan(x, y) = (x, y, z_top(x, y) + lift_m)
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-fm-2">
          {result ? (
            <Badge
              variant={result.status === "ready" ? "accent" : "secondary"}
            >
              {result.status === "ready"
                ? `${result.source_kind} · ${result.active_source_count} sources`
                : result.status.replace(/_/g, " ")}
            </Badge>
          ) : null}
          <Button
            size="sm"
            type="button"
            variant="secondary"
            onClick={() => void handleCopyPython()}
          >
            <Copy aria-hidden="true" size={12} />
            <span>Copy Python</span>
          </Button>
          <Button
            disabled={busy || Boolean(validationError)}
            size="sm"
            type="button"
            variant="primary"
            onClick={() => void handleCompute()}
          >
            <Play aria-hidden="true" size={12} />
            <span>{busy ? "Computing…" : "Compute MFM Scan"}</span>
          </Button>
        </div>
      </div>

      {/* Parameter Strip */}
      <div className="grid grid-cols-2 gap-fm-2 sm:grid-cols-3 lg:grid-cols-6">
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>Lift height (nm)</span>
          <Input
            aria-label="MFM lift height (nm)"
            step="1"
            type="number"
            value={String(draft.liftNm)}
            onChange={(e) =>
              patchDraft({ liftNm: Number(e.target.value) })
            }
          />
        </label>
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>Tip m_z (A·m²)</span>
          <Input
            aria-label="Tip dipole moment mz (A·m²)"
            type="text"
            value={String(draft.tipMomentZAm2)}
            onChange={(e) =>
              patchDraft({
                tipMomentZAm2: parseNum(e.target.value, draft.tipMomentZAm2),
              })
            }
          />
        </label>
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>Monopole q_tip (A·m)</span>
          <Input
            aria-label="Tip monopole charge (A·m)"
            type="text"
            value={String(draft.tipMonopoleAm)}
            onChange={(e) =>
              patchDraft({
                tipMonopoleAm: parseNum(e.target.value, draft.tipMonopoleAm),
              })
            }
          />
        </label>
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>Cantilever Q_c / k_c (m/N)</span>
          <Input
            aria-label="Cantilever Q/k (m/N)"
            type="text"
            value={String(draft.cantileverQOverK)}
            onChange={(e) =>
              patchDraft({
                cantileverQOverK: parseNum(e.target.value, draft.cantileverQOverK),
              })
            }
          />
        </label>
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>Scan geometry</span>
          <select
            aria-label="MFM scan mode"
            className="h-8 rounded-fm-field border border-fm-border bg-fm-field px-2 text-fm-xs text-fm-primary"
            value={draft.scanMode}
            onChange={(e) =>
              patchDraft({ scanMode: e.target.value as MfmScanMode })
            }
          >
            <option value="1d_profile">1D Cross-Section</option>
            <option value="2d_map">2D Raster Map</option>
          </select>
        </label>
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>Target object</span>
          <select
            aria-label="MFM target object"
            className="h-8 rounded-fm-field border border-fm-border bg-fm-field px-2 text-fm-xs text-fm-primary"
            value={draft.objectId}
            onChange={(e) => patchDraft({ objectId: e.target.value })}
          >
            <option value="">All magnetic bodies</option>
            {objectOptions.map((opt) => (
              <option key={opt.id} value={opt.id}>
                {opt.label}
              </option>
            ))}
          </select>
        </label>
      </div>

      {/* Resolution & PBC Row */}
      <div className="grid grid-cols-2 gap-fm-2 sm:grid-cols-4">
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>Samples nx (2–128)</span>
          <Input
            aria-label="MFM scan samples nx"
            max={128}
            min={2}
            type="number"
            value={String(draft.nx)}
            onChange={(e) =>
              patchDraft({ nx: Math.trunc(Number(e.target.value)) })
            }
          />
        </label>
        {draft.scanMode === "2d_map" ? (
          <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
            <span>Samples ny (2–128)</span>
            <Input
              aria-label="MFM scan samples ny"
              max={128}
              min={2}
              type="number"
              value={String(draft.ny)}
              onChange={(e) =>
                patchDraft({ ny: Math.trunc(Number(e.target.value)) })
              }
            />
          </label>
        ) : null}
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>PBC images X</span>
          <Input
            aria-label="MFM PBC images X"
            max={16}
            min={0}
            type="number"
            value={String(draft.pbcImagesX)}
            onChange={(e) =>
              patchDraft({ pbcImagesX: Math.trunc(Number(e.target.value)) })
            }
          />
        </label>
        <label className="flex flex-col gap-1 text-fm-2xs text-fm-secondary">
          <span>PBC images Y</span>
          <Input
            aria-label="MFM PBC images Y"
            max={16}
            min={0}
            type="number"
            value={String(draft.pbcImagesY)}
            onChange={(e) =>
              patchDraft({ pbcImagesY: Math.trunc(Number(e.target.value)) })
            }
          />
        </label>
      </div>

      {validationError ? (
        <div
          className="rounded-fm-field border border-[var(--fm-danger)] bg-fm-field px-fm-3 py-fm-2 text-fm-xs text-[var(--fm-danger)]"
          role="alert"
        >
          {validationError}
        </div>
      ) : null}

      {requestError ? (
        <div
          className="rounded-fm-field border border-[var(--fm-danger)] bg-fm-field px-fm-3 py-fm-2 text-fm-xs text-[var(--fm-danger)]"
          role="alert"
        >
          {requestError}
        </div>
      ) : null}

      {copyMessage ? (
        <div className="text-fm-2xs text-fm-muted" role="status">
          {copyMessage}
        </div>
      ) : null}

      {/* Result Summary & Scientific Charts */}
      {result && result.status === "ready" && signalOptionBuilder && terrainOptionBuilder ? (
        <div className="flex flex-col gap-fm-3" data-slot="mfm-lift-scan-results">
          <div className="grid grid-cols-2 gap-fm-2 sm:grid-cols-4">
            <div className="rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
              <div className="text-fm-2xs text-fm-muted">Peak-to-peak contrast</div>
              <div className="font-fm-mono text-fm-sm font-semibold text-fm-primary">
                {result.phase_peak_to_peak_deg.toPrecision(4)} deg
              </div>
              <div className="font-fm-mono text-fm-2xs text-fm-muted">
                {(result.phase_peak_to_peak_rad * 1e3).toPrecision(3)} mrad
              </div>
            </div>
            <div className="rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
              <div className="text-fm-2xs text-fm-muted">Min tip clearance</div>
              <div className="font-fm-mono text-fm-sm font-semibold text-fm-primary">
                {(result.min_clearance_m * 1e9).toFixed(2)} nm
              </div>
              <div className="text-fm-2xs text-fm-muted">
                Target lift {(result.lift_m * 1e9).toFixed(1)} nm
              </div>
            </div>
            <div className="rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
              <div className="text-fm-2xs text-fm-muted">Active sources</div>
              <div className="font-fm-mono text-fm-sm font-semibold text-fm-primary">
                {result.active_source_count} / {result.source_count}
              </div>
              <div className="text-fm-2xs text-fm-muted">
                {result.source_kind} · {result.nx}×{result.ny}
              </div>
            </div>
            <div className="rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
              <div className="text-fm-2xs text-fm-muted">PBC image sum</div>
              <div className="font-fm-mono text-fm-sm font-semibold text-fm-primary">
                [{result.pbc_images[0]}, {result.pbc_images[1]}]
              </div>
              <div className="text-fm-2xs text-fm-muted">
                {result.airbox_cross_check
                  ? `Airbox rel L2: ${(result.airbox_cross_check.rel_l2_diff * 100).toFixed(2)}%`
                  : "Vacuum dipolar kernel"}
              </div>
            </div>
          </div>

          <div
            aria-label="MFM quantity selector"
            className="flex flex-wrap items-center gap-1"
            role="tablist"
          >
            {MFM_DISPLAY_QUANTITIES.map((q) => {
              const active = draft.selectedQuantity === q.id;
              return (
                <Button
                  key={q.id}
                  aria-selected={active}
                  role="tab"
                  size="sm"
                  type="button"
                  variant={active ? "primary" : "secondary"}
                  onClick={() =>
                    patchDraft({ selectedQuantity: q.id as MfmDisplayQuantity })
                  }
                >
                  {q.shortLabel}
                </Button>
              );
            })}
          </div>

          <div className="grid grid-cols-1 gap-fm-3 xl:grid-cols-2">
            <div className="rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
              <div className="mb-1 flex items-center gap-1.5 text-fm-2xs font-medium text-fm-secondary">
                <Activity aria-hidden="true" size={12} />
                <span>MFM Signal ({draft.selectedQuantity})</span>
              </div>
              <ScientificEChart
                ariaLabel={`MFM lift-scan ${draft.selectedQuantity} chart`}
                height={220}
                optionBuilder={signalOptionBuilder}
              />
            </div>
            <div className="rounded-fm-field border border-fm-subtle bg-fm-app p-fm-2">
              <div className="mb-1 flex items-center gap-1.5 text-fm-2xs font-medium text-fm-secondary">
                <ScanLine aria-hidden="true" size={12} />
                <span>Terrain-Following Dual-Pass Profile z_top(x) &amp; z_scan(x)</span>
              </div>
              <ScientificEChart
                ariaLabel="MFM dual-pass terrain-following elevation profile"
                height={220}
                optionBuilder={terrainOptionBuilder}
              />
            </div>
          </div>

          {(result.warnings ?? []).length > 0 ? (
            <div className="rounded-fm-field border border-fm-border bg-fm-field px-fm-3 py-fm-2 text-fm-2xs text-fm-secondary">
              {(result.warnings ?? []).join(" ")}
            </div>
          ) : null}
        </div>
      ) : result ? (
        <div
          className="rounded-fm-field border border-fm-border bg-fm-field px-fm-3 py-fm-2 text-fm-xs text-fm-secondary"
          data-slot="mfm-lift-scan-empty"
        >
          {result.warnings?.[0] ??
            `MFM scan status: ${result.status.replace(/_/g, " ")}. Run or load a magnetized state first.`}
        </div>
      ) : (
        <div
          className="rounded-fm-field border border-fm-subtle bg-fm-app px-fm-3 py-fm-3 text-fm-xs text-fm-muted"
          data-slot="mfm-lift-scan-idle"
        >
          Configure lift height and tip moment, then click Compute MFM Scan to evaluate analytical vacuum stray-field derivatives and cantilever phase shift Δφ over the current FDM or FEM magnetization state.
        </div>
      )}
    </section>
  );
}
