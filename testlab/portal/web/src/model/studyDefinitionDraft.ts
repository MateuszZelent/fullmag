import type {
  Mx3TranslateResponse,
  NumericCloseAssertion,
  OracleReferenceResponse,
  ParityCloseAssertion,
  ScenarioAssertion,
} from "@testlab/contracts";

export interface EditableAssertionRow {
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
  readonly atol: string;
  readonly rtol: string;
  readonly unit: string;
  readonly sourceLine: string;
  readonly description: string;
  readonly raw: ScenarioAssertion;
}

export function isMx3DmiActive(mx3Source?: string | null): boolean {
  if (!mx3Source) return false;
  const cleaned = mx3Source.replace(
    /^\s*(?:Dind|Dbulk)\s*=\s*[+-]?0(?:\.0*)?(?:e[+-]?\d+)?\s*;?\s*(?:\/\/[^\n]*)?$/gim,
    "",
  );
  return /\b(?:(?:ext_(?:Inter|Scale))?D(?:ind|bulk)|Include)\b/i.test(cleaned);
}

export function toEditableRows(assertions: readonly ScenarioAssertion[]): EditableAssertionRow[] {
  return assertions.map((a) => {
    if (a.kind === "numeric.close") {
      return {
        assertion_id: a.assertion_id,
        step_id: a.step_id,
        kind: a.kind,
        artifact: a.actual.artifact,
        field: a.actual.field,
        referenceField: a.reference.field,
        referenceSha256: a.reference.sha256 ?? "",
        referenceSource: a.reference.source ?? "",
        oracleRunId: a.reference.oracle_run_id ?? "",
        oracleArtifactPath: a.reference.oracle_artifact_path ?? "",
        oracleArtifactSha256: a.reference.oracle_artifact_sha256 ?? "",
        expectedValue:
          a.expected_value !== null && a.expected_value !== undefined
            ? String(a.expected_value)
            : "",
        atol: String(a.atol),
        rtol: String(a.rtol),
        unit: a.unit,
        sourceLine: a.source_line ? String(a.source_line) : "",
        description: a.description ?? "",
        raw: a,
      };
    }
    if (a.kind === "parity.close") {
      return {
        assertion_id: a.assertion_id,
        step_id: a.step_id,
        kind: a.kind,
        artifact: a.actual.artifact,
        field: a.actual.field,
        referenceField: a.baseline.field,
        referenceSha256: "",
        baselineSource: a.baseline.source,
        expectedValue: "",
        atol: String(a.atol),
        rtol: String(a.rtol),
        unit: a.unit,
        sourceLine: a.source_line ? String(a.source_line) : "",
        description: a.description ?? "",
        raw: a,
      };
    }
    return {
      assertion_id: a.assertion_id,
      step_id: a.step_id,
      kind: a.kind,
      artifact: "",
      field: "",
      referenceField: "",
      referenceSha256: "",
      expectedValue: "",
      atol: "0",
      rtol: "0",
      unit: "1",
      sourceLine: "",
      description: a.description ?? "",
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
  readonly assertionRows: readonly EditableAssertionRow[];
  readonly translation: Mx3TranslateResponse | null;
}

export function retainedDefinitionRows(rows: readonly EditableAssertionRow[], stepId: string) {
  return rows.filter(
    (row) =>
      !(
        row.kind === "numeric.close" &&
        row.step_id === stepId &&
        row.sourceLine &&
        row.description.startsWith(`Wykryto z reference.mx3:${row.sourceLine} `)
      ),
  );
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

export function switchEditableRowKind(
  row: EditableAssertionRow,
  nextKind: "numeric.close" | "parity.close",
  oracleObservedValue?: number,
): EditableAssertionRow {
  if (row.kind === nextKind) return row;
  const field = row.field.trim() || "mx_final";
  const artifact = row.artifact.trim() || "observables.json";
  if (nextKind === "parity.close") {
    const baselineField = row.referenceField.trim() || field;
    const raw: ParityCloseAssertion = {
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
      : row.expectedValue.trim() || "0";
  const raw: NumericCloseAssertion = {
    assertion_id: row.assertion_id,
    step_id: row.step_id,
    kind: "numeric.close",
    actual: { artifact, field },
    reference: { field: row.referenceField.trim() || field },
    expected_value: Number(fallbackVal),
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
    expectedValue: fallbackVal,
    raw,
  };
}

export function appendOraclePresetRows(
  rows: readonly EditableAssertionRow[],
  preset: "m_average" | "energies",
  stepId: string,
  mx3Source?: string | null,
): EditableAssertionRow[] {
  const existingFields = new Set(
    rows
      .filter((r) => r.kind === "numeric.close" || r.kind === "parity.close")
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

export function applyOracleCalibrationSelection(
  rows: readonly EditableAssertionRow[],
  params: {
    readonly stepId: string;
    readonly mode: "parity" | "freeze";
    readonly selectedFields: readonly string[];
    readonly oracleRef: OracleReferenceResponse;
  },
): EditableAssertionRow[] {
  const selectedSet = new Set(params.selectedFields.map((f) => f.trim()).filter(Boolean));
  if (selectedSet.size === 0) return [...rows];

  const catalogByField = new Map(CALIBRATION_OBSERVABLE_CATALOG.map((c) => [c.field, c]));
  const existingIds = new Set(rows.map((r) => r.assertion_id.trim()));
  const touchedFields = new Set<string>();
  const ovfFile = params.oracleRef.ovf_summary?.file || "table.txt";
  const ovfSha = params.oracleRef.ovf_summary?.sha256 || "";
  const oracleRunId = params.oracleRef.lab_run_id || "";

  const updated = rows.map((row) => {
    if (row.kind !== "numeric.close" && row.kind !== "parity.close") return row;
    const field = row.field.trim();
    if (!selectedSet.has(field)) return row;
    const val = params.oracleRef.observables[field];
    touchedFields.add(field);
    if (params.mode === "parity") {
      return switchEditableRowKind(row, "parity.close");
    }
    if (typeof val !== "number" || !Number.isFinite(val)) return row;
    const asNumeric = switchEditableRowKind(row, "numeric.close", val);
    return {
      ...asNumeric,
      expectedValue: String(val),
      referenceSha256: "",
      referenceSource: "mumax3_oracle",
      oracleRunId,
      oracleArtifactPath: ovfFile,
      oracleArtifactSha256: ovfSha,
      description: `Zamrożono z MuMax3 Oracle (${oracleRunId || "cache"} · ${ovfFile})`,
    };
  });

  const additions: EditableAssertionRow[] = [];
  for (const field of params.selectedFields) {
    if (touchedFields.has(field)) continue;
    const val = params.oracleRef.observables[field];
    const meta = catalogByField.get(field) ?? {
      field,
      label: field,
      unit: field.startsWith("e_") ? "J" : "1",
      defaultAtol: field.startsWith("e_") ? "1e-24" : "0.001",
      defaultRtol: field.startsWith("e_") ? "0.01" : "0",
      isEnergy: field.startsWith("e_"),
    };
    const baseParity = createOracleParityRow({
      stepId: params.stepId,
      field,
      atol: meta.defaultAtol,
      rtol: meta.defaultRtol,
      unit: meta.unit,
      existingIds,
    });
    existingIds.add(baseParity.assertion_id);
    if (params.mode === "parity") {
      additions.push(baseParity);
    } else if (typeof val === "number" && Number.isFinite(val)) {
      const frozen = switchEditableRowKind(baseParity, "numeric.close", val);
      additions.push({
        ...frozen,
        expectedValue: String(val),
        referenceSha256: "",
        referenceSource: "mumax3_oracle",
        oracleRunId,
        oracleArtifactPath: ovfFile,
        oracleArtifactSha256: ovfSha,
        description: `Zamrożono z MuMax3 Oracle (${oracleRunId || "cache"} · ${ovfFile})`,
      });
    }
  }

  return [...updated, ...additions];
}

export function buildAssertionsFromEditable(rows: readonly EditableAssertionRow[]): ScenarioAssertion[] {
  return rows.map((row, i) => {
    const raw = row.raw;
    if (row.kind !== "numeric.close" && row.kind !== "parity.close") return raw;
    const fail = (message: string): never => {
      throw new Error(`Kryterium ${i + 1} (${row.assertion_id}): ${message}`);
    };
    const number = (text: string, label: string, nonnegative: boolean) => {
      const n = Number(text);
      if (!text.trim() || !Number.isFinite(n) || (nonnegative && n < 0)) {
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

export function definitionAssertionsForVersion(
  versionId: string,
  saved: readonly ScenarioAssertion[],
  draft?: Pick<StudyLiveScriptDraft, "versionId" | "assertionsDirty" | "assertionRows"> | null,
): readonly ScenarioAssertion[] {
  return draft?.versionId === versionId && draft.assertionsDirty
    ? buildAssertionsFromEditable(draft.assertionRows)
    : saved;
}
