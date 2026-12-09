"use client";

import type { JSX } from "react";

import { Badge } from "@/shared/ui/Badge";
import { SegmentedControl } from "@/shared/ui/SegmentedControl";
import { Switch } from "@/shared/ui/Switch";
import {
  formatEigenNumber,
  type ResolvedSignedStiffnessState,
  type StiffnessDisplayUnit,
} from "../eigensolveModel";
import { eigensolveModuleStore, useEigensolveSelector } from "../eigensolveStore";

export interface SignedStiffnessCardProps {
  readonly stiffness: ResolvedSignedStiffnessState;
  readonly selectedModeLabel: string | null;
}

const UNIT_OPTIONS: readonly { label: string; value: StiffnessDisplayUnit }[] = [
  { label: "GHz", value: "GHz" },
  { label: "mT", value: "mT" },
];

/**
 * `frontend.md` §9 Diverging Signed Dynamic Stiffness ΔE_{ν,I} [GHz / mT]:
 * - Strictly preserves negative (mode-softening) vs positive (stiffening) signed bars around 0.
 * - ZERO 0–100% percentage share bars!
 * - Decision 2B: renders explicit `unsupported` state when server stiffness terms are absent
 *   (never fabricating numbers!), OR optional `APPROXIMATE (Client)` when user explicitly opts in.
 */
export function SignedStiffnessCard({
  stiffness,
  selectedModeLabel,
}: SignedStiffnessCardProps): JSX.Element {
  const unit = useEigensolveSelector((s) => s.stiffnessUnit);
  const allowClientEstimate = useEigensolveSelector((s) => s.allowClientStiffnessEstimate);

  const maxAbs = unit === "mT" ? stiffness.maxAbsMT : stiffness.maxAbsGHz;

  return (
    <section
      className="fm-analysis-plots__panel"
      aria-label="Signed Dynamic Stiffness Breakdown"
      style={{ display: "flex", flexDirection: "column", minInlineSize: 0 }}
    >
      <header className="fm-analysis-plots__header">
        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)", minInlineSize: 0 }}>
          <h3>
            Signed Stiffness{" "}
            <span style={{ fontFamily: "var(--fm-font-symbol)", fontStyle: "italic" }}>
              ΔE<sub>ν,I</sub>
            </span>
          </h3>
          <Badge
            variant={
              stiffness.status === "solver"
                ? "accent"
                : stiffness.status === "shape_diagnostics"
                  ? "warning"
                  : "secondary"
            }
          >
            {stiffness.badge}
          </Badge>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
          <SegmentedControl
            aria-label="Signed stiffness unit"
            options={UNIT_OPTIONS}
            value={unit}
            onValueChange={(next) => eigensolveModuleStore.patchState({ stiffnessUnit: next })}
          />
        </div>
      </header>

      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: "var(--fm-space-2)",
          padding: "var(--fm-space-3)",
          minInlineSize: 0,
        }}
      >
        {selectedModeLabel && (
          <div style={{ fontSize: "var(--fm-font-size-xs)", color: "var(--fm-text-muted)" }}>
            Mode: <strong style={{ color: "var(--fm-text-primary)" }}>{selectedModeLabel}</strong>
          </div>
        )}

        {stiffness.status === "unsupported" ? (
          <div
            role="status"
            data-stiffness-status="unsupported"
            style={{
              display: "grid",
              gap: "var(--fm-space-2)",
              padding: "var(--fm-space-3)",
              border: "1px solid var(--fm-border-default)",
              borderRadius: "var(--fm-radius-md)",
              background: "var(--fm-bg-panel)",
              fontSize: "var(--fm-font-size-xs)",
              color: "var(--fm-text-secondary)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: "var(--fm-space-2)" }}>
              <Badge variant="secondary">unsupported</Badge>
              <strong>Server stiffness terms unavailable</strong>
            </div>
            <p style={{ margin: 0, color: "var(--fm-text-muted)" }}>{stiffness.message}</p>
            <label
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: "var(--fm-space-2)",
                cursor: "pointer",
              }}
            >
              <Switch
                checked={allowClientEstimate}
                onCheckedChange={(checked) =>
                  eigensolveModuleStore.patchState({ allowClientStiffnessEstimate: checked })
                }
                aria-label="Show dimensionless client shape diagnostics from loaded mode vector"
              />
              <span>Show dimensionless shape diagnostics from loaded mode vector</span>
            </label>
          </div>
        ) : stiffness.status === "shape_diagnostics" && stiffness.shapeDiagnostics ? (
          <>
            <div
              role="status"
              data-stiffness-status="shape_diagnostics"
              style={{
                display: "grid",
                gap: "var(--fm-space-2)",
                padding: "var(--fm-space-2)",
                border: "1px solid var(--fm-border-default)",
                borderRadius: "var(--fm-radius-md)",
                fontSize: "var(--fm-font-size-xs)",
                color: "var(--fm-text-secondary)",
              }}
            >
              {stiffness.message && (
                <div>
                  <strong>Dimensionless Shape Diagnostics:</strong> {stiffness.message}
                </div>
              )}
              <label
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: "var(--fm-space-2)",
                  cursor: "pointer",
                }}
              >
                <Switch
                  checked={allowClientEstimate}
                  onCheckedChange={(checked) =>
                    eigensolveModuleStore.patchState({ allowClientStiffnessEstimate: checked })
                  }
                  aria-label="Show dimensionless client shape diagnostics from loaded mode vector"
                />
                <span>Show dimensionless shape diagnostics from loaded mode vector</span>
              </label>
            </div>
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 140px), 1fr))",
                gap: "var(--fm-space-2)",
                fontSize: "var(--fm-font-size-xs)",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              <div>
                <span style={{ color: "var(--fm-text-muted)" }}>Out-of-plane power frac: </span>
                <strong>{formatEigenNumber(stiffness.shapeDiagnostics.outOfPlaneFraction, 3)}</strong>
              </div>
              <div>
                <span style={{ color: "var(--fm-text-muted)" }}>In-plane power frac: </span>
                <strong>{formatEigenNumber(stiffness.shapeDiagnostics.inPlaneFraction, 3)}</strong>
              </div>
              <div>
                <span style={{ color: "var(--fm-text-muted)" }}>V_eff / V: </span>
                <strong>{formatEigenNumber(stiffness.shapeDiagnostics.veffRatio, 3)}</strong>
              </div>
              <div>
                <span style={{ color: "var(--fm-text-muted)" }}>IPR: </span>
                <strong>{formatEigenNumber(stiffness.shapeDiagnostics.ipr, 2)}</strong>
              </div>
            </div>
          </>
        ) : (
          <>
            {/* Diverging signed horizontal bars centered on zero (solver-verified operators only) */}
            <div
              style={{
                display: "grid",
                gap: "var(--fm-space-2)",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {stiffness.terms.map((term) => {
                const value = unit === "mT" ? term.valueMT : term.valueGHz;
                const halfFraction = Math.min(1, Math.abs(value) / Math.max(1e-6, maxAbs));
                const widthPct = `${(halfFraction * 50).toFixed(1)}%`;
                const isNegative = value < 0;

                return (
                  <div
                    key={term.kind}
                    style={{
                      display: "grid",
                      gridTemplateColumns: "92px 1fr 78px",
                      alignItems: "center",
                      gap: "var(--fm-space-2)",
                      fontSize: "var(--fm-font-size-xs)",
                    }}
                  >
                    <span style={{ color: "var(--fm-text-secondary)" }}>{term.label}</span>
                    <div
                      aria-label={`${term.label} ${formatEigenNumber(value, 2, unit)} (${term.role})`}
                      style={{
                        position: "relative",
                        height: 16,
                        borderRadius: "var(--fm-radius-sm)",
                        border: "1px solid var(--fm-border-subtle)",
                        background: "var(--fm-bg-canvas)",
                      }}
                    >
                      {/* Zero axis centerline */}
                      <div
                        style={{
                          position: "absolute",
                          top: 0,
                          bottom: 0,
                          left: "50%",
                          width: 1,
                          background: "var(--fm-border-strong)",
                        }}
                      />
                      {/* Signed bar extending left (softening < 0) or right (stiffening > 0) */}
                      <div
                        style={{
                          position: "absolute",
                          top: 2,
                          bottom: 2,
                          width: widthPct,
                          left: isNegative ? undefined : "50%",
                          right: isNegative ? "50%" : undefined,
                          borderRadius: 2,
                          background: isNegative
                            ? "var(--fm-danger)"
                            : "var(--fm-analyze-accent, var(--fm-chart-mauve))",
                        }}
                      />
                    </div>
                    <span
                      style={{
                        textAlign: "right",
                        color: isNegative ? "var(--fm-danger-text)" : "var(--fm-text-primary)",
                      }}
                    >
                      {value > 0 ? "+" : ""}
                      {formatEigenNumber(value, 2, unit)}
                    </span>
                  </div>
                );
              })}
            </div>
          </>
        )}
      </div>
    </section>
  );
}
