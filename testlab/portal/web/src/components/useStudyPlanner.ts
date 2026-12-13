import { useEffect, useMemo, useState } from "react";
import type {
  FemAirboxConfig, LlgIntegratorChoice, RenderVariantsRequest, RenderVariantsResponse, StudyVariantConfigRecord,
} from "@testlab/contracts";

import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { testlabApi } from "../api/client";
import {
  airboxNumber, matchesStudyPreview, oracleOptions, sweepIssue, type AirboxField, type CustomSweep, type OracleSettings,
} from "../model/studyPlan";
import { autoAirboxIssue, initialStudyAirbox, parseCustomSweepPoints, usesFemAirbox } from "../model/v3Helpers";

const SWEEPS = {
  none: { paramName: null, unit: null, points: [] },
  dt_fs: { paramName: "dt", unit: "fs", points: [40, 20, 10].map(value => ({ label: `${value}fs`, value })) },
  nx_grid: { paramName: "nx", unit: "cells", points: [8, 16, 32].map(value => ({ label: `nx=${value}`, value })) },
} as const;

export type SweepPreset = keyof typeof SWEEPS | "custom";

interface PlanSettings {
  readonly variants: readonly StudyVariantConfigRecord[];
  readonly airbox: FemAirboxConfig;
  readonly drafts: Partial<Record<AirboxField, string>>;
  readonly preset: SweepPreset;
  readonly custom: CustomSweep;
  readonly oracle: OracleSettings;
}

export function planSettings(variants: readonly StudyVariantConfigRecord[], requested: boolean, preset: SweepPreset = "none"): PlanSettings {
  return {
    variants, airbox: initialStudyAirbox(variants), drafts: {}, preset,
    custom: { name: "dt", unit: "fs", text: "40, 20, 10" },
    oracle: { requested, sweep: false, rerun: false },
  };
}

function withAirbox(settings: PlanSettings, patch: Partial<FemAirboxConfig>): PlanSettings {
  const airbox = { ...settings.airbox, ...patch };
  const variants = settings.variants.map(variant => usesFemAirbox(variant) ? {
    ...variant,
    spec: { ...variant.spec, fem_demag: airbox.boundary, fem_airbox: airbox },
  } : variant);
  return { ...settings, variants, airbox };
}

interface PlannerInputs {
  readonly initial: () => PlanSettings;
  readonly active: boolean;
  readonly studyPy: string;
  readonly reference: string | null;
  readonly requiresOracle: boolean;
  readonly scenarioId?: string;
}

interface PlanResult {
  readonly request: RenderVariantsRequest;
  readonly generation: number;
  readonly plan: RenderVariantsResponse | null;
  readonly error: string | null;
}

function describeError(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

/** Settings belong to a version, not to the identities of arrays returned by the latest polling response. */
export function useStudyPlanner({ initial, active, studyPy, reference, requiresOracle, scenarioId }: PlannerInputs) {
  const [defaults] = useState(initial);
  const [settings, setSettings] = useState(defaults);
  const { variants, airbox, drafts, preset, custom, oracle } = settings;
  const [generation, setGeneration] = useState(0);
  const [result, setResult] = useState<PlanResult | null>(null);
  const hasAirbox = variants.some(variant => variant.enabled && usesFemAirbox(variant));
  const fields: AirboxField[] = airbox.mode === "auto"
    ? ["hmax_nm", "field_atol", "field_rtol", "max_dofs"]
    : ["padding_factor", "hmax_nm", "hmin_nm", "growth_rate"];
  if (airbox.optimize !== "None") fields.push("optimize_iterations");
  const pendingEdit = hasAirbox && fields.some(field => drafts[field] != null);
  const invalidEdit = pendingEdit && fields.some(field => drafts[field] != null && airboxNumber(field, drafts[field]!).issue);
  const airboxIssue = !hasAirbox ? null : invalidEdit ? "Popraw oznaczone wartości Airbox."
    : airbox.mode === "manual" && (airbox.hmin_nm ?? 2) > airbox.hmax_nm
      ? "Wartość h_min nie może przekraczać h_max." : autoAirboxIssue(airbox);

  const sweep = useMemo(() => {
    if (preset !== "custom") return { ...SWEEPS[preset], issue: null };
    const points = parseCustomSweepPoints(custom.text, custom.unit);
    return { paramName: custom.name.trim(), unit: custom.unit.trim() || null, points, issue: sweepIssue(custom, points) };
  }, [preset, custom]);
  const request = useMemo<RenderVariantsRequest>(() => ({
    study_py: studyPy,
    reference_mx3: reference,
    variants,
    ...oracleOptions(oracle, reference != null, requiresOracle, sweep.points.length > 0),
    sweep_param_name: sweep.paramName,
    sweep_param_unit: sweep.unit,
    sweep_points: sweep.points,
  }), [studyPy, reference, variants, oracle, requiresOracle, sweep]);
  const blankScript = variants.find(v => v.enabled && v.override_script != null && !v.override_script.trim());
  const issue = airboxIssue ?? sweep.issue?.message ?? (
    blankScript ? `${blankScript.label} ma pusty skrypt. Uzupełnij kod lub przywróć wersję wygenerowaną.`
    : !studyPy.trim() ? "Uzupełnij skrypt Fullmaga przed wygenerowaniem wariantów."
    : reference != null && !reference.trim() ? "Uzupełnij pusty skrypt reference.mx3 w definicji badania."
    : (requiresOracle || request.include_mumax3_oracle) && !reference?.trim() ? "MuMax3 Oracle wymaga niepustego pliku reference.mx3."
    : !request.include_mumax3_oracle && !variants.some(v => v.enabled) ? "Wybierz przynajmniej jeden wariant albo włącz MuMax3 Oracle."
    : null
  );

  // Invalidate immediately on input change, including the debounce interval. Never authorize a stale queue.
  const readOnly = usePortalReadOnly();
  const enabled = !readOnly && active && !issue && !pendingEdit;
  const current = enabled && result?.request === request && result.generation === generation ? result : null;
  const plan = current?.plan ?? null;
  const pending = enabled && !current;
  useEffect(() => {
    if (!pending) return;
    let cancelled = false;
    const timer = setTimeout(async () => {
      try {
        const response = await testlabApi.renderStudyVariants(request, scenarioId);
        if (!cancelled) setResult({ request, generation, plan: response, error: null });
      } catch (error) {
        if (!cancelled) setResult({ request, generation, plan: null, error: describeError(error) });
      }
    }, 180);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [pending, request, scenarioId, generation]);

  async function recheck() {
    if (!plan) throw new Error(issue ?? "Poczekaj na aktualny plan symulacji.");
    const fresh = await testlabApi.renderStudyVariants(request, scenarioId);
    setResult({ request, generation, plan: fresh, error: null });
    if (!matchesStudyPreview(plan, fresh)) {
      throw new Error("Zmieniły się zadania do uruchomienia. Sprawdź nowy plan i ponów operację.");
    }
    return fresh;
  }

  function setNumber(field: AirboxField, raw: string) {
    setSettings(prev => ({ ...prev, drafts: { ...prev.drafts, [field]: raw } }));
  }
  function finishNumber(field: AirboxField, cancel = false) {
    setSettings(prev => {
      const raw = prev.drafts[field];
      if (raw == null) return prev;
      const parsed = airboxNumber(field, raw);
      if (parsed.issue && !cancel) return prev;
      const drafts = { ...prev.drafts };
      delete drafts[field];
      const next = { ...prev, drafts };
      if (cancel || parsed.value === (prev.airbox[field] ?? null)) return next;
      return withAirbox(next, { [field]: parsed.value });
    });
  }
  function patchVariant(id: string, patch: Partial<StudyVariantConfigRecord>) {
    setSettings(prev => ({ ...prev, variants: prev.variants.map(v => v.variant_id === id ? { ...v, ...patch } : v) }));
  }
  function applyIntegrator(integrator: LlgIntegratorChoice) {
    setSettings(prev => ({ ...prev, variants: prev.variants.map(v => v.spec.engine === "fullmag"
      ? { ...v, spec: { ...v.spec, integrator } } : v) }));
  }

  return {
    settings, hasAirbox, fields, requiresOracle, sweep, request, issue, pendingEdit,
    pending, plan, error: current?.error ?? null, recheck, dirty: settings !== defaults,
    refresh: () => setGeneration(value => value + 1),
    reset: (next = defaults) => setSettings(next),
    setOracle: (patch: Partial<OracleSettings>) => setSettings(prev => ({ ...prev, oracle: { ...prev.oracle, ...patch } })),
    setPreset: (value: SweepPreset) => setSettings(prev => ({ ...prev, preset: value })),
    setCustom: (patch: Partial<CustomSweep>) => setSettings(prev => ({ ...prev, custom: { ...prev.custom, ...patch } })),
    updateAirbox: (patch: Partial<FemAirboxConfig>) => setSettings(prev => withAirbox(prev, patch)),
    setNumber, finishNumber, patchVariant, applyIntegrator,
  };
}

export type StudyPlanner = ReturnType<typeof useStudyPlanner>;
