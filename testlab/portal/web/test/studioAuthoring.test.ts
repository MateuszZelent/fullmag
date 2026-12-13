import assert from "node:assert/strict";
import { test } from "node:test";
import { validateScenarioDraftInput, type ScenarioVersionRecord } from "@testlab/contracts";
import { inferEditorLanguageFromFilename, resolveFileFocus } from "../src/editor/fileSelection.ts";
import {
  buildDraftPayloadFromForm,
  createNeutralDraftState,
  createSubmissionKey,
  draftEntrypointSource,
  loadDraftFromVersion,
  updateDraftStep,
} from "../src/model/draftFormModel.ts";
import {
  buildAssertionsFromEditable,
  definitionAssertionsForVersion,
  refreshDefinitionCriteria,
  toEditableRows,
  updateEditableAssertion,
} from "../src/model/studyDefinitionDraft.ts";
import { buildNumericAssertionsFromMx3Expects } from "../src/model/v3Helpers.ts";

function packageVersion(mode: "ui" | "solver_headless"): ScenarioVersionRecord {
  const state = createNeutralDraftState(mode);
  const manifest = { ...buildDraftPayloadFromForm(state), inputs: [] };
  const entrypoint = mode === "ui" ? "scenario.spec.ts" : "scenario.py";
  return {
    ...manifest,
    version_id: "v1",
    manifest,
    entrypoint,
    package_files: ["scenario.yaml", entrypoint, "fixtures/input.txt", "custom/data.json"],
    watch_paths: ["app/**"],
    test_level: "e2e",
  } as unknown as ScenarioVersionRecord;
}

test("a retry after a transport error reuses the key only for the same request", () => {
  const key = createSubmissionKey();
  const first = key({ title: "Series 1" });
  assert.equal(first, key({ title: "Series 1" }));
  assert.notEqual(first, key({ title: "Series 2" }));
  assert.notEqual(key({ title: "Series 2" }), createSubmissionKey()({ title: "Series 2" }));
});

test("the editor uses TypeScript for Playwright and keeps Fullmag DSL limited to Python", () => {
  const paths = ["scenario.spec.ts", "views/Test.TSX", "page.mjs", "fixtures/raw.txt", "scenario.py", "reference.mx3", "scenario.yaml"];
  assert.deepEqual(paths.map(inferEditorLanguageFromFilename),
    ["typescript", "tsx", "javascript", "text", "python", "mx3", "yaml"]);
});

test("external file focus waits for package hydration and does not fall back to the default tab", () => {
  const focus = { kind: "file" as const, path: "fixtures/extra.txt" };
  const setup = { focus, entrypoint: "scenario.spec.ts", solver: false, supportsFem: false };
  assert.equal(resolveFileFocus({ ...setup, files: [] }), null);
  const files = ["scenario.yaml", "scenario.spec.ts", "reference.mx3", focus.path];
  assert.deepEqual(resolveFileFocus({ ...setup, files }), { layout: "files", file: focus.path });
  assert.deepEqual(resolveFileFocus({ ...setup, files, focus: { kind: "script_base" } }),
    { layout: "files", file: "scenario.spec.ts" });
  assert.equal(resolveFileFocus({ ...setup, files, focus: { kind: "script_fem" } }), null);
  assert.equal(resolveFileFocus({ ...setup, files, focus: { kind: "file", path: "gone" } }), null);
  const solver = { solver: true, supportsFem: true, files: ["scenario.py", "reference.mx3"], entrypoint: "scenario.py" };
  assert.deepEqual(resolveFileFocus({ ...solver, focus: { kind: "script_fdm" } }),
    { layout: "split", file: "reference.mx3", right: "scenario.py" });
});

for (const mode of ["ui", "solver_headless"] as const) {
  test(`versioning ${mode} keeps the executed entrypoint, nested files and classification`, async () => {
    const version = packageVersion(mode);
    const source = "  // modified by the author\r\n\r\n";
    const reads: string[] = [];
    const draft = await loadDraftFromVersion(version, "editor", async (versionId, path) => {
      assert.equal(versionId, "v1");
      reads.push(path);
      return { content: path === version.entrypoint ? source : path.endsWith("txt") ? "" : "{}" };
    });
    assert.deepEqual(reads.sort(), [version.entrypoint, "fixtures/input.txt", "custom/data.json"].sort());
    const next = buildDraftPayloadFromForm({ ...draft, title: "Nowa wersja" });
    assert.equal(next.entrypoint_source, source);
    assert.equal(next.author, "editor");
    assert.equal(next.test_level, version.test_level);
    assert.deepEqual(next.watch_paths, version.watch_paths);
    assert.deepEqual(next.package_files, { "fixtures/input.txt": "", "custom/data.json": "{}" });
    const edited = buildDraftPayloadFromForm({ ...draft, entrypointSource: "new code\n" });
    assert.equal(edited.entrypoint_source, "new code\n");
    assert.deepEqual(edited.package_files, next.package_files);
  });
}

test("a failed package read never yields a partial draft or generated fallback", async () => {
  const version = packageVersion("ui");
  await assert.rejects(loadDraftFromVersion(version, "editor", async (_, path) => {
    if (path === "fixtures/input.txt") throw new Error("Cannot read fixture");
    return { content: "ok" };
  }), /Cannot read fixture/);
  const missing = await loadDraftFromVersion({ ...version, package_files: ["scenario.yaml"] }, "editor",
    async () => { throw new Error("manifest should be regenerated"); });
  assert.equal(draftEntrypointSource(missing), "");
});

test("UI template emits matching Playwright steps and checks until manually edited", () => {
  const preset = createNeutralDraftState("ui", "interface_and_solver");
  const draft = updateDraftStep(preset, 0, { step_id: 'changed"step' });
  const source = draftEntrypointSource(draft);
  assert.ok(source.includes('await test.step("changed\\"step",'));
  assert.ok(source.includes('await page.getByTestId("run-solver-action").click()'));
  for (const row of preset.assertions) {
    assert.ok(source.includes(`await lab.check("${row.assertion_id}")`));
  }
  assert.equal(buildDraftPayloadFromForm(draft).entrypoint_source, source);
  const ui = createNeutralDraftState("ui");
  assert.ok(draftEntrypointSource(ui).includes('getByTestId("action-under-test")'));
  assert.equal(draftEntrypointSource({ ...ui, entrypointSource: "custom" }), "custom");
});

const expect = {
  line: 12, label: "mx", actual_expr: "m.average()[0]",
  observable_key: "mx_final", expected_value: 0.125, tolerance: 1e-5, unit: "1",
};
const imported = buildNumericAssertionsFromMx3Expects([expect], "s1");

test("UI row identity survives id edits and is never serialized", () => {
  const [first, second] = toEditableRows([...imported, ...imported]);
  const edited = updateEditableAssertion(first!, { assertion_id: "custom" });
  assert.ok(edited.rowKey);
  assert.notEqual(edited.rowKey, second!.rowKey);
  assert.equal(edited.rowKey, first!.rowKey);
  assert.ok(!("rowKey" in buildAssertionsFromEditable([edited])[0]!));
});

test("retranslation keeps manual tolerances on moved criteria and refreshes source data", () => {
  const [row] = toEditableRows(imported);
  const edited = updateEditableAssertion(row!, { assertion_id: "mine", atol: "1.5e-8", rtol: "0.001" });
  const solver = { kind: "solver.completed" as const, step_id: "s1", assertion_id: "solver" };
  const [manual] = toEditableRows([solver]);
  const incoming = buildNumericAssertionsFromMx3Expects([{ ...expect, line: 30, expected_value: 0.4 }], "s1");
  const [retained, refreshed] = refreshDefinitionCriteria([manual!, edited], "s1", incoming);
  assert.equal(retained, manual);
  assert.equal(refreshed!.rowKey, row!.rowKey);
  assert.equal(refreshed!.assertion_id, "mine");
  assert.equal(refreshed!.atol, "1.5e-8");
  assert.equal(refreshed!.rtol, "0.001");
  assert.equal(refreshed!.sourceLine, "30");
  assert.equal(refreshed!.expectedValue, "0.4");
  assert.deepEqual(refreshDefinitionCriteria([manual!, edited], "s1", []), [manual]);
});

test("retranslation follows new source tolerances until the user overrides them", () => {
  const [original] = refreshDefinitionCriteria([], "s1", imported);
  const incoming = buildNumericAssertionsFromMx3Expects([{ ...expect, tolerance: 0.004 }], "s1");
  assert.equal(refreshDefinitionCriteria([original!], "s1", incoming)[0]!.atol, "0.004");
  const edited = updateEditableAssertion(original!, { atol: "", rtol: "1e-4" });
  const [kept] = refreshDefinitionCriteria([edited], "s1", incoming);
  assert.equal(kept!.atol, "");
  assert.equal(kept!.rtol, "1e-4");
  assert.throws(() => buildAssertionsFromEditable([kept!]), /atol/);
});

test("a new expression cannot take an existing custom assertion ID", () => {
  const [original] = toEditableRows(imported);
  const edited = updateEditableAssertion(original!, { assertion_id: "my_final" });
  const incoming = buildNumericAssertionsFromMx3Expects([
    expect,
    { ...expect, line: 29, label: "my", observable_key: "my_final", actual_expr: "m.average()[1]" },
  ], "s1");
  const next = refreshDefinitionCriteria([edited], "s1", incoming);
  assert.equal(next[0]!.assertion_id, "my_final");
  assert.notEqual(next[1]!.assertion_id, "my_final");
});

test("generated solver code writes the declared result artifact and remains editable", () => {
  const draft = createNeutralDraftState("solver_headless");
  const source = draftEntrypointSource(draft);
  assert.match(source, /TESTLAB_OUTPUT_DIR/);
  assert.ok(source.includes(draft.assertions[1]!.actualArtifact));
  assert.equal(buildDraftPayloadFromForm({ ...draft, entrypointSource: "# custom\n" }).entrypoint_source, "# custom\n");
});

test("clearing a tolerance in a draft cannot silently request exact equality", () => {
  const draft = createNeutralDraftState("solver_headless");
  draft.assertions[1]!.atol = " ";
  draft.assertions[1]!.rtol = "";
  const result = validateScenarioDraftInput(buildDraftPayloadFromForm(draft));
  assert.equal(result.ok, false);
  assert.ok(result.errors.some(issue => issue.code === "INVALID_ATOL"));
  assert.ok(result.errors.some(issue => issue.code === "INVALID_RTOL"));
});

test("ambiguous matches never transfer custom tolerances to an unrelated expression", () => {
  const [row] = toEditableRows(imported);
  const edited = updateEditableAssertion(row!, { atol: "0.5" });
  const incoming = buildNumericAssertionsFromMx3Expects([expect, { ...expect, line: 15 }], "s1");
  const refreshed = refreshDefinitionCriteria([edited], "s1", incoming);
  assert.deepEqual(refreshed.map(r => Number(r.atol)), [1e-5, 1e-5]);
  assert.equal(new Set(refreshed.map(r => r.assertion_id)).size, 2);
});

test("a stale source blocks campaign saves for that version even before editing criteria", () => {
  const draft = {
    versionId: "v1", sourceCriteriaStale: true, assertionsDirty: false, assertionRows: toEditableRows(imported),
  };
  assert.throws(() => definitionAssertionsForVersion("v1", imported, draft), /reference\.mx3/);
  assert.equal(definitionAssertionsForVersion("v2", imported, draft), imported);
});
