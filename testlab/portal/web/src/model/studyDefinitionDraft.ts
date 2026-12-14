import type {
  Mx3TranslateResponse,
  NumericCloseAssertion,
  OracleReferenceResponse,
  ParityCloseAssertion,
  ScenarioAssertion,
} from "@testlab/contracts";

let nextRowId = 0;

function allocateEditableRowKey(): string {
  nextRowId += 1;
  return `arow_${String(nextRowId).padStart(6, "0")}`;
}

export interface EditableAssertionRow {
  /** React identity is independent of every editable cell, including the assertion ID. */
  readonly rowKey: string;
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: ScenarioAssertion["kind"];
  readonly artifact: string;
  readonly field: string;
  readonly referenceField: string;
  readonly referenceSha256: string;
  readonly referenceSource?: string;
  readonly baselineSource?: ParityCloseAssertion["baseline"]["source"];
  readonly oracleRunId?: string;
  readonly oracleArtifactPath?: string;
  readonly oracleArtifactSha256?: string;
  readonly expectedValue: string;
  readonly atol: string | number;
  /** Existing manifests can contain overrides without the original source tolerance. */
  readonly sourceAtol?: string | number;
  readonly rtol: string | number;
  readonly unit: string;
  readonly sourceLine: string;
  readonly description: string;
  readonly sourceOrigin?: "mx3_expect" | "manual";
  readonly staleFromMx3?: boolean;
  readonly raw: ScenarioAssertion;
}

export function isMx3DmiActive(mx3Source?: string | null): boolean {
  if (!mx3Source) return false;
  const cleaned = mx3Source.replace(
    /^\s*(?:Dind|Dbulk)\s*=\s*[+-]?0(?:\.0*)?(?:e[+-]?\d+)?\s*;?\s*(?:\/\/[^\n]*)?$/gim,
    "",
  );
  return /\b(?:(?:ext_(?:Inter|Scale))?D(?:ind|bulk)|Include|TableAddAs|TableAddVar)\b/i.test(cleaned);
}

export function createEditableAssertionRow(
  assertion: Partial<ScenarioAssertion> & {
    readonly assertion_id?: string;
    readonly step_id?: string;
    readonly kind?: ScenarioAssertion["kind"];
    readonly atol?: string | number;
    readonly rtol?: string | number;
    readonly unit?: string;
    readonly description?: string;
    readonly sourceOrigin?: "mx3_expect" | "manual";
    readonly staleFromMx3?: boolean;
  },
): EditableAssertionRow {
  const rowKey = allocateEditableRowKey();
  const kind: ScenarioAssertion["kind"] =
    assertion.kind ?? ("atol" in assertion || "rtol" in assertion ? "numeric.close" : "solver.completed");
  const assertion_id = assertion.assertion_id ?? `metric_${nextRowId}`;
  const step_id = assertion.step_id ?? "solve";
  const desc = assertion.description ?? "";

  if (kind === "numeric.close") {
    const num = assertion as Partial<NumericCloseAssertion> & {
      atol?: string | number;
      rtol?: string | number;
      sourceOrigin?: "mx3_expect" | "manual";
      staleFromMx3?: boolean;
    };
    const actual = num.actual ?? { artifact: "observables.json", field: assertion_id };
    const reference = num.reference ?? { field: actual.field };
    const atol = num.atol !== undefined ? num.atol : "0";
    const rtol = num.rtol !== undefined ? num.rtol : "0";
    const unit = num.unit ?? "1";
    const sourceLine = num.source_line ? String(num.source_line) : "";
    const inferredOrigin: "mx3_expect" | "manual" =
      num.sourceOrigin ??
      (sourceLine && desc.startsWith(`Wykryto z reference.mx3:${sourceLine} `) ? "mx3_expect" : "manual");
    const raw: NumericCloseAssertion = {
      assertion_id,
      step_id,
      kind: "numeric.close",
      actual,
      reference,
      ...(num.expected_value !== undefined && num.expected_value !== null
        ? { expected_value: num.expected_value }
        : {}),
      ...(num.norm ? { norm: num.norm } : {}),
      ...(num.source_line !== undefined ? { source_line: num.source_line } : {}),
      atol: Number(atol) || 0,
      rtol: Number(rtol) || 0,
      unit,
      ...(desc ? { description: desc } : {}),
    };
    return {
      rowKey,
      assertion_id,
      step_id,
      kind: "numeric.close",
      artifact: actual.artifact,
      field: actual.field,
      referenceField: reference.field,
      referenceSha256: reference.sha256 ?? "",
      referenceSource: reference.source ?? "",
      oracleRunId: reference.oracle_run_id ?? "",
      oracleArtifactPath: reference.oracle_artifact_path ?? "",
      oracleArtifactSha256: reference.oracle_artifact_sha256 ?? "",
      expectedValue:
        num.expected_value !== null && num.expected_value !== undefined
          ? String(num.expected_value)
          : "",
      atol,
      rtol,
      unit,
      sourceLine,
      description: desc,
      sourceOrigin: inferredOrigin,
      staleFromMx3: Boolean(num.staleFromMx3),
      raw,
    };
  }

  if (kind === "parity.close") {
    const par = assertion as Partial<ParityCloseAssertion> & {
      atol?: string | number;
      rtol?: string | number;
      sourceOrigin?: "mx3_expect" | "manual";
      staleFromMx3?: boolean;
    };
    const actual = par.actual ?? { artifact: "observables.json", field: assertion_id };
    const baseline = par.baseline ?? { source: "oracle_mumax3" as const, field: actual.field };
    const atol = par.atol !== undefined ? par.atol : "0";
    const rtol = par.rtol !== undefined ? par.rtol : "0";
    const unit = par.unit ?? "1";
    const raw: ParityCloseAssertion = {
      assertion_id,
      step_id,
      kind: "parity.close",
      actual,
      baseline,
      ...(par.norm ? { norm: par.norm } : {}),
      ...(par.source_line !== undefined ? { source_line: par.source_line } : {}),
      atol: Number(atol) || 0,
      rtol: Number(rtol) || 0,
      unit,
      ...(desc ? { description: desc } : {}),
    };
    return {
      rowKey,
      assertion_id,
      step_id,
      kind: "parity.close",
      artifact: actual.artifact,
      field: actual.field,
      referenceField: baseline.field,
      referenceSha256: "",
      baselineSource: baseline.source,
      expectedValue: "",
      atol,
      rtol,
      unit,
      sourceLine: par.source_line ? String(par.source_line) : "",
      description: desc,
      sourceOrigin: par.sourceOrigin ?? "manual",
      staleFromMx3: Boolean(par.staleFromMx3),
      raw,
    };
  }

  const raw = (assertion.kind ? assertion : { assertion_id, step_id, kind }) as ScenarioAssertion;
  return {
    rowKey,
    assertion_id,
    step_id,
    kind,
    artifact: "",
    field: "",
    referenceField: "",
    referenceSha256: "",
    expectedValue: "",
    atol: assertion.atol !== undefined ? assertion.atol : "0",
    rtol: assertion.rtol !== undefined ? assertion.rtol : "0",
    unit: assertion.unit ?? "1",
    sourceLine: "",
    description: desc,
    sourceOrigin: assertion.sourceOrigin ?? "manual",
    staleFromMx3: Boolean(assertion.staleFromMx3),
    raw,
  };
}

export function toEditableRows(assertions: readonly ScenarioAssertion[]): EditableAssertionRow[] {
  return assertions.map((a) => {
    const row = createEditableAssertionRow(a);
    return {
      ...row,
      atol: String(row.atol),
      rtol: String(row.rtol),
      raw: a,
    };
  });
}

export interface StudyLiveScriptDraft {
  readonly versionId: string;
  readonly mx3Source: string | null;
  readonly studyPy: string | null;
  readonly extraFiles?: Readonly<Record<string, string>>;
  readonly dirty: boolean;
  readonly dirtyFiles?: Readonly<Record<string, boolean>>;
  readonly assertionsDirty: boolean;
  readonly sourceCriteriaStale?: boolean;
  readonly criteriaSource?: string | null;
  readonly assertionRows: readonly EditableAssertionRow[];
  readonly translation: Mx3TranslateResponse | null;
}

export interface SavedOracleScript {
  readonly versionId: string;
  readonly content: string;
  readonly sha256: string;
}

export function savedOracleScriptSha(
  versionId: string,
  currentSource: string | undefined,
  saved: SavedOracleScript | null,
): string | null {
  return saved?.versionId === versionId && currentSource === saved.content &&
    /^[a-f0-9]{64}$/i.test(saved.sha256) ? saved.sha256 : null;
}

export function oracleReferenceForSource(
  response: OracleReferenceResponse | null,
  scope: { scenarioId: string; versionId: string; scriptSha256: string | null },
): OracleReferenceResponse | null {
  return scope.scriptSha256 && response?.scenario_id === scope.scenarioId &&
    response.version_id === scope.versionId && response.script_sha256 === scope.scriptSha256
    ? response : null;
}

export function oracleObservableArtifact(reference: OracleReferenceResponse | null) {
  const artifact = reference?.observable_artifact;
  return reference?.found && reference.lab_run_id && reference.attempt_id &&
    artifact?.path === "observables.json" && /^[a-f0-9]{64}$/i.test(artifact.sha256) ? artifact : null;
}

/** Stop polling at the first terminal snapshot and ignore any read completed after cleanup. */
export function watchOracleReference(
  read: () => Promise<OracleReferenceResponse>,
  receive: (result: OracleReferenceResponse) => void,
  onError: () => void,
): () => void {
  let active = true;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const refresh = async () => {
    try {
      const result = await read();
      if (!active) return;
      receive(result);
      if (!result.inflight_run) return;
    } catch {
      if (!active) return;
      onError();
    }
    timer = setTimeout(() => void refresh(), 3000);
  };
  void refresh();
  return () => { active = false; clearTimeout(timer); };
}

export function updateEditableAssertion(
  row: EditableAssertionRow,
  patch: Partial<EditableAssertionRow>,
): EditableAssertionRow {
  const updated = { ...row, ...patch, rowKey: row.rowKey };
  if ("field" in patch && row.kind === "parity.close" && row.referenceField === row.field) {
    return { ...updated, referenceField: updated.field };
  }
  if ("expectedValue" in patch && patch.expectedValue !== row.expectedValue) {
    return {
      ...updated,
      referenceSha256: "",
      ...(row.referenceSource === "mumax3_oracle" || row.oracleRunId ? {
        referenceSource: "", oracleRunId: "", oracleArtifactPath: "", oracleArtifactSha256: "",
        description: updated.description.startsWith("Zamrożono z MuMax3 Oracle (") ? "" : updated.description,
      } : {}),
    };
  }
  return updated;
}

function isMx3ExtractedRow(row: EditableAssertionRow, stepId?: string): boolean {
  if (row.sourceOrigin === "mx3_expect") {
    return stepId === undefined || !row.step_id || row.step_id === stepId;
  }
  if (row.sourceOrigin === "manual") return false;
  return Boolean(
    row.kind === "numeric.close" &&
      (stepId === undefined || row.step_id === stepId) &&
      row.sourceLine &&
      row.description.startsWith(`Wykryto z reference.mx3:${row.sourceLine} `),
  );
}

// Older packages can pin the same observables.json comparison on a dedicated
// verification step, without source_line. Preserve their identity and provenance.
function numericComparisonKey(row: EditableAssertionRow): string | undefined {
  if (row.kind !== "numeric.close" || row.raw.kind !== "numeric.close") return undefined;
  const numbers = [row.expectedValue, row.atol, row.rtol];
  if (numbers.some(value => !String(value).trim() || !Number.isFinite(Number(value)))) return undefined;
  return JSON.stringify([row.artifact, row.field, row.unit, row.raw.norm, ...numbers.map(Number)]);
}

export function applyMx3SourceEditToCriteria(
  existing: readonly EditableAssertionRow[],
  nextMx3Source: string,
  baselineMx3Source?: string | null,
): EditableAssertionRow[] {
  const isStale =
    baselineMx3Source !== undefined && baselineMx3Source !== null
      ? nextMx3Source !== baselineMx3Source
      : true;
  let changed = false;
  const next = existing.map((row) => {
    if (!isMx3ExtractedRow(row)) return row;
    if (Boolean(row.staleFromMx3) === isStale) return row;
    changed = true;
    return { ...row, staleFromMx3: isStale };
  });
  return changed ? next : [...existing];
}

export function retainedDefinitionRows(rows: readonly EditableAssertionRow[], stepId: string) {
  return rows.filter((row) => !isMx3ExtractedRow(row, stepId));
}

/** Only reattach edits to unambiguous expressions. Line numbers can shift after any source edit. */
export function refreshDefinitionCriteria(
  rows: readonly EditableAssertionRow[],
  stepId: string,
  incoming: readonly NumericCloseAssertion[],
): EditableAssertionRow[] {
  const retained = retainedDefinitionRows(rows, stepId);
  const manual = new Set(retained);
  const fresh = toEditableRows(incoming).map(row => ({ ...row, sourceAtol: row.atol }));
  const keyOf = (row: EditableAssertionRow) => JSON.stringify([
    row.raw.kind === "numeric.close" ? row.raw.actual.field : row.field,
    row.raw.kind === "numeric.close" ? row.raw.unit : row.unit,
    row.description.replace(/^Wykryto z reference\.mx3:\d+\s+/, ""),
  ]);
  const previous = new Map<string, EditableAssertionRow | null>();
  const counts = new Map<string, number>();
  for (const row of rows) {
    if (manual.has(row)) continue;
    const key = keyOf(row);
    previous.set(key, previous.has(key) ? null : row);
  }
  for (const row of fresh) {
    const key = keyOf(row);
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  const used = new Set(retained.map(row => row.assertion_id.trim()));
  const reused = new Set<string>();
  const independent = new Set(retained.map(numericComparisonKey));
  const refreshed = fresh.filter(row => {
    const key = numericComparisonKey(row);
    return key === undefined || !independent.has(key) || previous.has(keyOf(row));
  }).map(row => {
    const key = keyOf(row);
    const old = previous.get(key);
    if (!old || counts.get(key) !== 1 || old.raw.kind !== "numeric.close") return row;
    used.add(old.assertion_id.trim());
    reused.add(old.rowKey);
    const editedExpected = old.expectedValue !== String(old.raw.expected_value ?? "");
    const expectedValue = editedExpected ? old.expectedValue : row.expectedValue;
    // Keep an approved reference only while its value still matches this criterion.
    return {
      ...row,
      ...(expectedValue === old.expectedValue ? {
        referenceField: old.referenceField, referenceSha256: old.referenceSha256, referenceSource: old.referenceSource,
        oracleRunId: old.oracleRunId, oracleArtifactPath: old.oracleArtifactPath, oracleArtifactSha256: old.oracleArtifactSha256,
      } : {}),
      raw: row.raw.kind === "numeric.close" && old.raw.norm ? { ...row.raw, norm: old.raw.norm } : row.raw,
      rowKey: old.rowKey,
      assertion_id: old.assertion_id,
      expectedValue,
      field: old.field,
      artifact: old.artifact,
      unit: old.unit !== old.raw.unit ? old.unit : row.unit,
      atol: String(old.atol) === String(old.sourceAtol) ? row.atol : old.atol,
      rtol: old.rtol,
      sourceOrigin: "mx3_expect" as const,
      staleFromMx3: false,
    };
  });
  // User IDs take precedence over a newly generated ID with the same spelling.
  return [...retained, ...refreshed.map(row => {
    if (reused.has(row.rowKey)) return row;
    const assertion_id = used.has(row.assertion_id) ? allocateRowId(row.assertion_id, used) : row.assertion_id;
    used.add(assertion_id);
    return { ...row, assertion_id };
  })];
}

/** A line move is harmless. Dropping a row or changing its comparison needs explicit consent. */
export function replacedMx3Criteria(before: readonly EditableAssertionRow[], after: readonly EditableAssertionRow[]) {
  const byKey = new Map(after.map(row => [row.rowKey, row]));
  return before.filter(row => {
    const next = byKey.get(row.rowKey);
    return !next || row.expectedValue !== next.expectedValue || row.referenceSha256 !== next.referenceSha256
      || String(row.atol) !== String(next.atol) || String(row.rtol) !== String(next.rtol);
  }).map(row => row.assertion_id);
}

function allocateRowId(base: string, existingIds: ReadonlySet<string>): string {
  const clean = base.replace(/[^a-zA-Z0-9_-]+/g, "_").replace(/^_+|_+$/g, "") || "metric";
  if (!existingIds.has(clean)) return clean;
  let idx = 2;
  while (existingIds.has(`${clean}_${idx}`)) idx += 1;
  return `${clean}_${idx}`;
}

export function createOracleParityRow(params: {
  readonly stepId: string;
  readonly field: string;
  readonly baselineField?: string;
  readonly atol: string;
  readonly rtol: string;
  readonly unit: string;
  readonly description?: string;
  readonly existingIds: ReadonlySet<string>;
}): EditableAssertionRow {
  const assertionId = allocateRowId(params.field, params.existingIds);
  const baselineField = params.baselineField?.trim() || params.field;
  const desc = params.description ?? `Parytet ${params.field} względem MuMax3 Oracle`;
  const raw: ParityCloseAssertion = {
    assertion_id: assertionId,
    step_id: params.stepId,
    kind: "parity.close",
    actual: { artifact: "observables.json", field: params.field },
    baseline: { source: "oracle_mumax3", field: baselineField },
    atol: Number(params.atol) || 0,
    rtol: Number(params.rtol) || 0,
    unit: params.unit,
    description: desc,
  };
  return {
    rowKey: allocateEditableRowKey(),
    assertion_id: assertionId,
    step_id: params.stepId,
    kind: "parity.close",
    artifact: "observables.json",
    field: params.field,
    referenceField: baselineField,
    referenceSha256: "",
    baselineSource: "oracle_mumax3",
    expectedValue: "",
    atol: params.atol,
    rtol: params.rtol,
    unit: params.unit,
    sourceLine: "",
    description: desc,
    raw,
  };
}

export function editableParitySource(row: EditableAssertionRow): ParityCloseAssertion["baseline"]["source"] | null {
  if (row.kind !== "parity.close") return null;
  return row.baselineSource ?? (row.raw.kind === "parity.close" ? row.raw.baseline.source : "oracle_mumax3");
}

export function switchEditableRowKind(
  row: EditableAssertionRow,
  nextKind: "numeric.close" | "parity.close",
  oracleObservedValue?: number,
): EditableAssertionRow {
  if (row.kind === nextKind && (
    nextKind !== "parity.close" || (editableParitySource(row) === "oracle_mumax3" &&
      !(row.raw.kind === "parity.close" && row.raw.baseline.variant_id))
  )) return row;
  const field = row.field.trim();
  const artifact = row.artifact.trim();
  const metadata = row.raw.kind === "parity.close" || row.raw.kind === "numeric.close"
    ? { norm: row.raw.norm, source_line: row.raw.source_line } : {};
  if (nextKind === "parity.close") {
    const baselineField = row.referenceField.trim() || field;
    const raw: ParityCloseAssertion = {
      ...metadata,
      assertion_id: row.assertion_id,
      step_id: row.step_id,
      kind: "parity.close",
      actual: { artifact, field },
      baseline: { source: "oracle_mumax3", field: baselineField },
      atol: Number(row.atol) || 0,
      rtol: Number(row.rtol) || 0,
      unit: row.unit || "1",
      ...(row.description ? { description: row.description } : {}),
    };
    return {
      ...row,
      kind: "parity.close",
      artifact,
      field,
      referenceField: baselineField,
      baselineSource: "oracle_mumax3",
      referenceSha256: "",
      referenceSource: "",
      oracleRunId: "",
      oracleArtifactPath: "",
      oracleArtifactSha256: "",
      expectedValue: "",
      raw,
    };
  }
  const fallbackVal =
    oracleObservedValue !== undefined && Number.isFinite(oracleObservedValue)
      ? String(oracleObservedValue)
      : row.expectedValue.trim();
  const raw: NumericCloseAssertion = {
    ...metadata,
    assertion_id: row.assertion_id,
    step_id: row.step_id,
    kind: "numeric.close",
    actual: { artifact, field },
    reference: { field: row.referenceField.trim() || field },
    ...(fallbackVal ? { expected_value: Number(fallbackVal) } : {}),
    atol: Number(row.atol) || 0,
    rtol: Number(row.rtol) || 0,
    unit: row.unit || "1",
    ...(row.description ? { description: row.description } : {}),
  };
  return {
    ...row,
    kind: "numeric.close",
    artifact,
    field,
    referenceField: row.referenceField.trim() || field,
    baselineSource: undefined,
    referenceSource: "",
    expectedValue: fallbackVal,
    raw,
  };
}

function isCalibrationTarget(row: EditableAssertionRow, stepId: string): boolean {
  return (row.kind === "numeric.close" || row.kind === "parity.close") &&
    row.step_id === stepId && row.artifact.trim() === "observables.json" &&
    (!row.referenceField.trim() || row.referenceField.trim() === row.field.trim());
}

export function appendOraclePresetRows(
  rows: readonly EditableAssertionRow[],
  preset: "m_average" | "energies",
  stepId: string,
  mx3Source?: string | null,
): EditableAssertionRow[] {
  const existingFields = new Set(
    rows
      .filter((r) => isCalibrationTarget(r, stepId))
      .map((r) => r.field.trim()),
  );
  const existingIds = new Set(rows.map((r) => r.assertion_id.trim()));
  const dmiActive = isMx3DmiActive(mx3Source);
  const templates =
    preset === "m_average"
      ? [
          { field: "mx_final", atol: "0.001", rtol: "0", unit: "1", desc: "Średnia składowa <mx> względem MuMax3 Oracle" },
          { field: "my_final", atol: "0.001", rtol: "0", unit: "1", desc: "Średnia składowa <my> względem MuMax3 Oracle" },
          { field: "mz_final", atol: "0.001", rtol: "0", unit: "1", desc: "Średnia składowa <mz> względem MuMax3 Oracle" },
        ]
      : [
          { field: "e_total_final", atol: "1e-24", rtol: "0.01", unit: "J", desc: "Energia całkowita E_total względem MuMax3 Oracle" },
          {
            field: dmiActive ? "e_exch_final" : "e_ex_final",
            atol: "1e-24",
            rtol: "0.01",
            unit: "J",
            desc: dmiActive
              ? "Energia wymiany + DMI (E_exch) względem MuMax3 Oracle"
              : "Energia wymiany E_ex względem MuMax3 Oracle",
          },
          { field: "e_demag_final", atol: "1e-24", rtol: "0.01", unit: "J", desc: "Energia demagnetyzacji E_demag względem MuMax3 Oracle" },
        ];

  const added: EditableAssertionRow[] = [];
  for (const tpl of templates) {
    if (existingFields.has(tpl.field)) continue;
    const nextRow = createOracleParityRow({
      stepId,
      field: tpl.field,
      atol: tpl.atol,
      rtol: tpl.rtol,
      unit: tpl.unit,
      description: tpl.desc,
      existingIds,
    });
    existingIds.add(nextRow.assertion_id);
    existingFields.add(tpl.field);
    added.push(nextRow);
  }
  return [...rows, ...added];
}

export const CALIBRATION_OBSERVABLE_CATALOG: readonly {
  readonly field: string;
  readonly label: string;
  readonly unit: string;
  readonly defaultAtol: string;
  readonly defaultRtol: string;
  readonly isEnergy: boolean;
}[] = [
  { field: "mx_final", label: "<mx> (m.average()[0])", unit: "1", defaultAtol: "0.001", defaultRtol: "0", isEnergy: false },
  { field: "my_final", label: "<my> (m.average()[1])", unit: "1", defaultAtol: "0.001", defaultRtol: "0", isEnergy: false },
  { field: "mz_final", label: "<mz> (m.average()[2])", unit: "1", defaultAtol: "0.001", defaultRtol: "0", isEnergy: false },
  { field: "m_norm_final", label: "|<m>|", unit: "1", defaultAtol: "0.001", defaultRtol: "0", isEnergy: false },
  { field: "e_total_final", label: "E_total", unit: "J", defaultAtol: "1e-24", defaultRtol: "0.01", isEnergy: true },
  { field: "e_ex_final", label: "E_ex", unit: "J", defaultAtol: "1e-24", defaultRtol: "0.01", isEnergy: true },
  { field: "e_exch_final", label: "E_exch (z DMI)", unit: "J", defaultAtol: "1e-24", defaultRtol: "0.01", isEnergy: true },
  { field: "e_demag_final", label: "E_demag", unit: "J", defaultAtol: "1e-24", defaultRtol: "0.01", isEnergy: true },
  { field: "e_ani_final", label: "E_ani", unit: "J", defaultAtol: "1e-24", defaultRtol: "0.01", isEnergy: true },
  { field: "e_ext_final", label: "E_ext (Zeeman)", unit: "J", defaultAtol: "1e-24", defaultRtol: "0.01", isEnergy: true },
];

export function defaultSelectedCalibrationFields(
  observables: Readonly<Record<string, number>>,
  mx3Source?: string | null,
): string[] {
  const dmiActive = isMx3DmiActive(mx3Source);
  const selected: string[] = [];
  for (const item of CALIBRATION_OBSERVABLE_CATALOG) {
    if (item.field === "m_norm_final") continue;
    if (item.field === "e_ex_final" && dmiActive) continue;
    if (item.field === "e_exch_final" && !dmiActive && Object.hasOwn(observables, "e_ex_final")) {
      continue;
    }
    const val = observables[item.field];
    if (typeof val !== "number" || !Number.isFinite(val)) continue;
    if (item.isEnergy && Math.abs(val) <= 1e-30) continue;
    selected.push(item.field);
  }
  return selected;
}

export function freezeOracleRow(row: EditableAssertionRow, oracleRef: OracleReferenceResponse, field: string): EditableAssertionRow {
  const artifact = oracleObservableArtifact(oracleRef);
  const measured = oracleRef.observables[field];
  if (!artifact || !oracleRef.lab_run_id || typeof measured !== "number" || !Number.isFinite(measured)) {
    throw new Error("Brak wartości w potwierdzonym artefakcie observables.json tej próby MuMax3.");
  }
  return {
    ...switchEditableRowKind(row, "numeric.close", measured),
    expectedValue: String(measured),
    referenceField: field,
    referenceSha256: "",
    referenceSource: "mumax3_oracle",
    oracleRunId: oracleRef.lab_run_id,
    oracleArtifactPath: artifact.path,
    oracleArtifactSha256: artifact.sha256,
    description: `Zamrożono z MuMax3 Oracle (${oracleRef.lab_run_id} · ${artifact.path})`,
  };
}

export function applyOracleCalibrationSelection(
  rows: readonly EditableAssertionRow[],
  params: {
    readonly stepId: string;
    readonly mode: "parity" | "freeze";
    readonly selectedFields: readonly string[];
    readonly oracleRef: OracleReferenceResponse;
  },
): EditableAssertionRow[] {
  const { stepId, oracleRef, mode } = params;
  if (!oracleRef.found) return [...rows];
  const remaining = new Set(params.selectedFields.filter((field) =>
    Object.hasOwn(oracleRef.observables, field) && Number.isFinite(oracleRef.observables[field])));
  if (!remaining.size) return [...rows];
  const selected = new Set(remaining);
  const existingIds = new Set(rows.map((row) => row.assertion_id.trim()));
  const apply = (row: EditableAssertionRow, field: string) => mode === "freeze"
    ? freezeOracleRow(row, oracleRef, field)
    : switchEditableRowKind(row, "parity.close");

  const updated = rows.map((row) => {
    const field = row.field.trim();
    if (!isCalibrationTarget(row, stepId) || !selected.has(field)) return row;
    remaining.delete(field);
    return apply(row, field);
  });
  for (const field of remaining) {
    const meta = CALIBRATION_OBSERVABLE_CATALOG.find((item) => item.field === field);
    if (!meta) continue;
    const row = createOracleParityRow({
      stepId, field, atol: meta.defaultAtol, rtol: meta.defaultRtol, unit: meta.unit, existingIds,
    });
    existingIds.add(row.assertion_id);
    updated.push(apply(row, field));
  }
  return updated;
}

export function buildAssertionsFromEditable(rows: readonly EditableAssertionRow[]): ScenarioAssertion[] {
  return rows.map((row, i) => {
    const raw = row.raw;
    if (row.kind !== "numeric.close" && row.kind !== "parity.close") return raw;
    const fail = (message: string): never => {
      throw new Error(`Kryterium ${i + 1} (${row.assertion_id}): ${message}`);
    };
    const number = (text: string | number, label: string, nonnegative: boolean) => {
      const str = String(text);
      const n = Number(str);
      if (!str.trim() || !Number.isFinite(n) || (nonnegative && n < 0)) {
        return fail(`Podaj ${nonnegative ? "nieujemną " : ""}skończoną liczbę w polu ${label}.`);
      }
      return n;
    };
    const assertion_id = row.assertion_id.trim();
    const actual = { artifact: row.artifact.trim(), field: row.field.trim() };
    const unit = row.unit.trim();
    if (!assertion_id || !actual.artifact || !actual.field || !unit) {
      return fail("Uzupełnij identyfikator, artefakt, obserwablę i jednostkę.");
    }
    const atol = number(row.atol, "atol", true);
    const rtol = number(row.rtol, "rtol", true);
    const desc = row.description.trim();

    if (row.kind === "parity.close") {
      const existingBaseline = raw.kind === "parity.close" ? raw.baseline : undefined;
      const source = row.baselineSource ?? existingBaseline?.source ?? "oracle_mumax3";
      const baselineField = row.referenceField.trim() || actual.field;
      return {
        assertion_id,
        step_id: row.step_id,
        kind: "parity.close",
        actual,
        baseline: {
          source,
          ...(existingBaseline?.variant_id ? { variant_id: existingBaseline.variant_id } : {}),
          field: baselineField,
        },
        ...(raw.kind === "parity.close" && raw.norm ? { norm: raw.norm } : {}),
        ...(raw.kind === "parity.close" && raw.source_line != null
          ? { source_line: raw.source_line }
          : {}),
        unit,
        atol,
        rtol,
        ...(desc ? { description: desc } : {}),
      };
    }

    const sha = row.referenceSha256.trim();
    if (!row.expectedValue.trim() && !sha) {
      return fail("Podaj wartość oczekiwaną lub przypiętą referencję.");
    }
    const prevRef = raw.kind === "numeric.close" ? raw.reference : undefined;
    const {
      sha256: _oldSha,
      oracle_run_id: _oldOracleRun,
      oracle_artifact_path: _oldArtPath,
      oracle_artifact_sha256: _oldArtSha,
      source: _oldSource,
      ...restRef
    } = prevRef ?? { field: actual.field };
    const refSource = (row.referenceSource ?? prevRef?.source ?? "").trim();
    const oracleRunId = (row.oracleRunId ?? "").trim();
    const oracleArtPath = (row.oracleArtifactPath ?? "").trim();
    const oracleArtSha = (row.oracleArtifactSha256 ?? "").trim();

    return {
      assertion_id,
      step_id: row.step_id,
      kind: "numeric.close",
      actual,
      reference: {
        ...restRef,
        field: row.referenceField.trim() || actual.field,
        ...(sha ? { sha256: sha } : {}),
        ...(refSource ? { source: refSource } : {}),
        ...(oracleRunId ? { oracle_run_id: oracleRunId } : {}),
        ...(oracleArtPath ? { oracle_artifact_path: oracleArtPath } : {}),
        ...(oracleArtSha ? { oracle_artifact_sha256: oracleArtSha } : {}),
      },
      ...(row.expectedValue.trim()
        ? { expected_value: number(row.expectedValue, "wartość oczekiwana", false) }
        : {}),
      ...(raw.kind === "numeric.close" && raw.norm ? { norm: raw.norm } : {}),
      ...(raw.kind === "numeric.close" && raw.source_line != null
        ? { source_line: raw.source_line }
        : {}),
      unit,
      atol,
      rtol,
      ...(desc ? { description: desc } : {}),
    };
  });
}

export function definitionAssertionCounts(
  versionId: string,
  saved: readonly ScenarioAssertion[],
  draft?: Pick<StudyLiveScriptDraft, "versionId" | "assertionsDirty" | "assertionRows"> | null,
) {
  // A draft may have a partially typed tolerance. Summaries must not parse it.
  const rows = draft?.versionId === versionId && draft.assertionsDirty ? draft.assertionRows : saved;
  const counts = { total: rows.length, completion: 0, numeric: 0, parity: 0, oracle: 0 };
  for (const row of rows) {
    if (row.kind === "solver.completed") counts.completion++;
    if (row.kind === "numeric.close") counts.numeric++;
    if (row.kind === "parity.close") {
      counts.parity++;
      const source = "raw" in row ? editableParitySource(row) : row.baseline.source;
      if (source === "oracle_mumax3") counts.oracle++;
    }
    if (row.kind === "series.close" || row.kind === "field3d.close") {
      const source =
        "raw" in row
          ? row.raw.kind === "series.close" || row.raw.kind === "field3d.close"
            ? row.raw.baseline_source
            : ""
          : row.baseline_source;
      if (source === "oracle_mumax3") counts.oracle++;
    }
  }
  return counts;
}

export function definitionRequiresOracle(
  versionId: string,
  saved: readonly ScenarioAssertion[],
  draft?: Pick<StudyLiveScriptDraft, "versionId" | "assertionsDirty" | "assertionRows"> | null,
): boolean {
  return definitionAssertionCounts(versionId, saved, draft).oracle > 0;
}

export function definitionAssertionsForVersion(
  versionId: string,
  saved: readonly ScenarioAssertion[],
  draft?: Pick<StudyLiveScriptDraft, "versionId" | "assertionsDirty" | "assertionRows" | "sourceCriteriaStale"> | null,
): readonly ScenarioAssertion[] {
  if (draft?.versionId === versionId && draft.sourceCriteriaStale) {
    throw new Error("Po zmianie reference.mx3 odśwież kryteria w definicji badania.");
  }
  return draft?.versionId === versionId && draft.assertionsDirty
    ? buildAssertionsFromEditable(draft.assertionRows)
    : saved;
}
