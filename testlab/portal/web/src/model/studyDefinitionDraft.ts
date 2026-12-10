import type { Mx3TranslateResponse, ScenarioAssertion } from "@testlab/contracts";

export interface EditableAssertionRow {
  readonly assertion_id: string;
  readonly step_id: string;
  readonly kind: ScenarioAssertion["kind"];
  readonly artifact: string;
  readonly field: string;
  readonly referenceField: string;
  readonly referenceSha256: string;
  readonly expectedValue: string;
  readonly atol: string;
  readonly rtol: string;
  readonly unit: string;
  readonly sourceLine: string;
  readonly description: string;
  readonly raw: ScenarioAssertion;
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
  return rows.filter(row => !(
    row.kind === "numeric.close" && row.step_id === stepId && row.sourceLine &&
    row.description.startsWith(`Wykryto z reference.mx3:${row.sourceLine} `)
  ));
}

export function buildAssertionsFromEditable(rows: readonly EditableAssertionRow[]): ScenarioAssertion[] {
  return rows.map((row, i) => {
    const raw = row.raw;
    if (raw.kind !== "numeric.close" && raw.kind !== "parity.close") return raw;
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
    const common = {
      assertion_id, actual, unit,
      atol: number(row.atol, "atol", true),
      rtol: number(row.rtol, "rtol", true),
    };
    if (raw.kind === "parity.close") return { ...raw, ...common };
    const sha = row.referenceSha256.trim();
    if (!row.expectedValue.trim() && !sha) {
      return fail("Podaj wartość oczekiwaną lub przypiętą referencję.");
    }
    const { expected_value: _oldExpected, ...original } = raw;
    const { sha256: _oldSha, ...reference } = raw.reference;
    return {
      ...original,
      ...common,
      reference: { ...reference, field: row.referenceField.trim() || actual.field, ...(sha ? { sha256: sha } : {}) },
      ...(row.expectedValue.trim() ? { expected_value: number(row.expectedValue, "wartość oczekiwana", false) } : {}),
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
