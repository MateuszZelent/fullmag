"use client";

import { useId, useMemo, useState } from "react";

import type { MaterialMechanicalDamping } from "@/kernel/api/apiTypes";
import {
  computeRayleighFromQWindow,
  type Matrix6x6,
  resolveKelvinVoigtFromFQ,
  VOIGT21_DIAGONAL_INDICES,
} from "@/shared/domain/material/elasticMath";
import {
  MECHANICAL_DAMPING_LABELS,
  validateMaterialMechanicalDamping,
} from "@/shared/domain/material/materialLibrary";
import { Button } from "@/shared/ui/Button";

import { Voigt21MatrixEditor } from "./Voigt21MatrixEditor";

export interface MechanicalDampingEditorProps {
  readonly value: MaterialMechanicalDamping;
  readonly onChange: (next: MaterialMechanicalDamping) => void;
  readonly stiffness6x6?: Matrix6x6 | null;
  readonly disabled?: boolean;
  readonly readOnly?: boolean;
}

const DEFAULT_FQ_L = 1.0e13;
const DEFAULT_FQ_T = 1.0e13;

function defaultViscosity21(stiffness6x6?: Matrix6x6 | null): number[] {
  if (stiffness6x6) {
    const resolved = resolveKelvinVoigtFromFQ(stiffness6x6, DEFAULT_FQ_L, DEFAULT_FQ_T);
    if (resolved.ok) return resolved.viscosityVoigtPaS;
  }
  const zeros = new Array<number>(21).fill(0);
  for (const idx of VOIGT21_DIAGONAL_INDICES) {
    zeros[idx] = 1e-3;
  }
  return zeros;
}

export function MechanicalDampingEditor({
  value,
  onChange,
  stiffness6x6 = null,
  disabled = false,
  readOnly = false,
}: MechanicalDampingEditorProps) {
  const idPrefix = useId();
  const fieldId = (name: string) => `${idPrefix}-${name}`;
  const [helperFqL, setHelperFqL] = useState("1e13");
  const [helperFqT, setHelperFqT] = useState("1e13");
  const [qWindowF1, setQWindowF1] = useState("1e9");
  const [qWindowF2, setQWindowF2] = useState("5e9");
  const [qWindowQ, setQWindowQ] = useState("1000");
  const [helperError, setHelperError] = useState<string | null>(null);
  const [scalarText, setScalarText] = useState<Record<string, string>>({});

  const validationError = useMemo(
    () => validateMaterialMechanicalDamping(value),
    [value],
  );

  const kvMode: "fq" | "voigt21" =
    value.kind === "kelvin_voigt" && value.viscosity_voigt_pa_s != null ? "voigt21" : "fq";

  const fqPreview = useMemo(() => {
    if (
      value.kind !== "kelvin_voigt" ||
      kvMode !== "fq" ||
      !stiffness6x6 ||
      value.fq_longitudinal_hz == null ||
      value.fq_transverse_hz == null
    ) {
      return null;
    }
    const resolved = resolveKelvinVoigtFromFQ(
      stiffness6x6,
      value.fq_longitudinal_hz,
      value.fq_transverse_hz,
    );
    return resolved.ok ? resolved.viscosityVoigtPaS : null;
  }, [kvMode, stiffness6x6, value]);

  const handleKindChange = (nextKind: MaterialMechanicalDamping["kind"]) => {
    setScalarText({});
    setHelperError(null);
    switch (nextKind) {
      case "none":
        onChange({ kind: "none" });
        return;
      case "mass_proportional":
        onChange({
          kind: "mass_proportional",
          eta_m_per_s:
            value.kind === "mass_proportional" || value.kind === "combined"
              ? value.eta_m_per_s
              : 0,
        });
        return;
      case "kelvin_voigt":
        onChange({
          kind: "kelvin_voigt",
          fq_longitudinal_hz: DEFAULT_FQ_L,
          fq_transverse_hz: DEFAULT_FQ_T,
        });
        return;
      case "rayleigh":
        onChange({
          kind: "rayleigh",
          alpha_r_per_s: 0,
          beta_r_s: 0,
        });
        return;
      case "combined":
        onChange({
          kind: "combined",
          eta_m_per_s:
            value.kind === "mass_proportional" || value.kind === "combined"
              ? value.eta_m_per_s
              : 0,
          viscosity_voigt_pa_s:
            value.kind === "kelvin_voigt" && Array.isArray(value.viscosity_voigt_pa_s)
              ? [...value.viscosity_voigt_pa_s]
              : defaultViscosity21(stiffness6x6),
        });
        return;
    }
  };

  const handleNumericField = (
    key: string,
    raw: string,
    apply: (num: number) => void,
  ) => {
    setScalarText((prev) => ({ ...prev, [key]: raw }));
    const trimmed = raw.trim();
    if (!trimmed) {
      apply(0);
      return;
    }
    const parsed = Number(trimmed);
    if (Number.isFinite(parsed)) {
      apply(parsed);
    }
  };

  const clearFieldDraft = (key: string) => {
    setScalarText((prev) => {
      if (!(key in prev)) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });
  };

  const handleApplyQWindow = () => {
    const res = computeRayleighFromQWindow(
      Number(qWindowF1.trim()),
      Number(qWindowF2.trim()),
      Number(qWindowQ.trim()),
    );
    if (!res.ok) {
      setHelperError(res.error);
      return;
    }
    setHelperError(null);
    setScalarText({});
    onChange({
      kind: "rayleigh",
      alpha_r_per_s: res.alphaRPerS,
      beta_r_s: res.betaRS,
    });
  };

  const handleFillFromFQ = (target: "kelvin_voigt" | "combined") => {
    if (!stiffness6x6) {
      setHelperError("Valid elastic stiffness tensor is required to resolve Akhiezer f\u00b7Q viscosity.");
      return;
    }
    const res = resolveKelvinVoigtFromFQ(
      stiffness6x6,
      Number(helperFqL.trim()),
      Number(helperFqT.trim()),
    );
    if (!res.ok) {
      setHelperError(res.error);
      return;
    }
    setHelperError(null);
    if (target === "kelvin_voigt") {
      onChange({
        kind: "kelvin_voigt",
        viscosity_voigt_pa_s: res.viscosityVoigtPaS,
      });
    } else if (value.kind === "combined") {
      onChange({
        kind: "combined",
        eta_m_per_s: value.eta_m_per_s,
        viscosity_voigt_pa_s: res.viscosityVoigtPaS,
      });
    }
  };

  return (
    <div
      className="damping-subpanel"
      data-damping-kind={value.kind}
      data-slot="mechanical-damping-editor"
    >
      <div className="damping-kind-row">
        <label className="so3-sublabel" htmlFor={fieldId("kind")}>
          Mechanical damping model
        </label>
        <select
          aria-label="Mechanical damping model"
          className="fm-material-library__select"
          disabled={disabled || readOnly}
          id={fieldId("kind")}
          value={value.kind}
          onChange={(event) =>
            handleKindChange(event.target.value as MaterialMechanicalDamping["kind"])
          }
        >
          {(Object.keys(MECHANICAL_DAMPING_LABELS) as Array<MaterialMechanicalDamping["kind"]>).map(
            (kind) => (
              <option key={kind} value={kind}>
                {MECHANICAL_DAMPING_LABELS[kind]}
              </option>
            ),
          )}
        </select>
      </div>

      {value.kind === "none" ? (
        <p className="damping-note">Lossless elastic dynamics (zero mechanical damping).</p>
      ) : null}

      {value.kind === "mass_proportional" ? (
        <div className="damping-fields-grid">
          <div className="damping-field">
            <label className="so3-sublabel" htmlFor={fieldId("eta-m")}>
              Mechanical damping &eta;_m (s&#x207b;&#xb9;)
            </label>
            <input
              aria-label="Mechanical damping"
              className="so3-cell-input"
              disabled={disabled || readOnly}
              id={fieldId("eta-m")}
              inputMode="decimal"
              type="text"
              value={
                "eta_m" in scalarText ? scalarText.eta_m! : String(value.eta_m_per_s)
              }
              onBlur={() => clearFieldDraft("eta_m")}
              onChange={(event) =>
                handleNumericField("eta_m", event.target.value, (num) =>
                  onChange({ kind: "mass_proportional", eta_m_per_s: num }),
                )
              }
            />
          </div>
        </div>
      ) : null}

      {value.kind === "kelvin_voigt" ? (
        <div className="damping-section">
          {!readOnly ? (
            <div className="damping-mode-toggle" role="group" aria-label="Kelvin-Voigt specification mode">
              <Button
                aria-pressed={kvMode === "fq"}
                disabled={disabled}
                size="sm"
                type="button"
                variant={kvMode === "fq" ? "secondary" : "ghost"}
                onClick={() => {
                  setScalarText({});
                  setHelperError(null);
                  onChange({
                    kind: "kelvin_voigt",
                    fq_longitudinal_hz: value.fq_longitudinal_hz ?? DEFAULT_FQ_L,
                    fq_transverse_hz: value.fq_transverse_hz ?? DEFAULT_FQ_T,
                  });
                }}
              >
                Akhiezer f&middot;Q (fQ_L, fQ_T)
              </Button>
              <Button
                aria-pressed={kvMode === "voigt21"}
                disabled={disabled}
                size="sm"
                type="button"
                variant={kvMode === "voigt21" ? "secondary" : "ghost"}
                onClick={() => {
                  setScalarText({});
                  setHelperError(null);
                  const seeded =
                    fqPreview ??
                    (Array.isArray(value.viscosity_voigt_pa_s)
                      ? [...value.viscosity_voigt_pa_s]
                      : defaultViscosity21(stiffness6x6));
                  onChange({
                    kind: "kelvin_voigt",
                    viscosity_voigt_pa_s: seeded,
                  });
                }}
              >
                Direct viscosity tensor (Voigt-21)
              </Button>
            </div>
          ) : null}

          {kvMode === "fq" ? (
            <>
              <div className="damping-fields-grid">
                <div className="damping-field">
                  <label className="so3-sublabel" htmlFor={fieldId("fq-l")}>
                    fQ_longitudinal (Hz)
                  </label>
                  <input
                    aria-label="fQ_longitudinal (Hz)"
                    className="so3-cell-input"
                    disabled={disabled || readOnly}
                    id={fieldId("fq-l")}
                    inputMode="decimal"
                    type="text"
                    value={
                      "fq_l" in scalarText
                        ? scalarText.fq_l!
                        : String(value.fq_longitudinal_hz ?? DEFAULT_FQ_L)
                    }
                    onBlur={() => clearFieldDraft("fq_l")}
                    onChange={(event) =>
                      handleNumericField("fq_l", event.target.value, (num) =>
                        onChange({
                          kind: "kelvin_voigt",
                          fq_longitudinal_hz: num,
                          fq_transverse_hz: value.fq_transverse_hz ?? DEFAULT_FQ_T,
                        }),
                      )
                    }
                  />
                </div>
                <div className="damping-field">
                  <label className="so3-sublabel" htmlFor={fieldId("fq-t")}>
                    fQ_transverse (Hz)
                  </label>
                  <input
                    aria-label="fQ_transverse (Hz)"
                    className="so3-cell-input"
                    disabled={disabled || readOnly}
                    id={fieldId("fq-t")}
                    inputMode="decimal"
                    type="text"
                    value={
                      "fq_t" in scalarText
                        ? scalarText.fq_t!
                        : String(value.fq_transverse_hz ?? DEFAULT_FQ_T)
                    }
                    onBlur={() => clearFieldDraft("fq_t")}
                    onChange={(event) =>
                      handleNumericField("fq_t", event.target.value, (num) =>
                        onChange({
                          kind: "kelvin_voigt",
                          fq_longitudinal_hz: value.fq_longitudinal_hz ?? DEFAULT_FQ_L,
                          fq_transverse_hz: num,
                        }),
                      )
                    }
                  />
                </div>
              </div>
              {fqPreview ? (
                <div className="damping-preview-row" data-slot="kelvin-voigt-fq-preview">
                  <span className="damping-note">
                    Resolved: &eta;&#x2081;&#x2081; = {fqPreview[0]!.toExponential(3)} Pa&middot;s &middot; &eta;&#x2084;&#x2084; = {fqPreview[15]!.toExponential(3)} Pa&middot;s
                  </span>
                  {!readOnly ? (
                    <Button
                      disabled={disabled}
                      size="sm"
                      type="button"
                      variant="ghost"
                      onClick={() =>
                        onChange({
                          kind: "kelvin_voigt",
                          viscosity_voigt_pa_s: fqPreview,
                        })
                      }
                    >
                      Materialize to Voigt-21
                    </Button>
                  ) : null}
                </div>
              ) : null}
            </>
          ) : (
            <>
              <Voigt21MatrixEditor
                ariaLabelPrefix="Viscosity \u03b7"
                disabled={disabled}
                mode="viscosity"
                readOnly={readOnly}
                value={value.viscosity_voigt_pa_s ?? defaultViscosity21(stiffness6x6)}
                onChange={(next) =>
                  onChange({
                    kind: "kelvin_voigt",
                    viscosity_voigt_pa_s: next,
                  })
                }
              />
              {!readOnly ? (
                <div className="damping-helper-bar">
                  <span className="so3-sublabel">Seed from f&middot;Q (Hz):</span>
                  <input
                    aria-label="Seed fQ_L (Hz)"
                    className="so3-cell-input"
                    disabled={disabled}
                    type="text"
                    value={helperFqL}
                    onChange={(event) => setHelperFqL(event.target.value)}
                  />
                  <input
                    aria-label="Seed fQ_T (Hz)"
                    className="so3-cell-input"
                    disabled={disabled}
                    type="text"
                    value={helperFqT}
                    onChange={(event) => setHelperFqT(event.target.value)}
                  />
                  <Button
                    disabled={disabled}
                    size="sm"
                    type="button"
                    variant="secondary"
                    onClick={() => handleFillFromFQ("kelvin_voigt")}
                  >
                    Seed from f&middot;Q
                  </Button>
                </div>
              ) : null}
            </>
          )}
        </div>
      ) : null}

      {value.kind === "rayleigh" ? (
        <div className="damping-section">
          <div className="damping-fields-grid">
            <div className="damping-field">
              <label className="so3-sublabel" htmlFor={fieldId("alpha-r")}>
                &alpha;_R (s&#x207b;&#xb9;)
              </label>
              <input
                aria-label="Rayleigh alpha_R (s⁻¹)"
                className="so3-cell-input"
                disabled={disabled || readOnly}
                id={fieldId("alpha-r")}
                inputMode="decimal"
                type="text"
                value={
                  "alpha_r" in scalarText ? scalarText.alpha_r! : String(value.alpha_r_per_s)
                }
                onBlur={() => clearFieldDraft("alpha_r")}
                onChange={(event) =>
                  handleNumericField("alpha_r", event.target.value, (num) =>
                    onChange({
                      kind: "rayleigh",
                      alpha_r_per_s: num,
                      beta_r_s: value.beta_r_s,
                    }),
                  )
                }
              />
            </div>
            <div className="damping-field">
              <label className="so3-sublabel" htmlFor={fieldId("beta-r")}>
                &beta;_R (s)
              </label>
              <input
                aria-label="Rayleigh beta_R (s)"
                className="so3-cell-input"
                disabled={disabled || readOnly}
                id={fieldId("beta-r")}
                inputMode="decimal"
                type="text"
                value={"beta_r" in scalarText ? scalarText.beta_r! : String(value.beta_r_s)}
                onBlur={() => clearFieldDraft("beta_r")}
                onChange={(event) =>
                  handleNumericField("beta_r", event.target.value, (num) =>
                    onChange({
                      kind: "rayleigh",
                      alpha_r_per_s: value.alpha_r_per_s,
                      beta_r_s: num,
                    }),
                  )
                }
              />
            </div>
          </div>

          {!readOnly ? (
            <div className="damping-helper-bar" data-slot="rayleigh-q-window-helper">
              <span className="so3-sublabel">Compute from Q window (f&#x2081;, f&#x2082; Hz, Q):</span>
              <input
                aria-label="Q window f1 (Hz)"
                className="so3-cell-input"
                disabled={disabled}
                type="text"
                value={qWindowF1}
                onChange={(event) => setQWindowF1(event.target.value)}
              />
              <input
                aria-label="Q window f2 (Hz)"
                className="so3-cell-input"
                disabled={disabled}
                type="text"
                value={qWindowF2}
                onChange={(event) => setQWindowF2(event.target.value)}
              />
              <input
                aria-label="Q window quality factor Q"
                className="so3-cell-input"
                disabled={disabled}
                type="text"
                value={qWindowQ}
                onChange={(event) => setQWindowQ(event.target.value)}
              />
              <Button
                disabled={disabled}
                size="sm"
                type="button"
                variant="secondary"
                onClick={handleApplyQWindow}
              >
                Apply &alpha;_R, &beta;_R
              </Button>
            </div>
          ) : null}
        </div>
      ) : null}

      {value.kind === "combined" ? (
        <div className="damping-section">
          <div className="damping-fields-grid">
            <div className="damping-field">
              <label className="so3-sublabel" htmlFor={fieldId("combined-eta-m")}>
                Mass-proportional &eta;_m (s&#x207b;&#xb9;)
              </label>
              <input
                aria-label="Mechanical damping"
                className="so3-cell-input"
                disabled={disabled || readOnly}
                id={fieldId("combined-eta-m")}
                inputMode="decimal"
                type="text"
                value={
                  "combined_eta_m" in scalarText
                    ? scalarText.combined_eta_m!
                    : String(value.eta_m_per_s)
                }
                onBlur={() => clearFieldDraft("combined_eta_m")}
                onChange={(event) =>
                  handleNumericField("combined_eta_m", event.target.value, (num) =>
                    onChange({
                      kind: "combined",
                      eta_m_per_s: num,
                      viscosity_voigt_pa_s: value.viscosity_voigt_pa_s,
                    }),
                  )
                }
              />
            </div>
          </div>

          <Voigt21MatrixEditor
            ariaLabelPrefix="Viscosity \u03b7"
            disabled={disabled}
            mode="viscosity"
            readOnly={readOnly}
            value={value.viscosity_voigt_pa_s}
            onChange={(next) =>
              onChange({
                kind: "combined",
                eta_m_per_s: value.eta_m_per_s,
                viscosity_voigt_pa_s: next,
              })
            }
          />

          {!readOnly ? (
            <div className="damping-helper-bar">
              <span className="so3-sublabel">Fill &eta;_V from Akhiezer f&middot;Q (Hz):</span>
              <input
                aria-label="Combined fQ_L (Hz)"
                className="so3-cell-input"
                disabled={disabled}
                type="text"
                value={helperFqL}
                onChange={(event) => setHelperFqL(event.target.value)}
              />
              <input
                aria-label="Combined fQ_T (Hz)"
                className="so3-cell-input"
                disabled={disabled}
                type="text"
                value={helperFqT}
                onChange={(event) => setHelperFqT(event.target.value)}
              />
              <Button
                disabled={disabled}
                size="sm"
                type="button"
                variant="secondary"
                onClick={() => handleFillFromFQ("combined")}
              >
                Fill &eta;_V from f&middot;Q
              </Button>
            </div>
          ) : null}
        </div>
      ) : null}

      {helperError ? (
        <div className="validation-pill validation-pill--error" role="alert">
          {helperError}
        </div>
      ) : null}
      {validationError ? (
        <div className="validation-pill validation-pill--error" role="alert">
          {validationError}
        </div>
      ) : null}
    </div>
  );
}
