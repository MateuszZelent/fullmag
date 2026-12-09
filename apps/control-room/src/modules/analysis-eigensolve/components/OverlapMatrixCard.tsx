"use client";

import { useContext, useEffect, useRef, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import { analysisContextStore } from "@/kernel/analysis";
import {
  formatModeWavevectorBadge,
  isZeroWavevector,
} from "@/shared/domain/analysis/eigenWavevector";
import { Badge } from "@/shared/ui/Badge";
import { Button } from "@/shared/ui/Button";
import {
  buildModeVectorCacheKey,
  eigensolveBulkModeLoader,
  type BoundedModeLruLoader,
} from "../bulkModeLoader";
import {
  buildBulkLoadRequestsFromModes,
  formatEigenNumber,
  openOverlapComparisonPair,
  type EigenModeEntry,
  type ResolvedEigensolveBundle,
} from "../eigensolveModel";
import {
  eigensolveModuleStore,
  resolveBulkLoadProgressForOwner,
  useEigensolveSelector,
} from "../eigensolveStore";

export interface OverlapMatrixCardProps {
  readonly bundle: ResolvedEigensolveBundle;
  readonly loader?: BoundedModeLruLoader;
  readonly ownerScopeKey?: string | null;
}

/**
 * Clickable N x N Hermitian Mode Overlap Matrix |<m_i | m_j>| + Call E Bounded LRU Bulk Mode Loader
 * + Verba-Korber Ellipticity E_nu, V_eff/V, alpha_eff, tau_nu, and L_dec diagnostic strip.
 *
 * Clicking any off-diagonal cell `(i, j)` opens `Mode A vs B` via
 * `analysisContextStore.setComparisonFieldRefs(modeA, modeB, { activateCompareAB: true })`.
 */
export function OverlapMatrixCard({
  bundle,
  loader = eigensolveBulkModeLoader,
  ownerScopeKey = null,
}: OverlapMatrixCardProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const kernelApi = kernel?.api;
  const analysisContext = kernel?.analysisContext ?? analysisContextStore;
  const effectiveOwnerScopeKey =
    ownerScopeKey ??
    (bundle.cacheScope.sourceId ||
    bundle.cacheScope.apiBaseUrl ||
    bundle.cacheScope.sessionId ||
    bundle.cacheScope.sessionScopeKey ||
    kernelApi
      ? buildModeVectorCacheKey(bundle.cacheScope.sourceId ?? "__workspace__", {
          apiBaseUrl:
            bundle.cacheScope.apiBaseUrl ??
            (kernelApi && typeof kernelApi.getBaseUrl === "function"
              ? kernelApi.getBaseUrl()
              : null),
          sessionId: bundle.cacheScope.sessionId ?? kernelApi?.getActiveSessionId() ?? null,
          sessionScopeKey:
            bundle.cacheScope.sessionScopeKey ?? kernelApi?.getSessionScopeKey() ?? null,
          sourceId: bundle.cacheScope.sourceId ?? null,
          runId: bundle.cacheScope.runId ?? null,
          folderPath: bundle.cacheScope.folderPath ?? null,
          projectId: bundle.cacheScope.projectId ?? null,
        })
      : null);
  const activeTransferRef = useRef<{
    readonly ownerScopeKey: string | null;
    readonly transferId: number;
  } | null>(null);
  const rawProgress = useEigensolveSelector((s) => s.bulkLoadProgress);
  const progress = resolveBulkLoadProgressForOwner(rawProgress, effectiveOwnerScopeKey);
  const maxModesCap = useEigensolveSelector((s) => s.maxModesCap);
  const maxBytesCap = useEigensolveSelector((s) => s.maxBytesCap);

  useEffect(() => {
    return () => {
      const active = activeTransferRef.current;
      if (active && active.ownerScopeKey === effectiveOwnerScopeKey) {
        eigensolveModuleStore.cancelBulkLoadTransfer(
          active.ownerScopeKey,
          active.transferId,
        );
        activeTransferRef.current = null;
      }
    };
  }, [effectiveOwnerScopeKey]);

  const lruStats = loader.stats();
  const modeById = new Map<string, EigenModeEntry>();
  for (const mode of bundle.sortedModes) {
    modeById.set(mode.id, mode);
  }

  const handleLoadBulk = () => {
    const { transferId, controller } = eigensolveModuleStore.startBulkLoadTransfer(
      effectiveOwnerScopeKey,
    );
    activeTransferRef.current = {
      ownerScopeKey: effectiveOwnerScopeKey,
      transferId,
    };
    loader.configureCaps({ maxModes: maxModesCap, maxBytes: maxBytesCap });

    const requests = buildBulkLoadRequestsFromModes(bundle.sortedModes, bundle.cacheScope);
    void loader
      .loadModes(requests, {
        ...(kernelApi
          ? {
              clientOptions: {
                api: kernelApi,
                ...(bundle.cacheScope.sessionScopeKey
                  ? { sessionScopeKey: bundle.cacheScope.sessionScopeKey }
                  : {}),
                sessionless: true,
              },
            }
          : {}),
        cacheScope: bundle.cacheScope,
        signal: controller.signal,
        onProgress: (p) => {
          eigensolveModuleStore.reportBulkLoadProgress(
            effectiveOwnerScopeKey,
            transferId,
            p,
          );
        },
      })
      .finally(() => {
        eigensolveModuleStore.finishBulkLoadTransfer(transferId);
        if (activeTransferRef.current?.transferId === transferId) {
          activeTransferRef.current = null;
        }
      });
  };

  const handleCancel = () => {
    eigensolveModuleStore.cancelBulkLoadTransfer(
      effectiveOwnerScopeKey,
      progress?.transferId ?? activeTransferRef.current?.transferId,
    );
  };

  const selected = bundle.selectedMode;
  const overlap = bundle.overlapMatrix;
  const topHybrid = overlap?.hybridizations[0] ?? null;
  const usedMB = lruStats.usedBytes / (1024 * 1024);
  const maxMB = lruStats.maxBytes / (1024 * 1024);
  const progressPct =
    progress && progress.requestedWithinCap > 0
      ? Math.min(100, Math.round((progress.loaded / progress.requestedWithinCap) * 100))
      : 0;

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Mode Overlap Matrix and Verba-Korber Diagnostics"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0, flexWrap: "wrap" }}>
          <h3>
            Overlap Matrix{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              |⟨m̃<sub>i</sub> | m̃<sub>j</sub>⟩|
            </span>
          </h3>
          <Badge variant="secondary">
            Cache {lruStats.entryCount}/{lruStats.maxModes} · {formatEigenNumber(usedMB, 1)}/
            {formatEigenNumber(maxMB, 0)} MiB
          </Badge>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
          {progress?.running ? (
            <Button size="sm" variant="danger" onClick={handleCancel}>
              Cancel
            </Button>
          ) : (
            <Button
              size="sm"
              variant="secondary"
              disabled={bundle.sortedModes.length === 0}
              onClick={handleLoadBulk}
            >
              Load Modes (Cap {maxModesCap})
            </Button>
          )}
        </div>
      </header>

      {/* Call E streaming progress bar & cap indicator */}
      {progress && (progress.running || progress.skippedByCap > 0 || progress.cancelled || progress.failed > 0) && (
        <div
          role="status"
          style={{
            display: "grid",
            gap: 4,
            padding: "var(--fm-space-2) var(--fm-space-3)",
            borderBottom: "1px solid var(--fm-border-subtle)",
            fontSize: "var(--fm-font-size-xs)",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          <div style={{ display: "flex", justifyContent: "space-between", flexWrap: "wrap", gap: "var(--fm-space-2)" }}>
            <span>
              {progress.cancelled
                ? "Bulk mode load cancelled"
                : progress.running
                  ? `Loading spatial mode vectors: ${progress.loaded}/${progress.requestedWithinCap}`
                  : `Loaded ${progress.loaded}/${progress.requestedWithinCap} modes`}
            </span>
            {progress.failed > 0 && (
              <span role="alert" style={{ color: "var(--fm-danger-text)" }}>
                {progress.failed} mode {progress.failed === 1 ? "vector" : "vectors"} failed to load
              </span>
            )}
            {progress.skippedByCap > 0 && (
              <span style={{ color: "var(--fm-warning-text)" }}>
                {progress.skippedByCap} skipped by LRU cap ({progress.maxModes} modes /{" "}
                {formatEigenNumber(progress.maxBytes / (1024 * 1024), 0)} MiB)
              </span>
            )}
          </div>
          <div
            style={{
              height: 4,
              width: "100%",
              background: "var(--fm-bg-canvas)",
              borderRadius: 2,
              overflow: "hidden",
            }}
          >
            <div
              style={{
                height: "100%",
                width: `${progressPct}%`,
                background: "var(--fm-analyze-accent, var(--fm-chart-mauve))",
              }}
            />
          </div>
        </div>
      )}

      {/* Verba-Korber global mode diagnostics strip */}
      {selected && (() => {
        const isMultiK = bundle.spectrumContext.kind === "dispersion";
        const wavevectorText = formatModeWavevectorBadge({
          kVectorRadPerM: selected.kVectorRadPerM,
          sampleLabel: selected.sampleLabel,
          fourierPeak: selected.fourierPeak,
          isMultiK,
          compact: false,
          includeK0Context: true,
        });
        const hasNonZeroBlochK =
          selected.kVectorRadPerM != null && !isZeroWavevector(selected.kVectorRadPerM);
        return (
          <div
            className="fm-analysis-plots__status"
            style={{ fontSize: "var(--fm-font-size-xs)", fontVariantNumeric: "tabular-nums" }}
          >
            {wavevectorText ? (
              <div data-slot="mode-wavevector-diagnostic">
                <span style={{ color: "var(--fm-text-muted)" }}>Wavevector k: </span>
                <strong>{wavevectorText}</strong>
              </div>
            ) : null}
            <div>
              <span style={{ color: "var(--fm-text-muted)" }}>Ellipticity ℰ_ν: </span>
              <strong>{formatEigenNumber(selected.ellipticityFactor, 2)}</strong>
            </div>
            <div>
              <span style={{ color: "var(--fm-text-muted)" }}>V_eff / V: </span>
              <strong>{formatEigenNumber(selected.veffRatio, 3)}</strong>
            </div>
            <div>
              <span style={{ color: "var(--fm-text-muted)" }}>α_eff: </span>
              <strong>{formatEigenNumber(selected.alphaEff, 5)}</strong>
            </div>
            <div>
              <span style={{ color: "var(--fm-text-muted)" }}>Lifetime τ_ν: </span>
              <strong>{formatEigenNumber(selected.lifetimeNs, 2, "ns")}</strong>
            </div>
            <div>
              <span style={{ color: "var(--fm-text-muted)" }}>Decay L_dec: </span>
              <strong>
                {selected.decayLengthUm != null
                  ? formatEigenNumber(selected.decayLengthUm, 2, "μm")
                  : hasNonZeroBlochK
                    ? "N/A (no v_g)"
                    : "N/A (k = 0)"}
              </strong>
            </div>
          </div>
        );
      })()}

      {/* Clickable N x N Overlap Matrix */}
      <div style={{ padding: "var(--fm-space-3)", overflowX: "auto", minInlineSize: 0 }}>
        {!overlap || overlap.size < 2 ? (
          <p style={{ margin: 0, fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
            Load at least 2 spatial mode vectors via the bounded LRU loader to compute the Hermitian
            overlap matrix |⟨m̃_i|m̃_j⟩| and open Mode A vs B comparisons.
          </p>
        ) : (
          <div
            role="grid"
            aria-label="Pairwise Hermitian overlaps in the selected mode basis"
            style={{
              display: "grid",
              gridTemplateColumns: `52px repeat(${overlap.size}, minmax(36px, 1fr))`,
              gap: 3,
              fontSize: 11,
              fontVariantNumeric: "tabular-nums",
            }}
          >
            <div role="row" style={{ display: "contents" }}>
              <div role="columnheader" aria-label="Mode index" />
              {overlap.ids.map((id, colIdx) => (
                <div
                  key={`col-${String(id)}`}
                  role="columnheader"
                  style={{ textAlign: "center", color: "var(--fm-text-muted)", fontWeight: 600 }}
                >
                  ν{colIdx}
                </div>
              ))}
            </div>

            {overlap.matrix.map((row, i) => {
              const idA = String(overlap.ids[i] ?? i);
              const modeA = modeById.get(idA);
              return (
                <div key={`row-${idA}`} role="row" style={{ display: "contents" }}>
                  <div
                    role="rowheader"
                    style={{
                      display: "flex",
                      alignItems: "center",
                      color: "var(--fm-text-muted)",
                      fontWeight: 600,
                    }}
                  >
                    ν{i}
                  </div>
                  {row.map((val, j) => {
                    const idB = String(overlap.ids[j] ?? j);
                    const modeB = modeById.get(idB);
                    const isFiniteVal = Number.isFinite(val);
                    const sympVal = overlap.symplecticMatrix[i]?.[j];
                    const sympMissing = !Number.isFinite(sympVal);
                    const pct = isFiniteVal ? Math.round(Math.max(0, Math.min(1, val)) * 100) : 0;
                    // Cap tint at 32% so --fm-text-primary preserves >= 4.5:1 WCAG AA contrast in light & dark themes.
                    const tintPct = Math.round(pct * 0.32);
                    const cellText = isFiniteVal ? formatEigenNumber(val, 2) : "incompat.";
                    return (
                      <div key={`cell-${idA}-${idB}`} role="gridcell" style={{ display: "flex" }}>
                        <button
                          type="button"
                          disabled={!isFiniteVal}
                          title={
                            !isFiniteVal
                              ? `Incompatible mode spaces (${idA} vs ${idB})`
                              : sympMissing
                                ? `Hermitian |⟨i|j⟩| = ${formatEigenNumber(val, 3)}; symplectic norm unavailable (no norm)`
                                : `Hermitian |⟨i|j⟩| = ${formatEigenNumber(val, 3)}, symplectic = ${formatEigenNumber(sympVal, 3)}`
                          }
                          aria-label={
                            isFiniteVal
                              ? `Compare mode ${idA} and mode ${idB}, overlap ${formatEigenNumber(val, 2)}`
                              : `Incompatible mode spaces ${idA} and ${idB}`
                          }
                          onClick={() => {
                            if (!isFiniteVal || !modeA || !modeB) return;
                            eigensolveModuleStore.setComparePairForOwner(effectiveOwnerScopeKey, [
                              modeA.id,
                              modeB.id,
                            ]);
                            openOverlapComparisonPair(modeA, modeB, analysisContext);
                          }}
                          style={{
                            width: "100%",
                            height: 30,
                            border: `1px solid ${
                              isFiniteVal && pct >= 50
                                ? "var(--fm-analyze-accent, var(--fm-accent))"
                                : "var(--fm-border-subtle)"
                            }`,
                            borderRadius: "var(--fm-radius-sm)",
                            background: isFiniteVal
                              ? `color-mix(in srgb, var(--fm-analyze-accent, var(--fm-chart-mauve)) ${tintPct}%, var(--fm-bg-canvas))`
                              : "var(--fm-bg-canvas)",
                            color: isFiniteVal ? "var(--fm-text-primary)" : "var(--fm-text-muted)",
                            fontWeight: isFiniteVal && pct >= 50 ? 600 : 500,
                            cursor: isFiniteVal ? "pointer" : "not-allowed",
                            fontVariantNumeric: "tabular-nums",
                            fontSize: 10,
                          }}
                        >
                          {cellText}
                        </button>
                      </div>
                    );
                  })}
                </div>
              );
            })}
          </div>
        )}
      </div>

      {topHybrid && (
        <footer
          className="fm-analysis-plots__physical-context"
          style={{ fontVariantNumeric: "tabular-nums" }}
        >
          <span>
            Pair: {String(topHybrid.idA)} ↔ {String(topHybrid.idB)} (
            {topHybrid.incompatibleReason
              ? topHybrid.incompatibleReason
              : `|⟨i|j⟩| = ${formatEigenNumber(topHybrid.overlap, 3)}${
                  topHybrid.symplecticOverlap != null
                    ? `, |⟨i|im₀×j⟩| = ${formatEigenNumber(topHybrid.symplecticOverlap, 3)}`
                    : ", symplectic: no norm"
                }`}
            )
          </span>
          <span>
            Δf = {formatEigenNumber(topHybrid.detuningGHz, 3, "GHz")} · 2g (est.) ={" "}
            {formatEigenNumber(topHybrid.anticrossingGap2gGHz, 3, "GHz")}
          </span>
        </footer>
      )}
    </section>
  );
}
