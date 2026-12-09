import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Columns2,
  FileCode2,
  Files,
  FlaskConical,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Trash2,
  Wand2,
  XCircle,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type {
  DraftCriteriaEvalResponse,
  LabRunRecord,
  Mx3TranslateResponse,
  NumericCloseAssertion,
  ScenarioAssertion,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import { inferEditorLanguageFromFilename } from "../editor/cmLanguages";
import { formatScientific } from "../model/v3Helpers";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import type { StudyLiveScriptDraft } from "./StudyVariantsCampaignTab";

export interface StudyDefinitionTabProps {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly recentRuns: readonly LabRunRecord[];
  readonly onVersionCreated: (updated: ScenarioDetailRecord, newVersionId: string) => void;
  readonly onDraftScriptsChange?: (draft: StudyLiveScriptDraft) => void;
  readonly onProceedToVariants?: () => void;
}

interface EditableAssertionRow {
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

function toEditableRows(assertions: readonly ScenarioAssertion[]): EditableAssertionRow[] {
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

function buildAssertionsFromEditable(rows: readonly EditableAssertionRow[]): ScenarioAssertion[] {
  return rows.map((row) => {
    if (row.kind === "numeric.close") {
      const expNum = row.expectedValue.trim() !== "" ? Number(row.expectedValue) : null;
      const srcLine = row.sourceLine.trim() !== "" ? Number(row.sourceLine) : null;
      const out: NumericCloseAssertion = {
        assertion_id: row.assertion_id.trim() || "metric_check",
        step_id: row.step_id.trim() || "s1",
        kind: "numeric.close",
        actual: {
          artifact: row.artifact.trim() || "observables.json",
          field: row.field.trim() || "value",
        },
        reference: {
          ...(row.referenceSha256.trim() ? { sha256: row.referenceSha256.trim() } : {}),
          field: row.referenceField.trim() || row.field.trim() || "value",
        },
        ...(expNum !== null && Number.isFinite(expNum) ? { expected_value: expNum } : {}),
        ...(srcLine !== null && Number.isFinite(srcLine) ? { source_line: srcLine } : {}),
        atol: Number(row.atol) || 0,
        rtol: Number(row.rtol) || 0,
        unit: row.unit.trim() || "1",
        ...(row.description.trim() ? { description: row.description.trim() } : {}),
      };
      return out;
    }
    if (row.kind === "parity.close" && row.raw.kind === "parity.close") {
      return {
        ...row.raw,
        assertion_id: row.assertion_id.trim() || row.raw.assertion_id,
        actual: {
          artifact: row.artifact.trim() || row.raw.actual.artifact,
          field: row.field.trim() || row.raw.actual.field,
        },
        atol: Number(row.atol) || 0,
        rtol: Number(row.rtol) || 0,
        unit: row.unit.trim() || row.raw.unit,
      };
    }
    return row.raw;
  });
}

export function StudyDefinitionTab(props: StudyDefinitionTabProps) {
  const { scenario, version } = props;
  const [filesState, setFilesState] = useState<{ versionId: string; files: string[] }>({
    versionId: "",
    files: [],
  });
  const [activeFile, setActiveFile] = useState<string>("");
  const [fileContents, setFileContents] = useState<Record<string, string>>({});
  const [dirtyFiles, setDirtyFiles] = useState<Record<string, boolean>>({});
  const [loadingFile, setLoadingFile] = useState(false);
  const [reloadTick, setReloadTick] = useState(0);
  const loadedFilesRef = useRef<Set<string>>(new Set());

  const [assertionRows, setAssertionRows] = useState<EditableAssertionRow[]>(() =>
    toEditableRows(version.manifest.assertions),
  );
  const [assertionsDirty, setAssertionsDirty] = useState(false);

  // Dry-run draft criteria evaluator state
  const [dryRunLabRunId, setDryRunLabRunId] = useState<string>("");
  const [evaluatingDry, setEvaluatingDry] = useState(false);
  const [dryResult, setDryResult] = useState<DraftCriteriaEvalResponse | null>(null);

  // Save new version state
  const [savingVersion, setSavingVersion] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  // Side-by-side .mx3 -> Fullmag translator state
  const [editorLayout, setEditorLayout] = useState<"split" | "files">(() =>
    version.source_kind === "mx3" || (version.package_files ?? []).includes("reference.mx3")
      ? "split"
      : "files",
  );
  const [translating, setTranslating] = useState(false);
  const [liveTranslation, setLiveTranslation] = useState<Mx3TranslateResponse | null>(null);

  const onDraftScriptsChangeRef = useRef(props.onDraftScriptsChange);
  onDraftScriptsChangeRef.current = props.onDraftScriptsChange;

  const files = filesState.versionId === version.version_id ? filesState.files : [];
  const hasMx3File =
    version.source_kind === "mx3" ||
    files.includes("reference.mx3") ||
    fileContents["reference.mx3"] !== undefined;

  useEffect(() => {
    let cancelled = false;
    loadedFilesRef.current = new Set();
    setFilesState({ versionId: "", files: [] });
    setActiveFile("");
    setFileContents({});
    setDirtyFiles({});
    setLoadingFile(false);
    setAssertionRows(toEditableRows(version.manifest.assertions));
    setAssertionsDirty(false);
    setDryResult(null);
    setStatusMessage(null);
    setErrorMessage(null);
    setLiveTranslation(null);
    setEditorLayout(
      version.source_kind === "mx3" || (version.package_files ?? []).includes("reference.mx3")
        ? "split"
        : "files",
    );

    void testlabApi
      .listVersionFiles(version.version_id)
      .then(async (list) => {
        if (cancelled) return;
        setFilesState({ versionId: version.version_id, files: list });
        const hasMx3InPkg = list.includes("reference.mx3");
        if (hasMx3InPkg) {
          setEditorLayout("split");
        }
        const preferred =
          list.find((f) => f === "reference.mx3") ??
          list.find((f) => f === version.entrypoint) ??
          list[0] ??
          "";
        setActiveFile(preferred);

        // Preload both reference.mx3 and scenario.py in parallel so side-by-side editor is instant.
        const preloadPaths = Array.from(
          new Set(
            [
              hasMx3InPkg ? "reference.mx3" : null,
              list.includes(version.entrypoint) ? version.entrypoint : null,
            ].filter((p): p is string => Boolean(p)),
          ),
        );
        if (preloadPaths.length > 0) {
          setLoadingFile(true);
          try {
            const loadedPairs = await Promise.all(
              preloadPaths.map(async (p) => {
                const res = await testlabApi.readVersionFile(version.version_id, p);
                return [p, res.content] as const;
              }),
            );
            if (!cancelled) {
              const nextMap: Record<string, string> = {};
              for (const [p, content] of loadedPairs) {
                loadedFilesRef.current.add(`${version.version_id}::${p}`);
                nextMap[p] = content;
              }
              setFileContents((prev) => ({ ...prev, ...nextMap }));
            }
          } finally {
            if (!cancelled) setLoadingFile(false);
          }
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setErrorMessage(err instanceof Error ? err.message : String(err));
        }
      });

    return () => {
      cancelled = true;
    };
  }, [scenario.scenario_id, version.version_id, version.entrypoint, version.manifest.assertions, version.source_kind, version.package_files, reloadTick]);

  // Propagate live edited/translated scripts to Tab 2 (StudyVariantsCampaignTab)
  useEffect(() => {
    if (filesState.versionId !== version.version_id) return;
    const py = fileContents[version.entrypoint];
    const mx3 = fileContents["reference.mx3"];
    const dirty = Boolean(dirtyFiles[version.entrypoint] || dirtyFiles["reference.mx3"]);
    if (py !== undefined || mx3 !== undefined) {
      onDraftScriptsChangeRef.current?.({
        versionId: version.version_id,
        mx3Source: mx3 ?? null,
        studyPy: py ?? null,
        dirty,
      });
    }
  }, [fileContents, dirtyFiles, filesState.versionId, version.version_id, version.entrypoint]);

  useEffect(() => {
    if (!activeFile) return;
    if (filesState.versionId !== version.version_id) return;
    if (!filesState.files.includes(activeFile)) return;
    const cacheKey = `${version.version_id}::${activeFile}`;
    if (loadedFilesRef.current.has(cacheKey)) return;

    let cancelled = false;
    setLoadingFile(true);
    void testlabApi
      .readVersionFile(version.version_id, activeFile)
      .then((res) => {
        if (!cancelled) {
          loadedFilesRef.current.add(cacheKey);
          setFileContents((prev) => ({ ...prev, [activeFile]: res.content }));
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setErrorMessage(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => {
        if (!cancelled) setLoadingFile(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeFile, filesState.versionId, filesState.files, version.version_id, reloadTick]);

  useEffect(() => {
    const scenarioRuns = props.recentRuns.filter((r) => r.scenario_id === scenario.scenario_id);
    setDryRunLabRunId((prev) => {
      if (prev && scenarioRuns.some((r) => r.lab_run_id === prev)) {
        return prev;
      }
      return scenarioRuns[0]?.lab_run_id ?? "";
    });
  }, [props.recentRuns, scenario.scenario_id]);

  const handleEditFile = (relPath: string, nextText: string) => {
    if (!relPath || relPath === "scenario.yaml") return;
    setFileContents((prev) => ({ ...prev, [relPath]: nextText }));
    setDirtyFiles((prev) => ({ ...prev, [relPath]: true }));
  };

  const handleEditActiveFile = (nextText: string) => {
    handleEditFile(activeFile, nextText);
  };

  const handleTranslateMx3 = async () => {
    const mx3 = (fileContents["reference.mx3"] ?? "").trim();
    if (!mx3) {
      setErrorMessage("Brak kodu MuMax3 w pliku reference.mx3 do przetłumaczenia.");
      return;
    }
    setTranslating(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      const result = await testlabApi.translateMx3(fileContents["reference.mx3"] ?? "");
      setLiveTranslation(result);
      setFileContents((prev) => ({ ...prev, [version.entrypoint]: result.study_py }));
      setDirtyFiles((prev) => ({ ...prev, [version.entrypoint]: true }));
      setStatusMessage(
        `Przetłumaczono reference.mx3 → ${version.entrypoint} (etapów: ${result.stages_detected}${
          result.detected_grid ? `, siatka ${result.detected_grid.join("×")}` : ""
        }). Przejdź do zakładki „2. Warianty FDM/FEM i start”, aby wygenerować skrypty FDM/FEM i uruchomić kampanię.`,
      );
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setTranslating(false);
    }
  };

  const handleApplyExtractedExpects = () => {
    if (!liveTranslation || liveTranslation.extracted_expects.length === 0) return;
    const stepId = version.manifest.steps[0]?.step_id ?? "run_study";
    const newAssertions: NumericCloseAssertion[] = liveTranslation.extracted_expects.map((ex, i) => {
      const cleanKey = ex.label.replace(/[^a-zA-Z0-9_]/g, "_").replace(/^_+/, "") || `expect_${i + 1}`;
      return {
        assertion_id: cleanKey,
        step_id: stepId,
        kind: "numeric.close",
        actual: { artifact: "observables.json", field: cleanKey },
        reference: { field: cleanKey },
        expected_value: ex.expected_value ?? 0,
        atol: ex.tolerance ?? 1e-6,
        rtol: 0,
        unit: "1",
        source_line: ex.line,
        description: `Wykryto z reference.mx3:${ex.line} expect("${ex.label}", ${ex.actual_expr})`,
      };
    });
    setAssertionRows((prev) => {
      const nonMatching = prev.filter(
        (r) => !newAssertions.some((na) => na.assertion_id === r.assertion_id),
      );
      return [...nonMatching, ...toEditableRows(newAssertions)];
    });
    setAssertionsDirty(true);
    setStatusMessage(`Zaktualizowano tabelę kryteriów na podstawie ${newAssertions.length} wywołań expect() z reference.mx3.`);
  };

  const handleUpdateAssertion = (idx: number, patch: Partial<EditableAssertionRow>) => {
    setAssertionRows((prev) =>
      prev.map((r, i) => {
        if (i !== idx) return r;
        const next: EditableAssertionRow = { ...r, ...patch };
        if ("expectedValue" in patch) {
          return { ...next, referenceSha256: "" };
        }
        return next;
      }),
    );
    setAssertionsDirty(true);
  };

  const handleAddNumericAssertion = () => {
    const stepId = version.manifest.steps[0]?.step_id ?? "s1";
    const id = `metric_${assertionRows.length + 1}`;
    const nextRaw: NumericCloseAssertion = {
      assertion_id: id,
      step_id: stepId,
      kind: "numeric.close",
      actual: { artifact: "observables.json", field: "mz_final" },
      reference: { field: "mz_final" },
      expected_value: 0,
      atol: 1e-4,
      rtol: 1e-4,
      unit: "1",
    };
    setAssertionRows((prev) => [...prev, ...toEditableRows([nextRaw])]);
    setAssertionsDirty(true);
  };

  const handleRemoveAssertion = (idx: number) => {
    setAssertionRows((prev) => prev.filter((_, i) => i !== idx));
    setAssertionsDirty(true);
  };

  const handleEvaluateDryRun = async () => {
    if (!dryRunLabRunId) return;
    setEvaluatingDry(true);
    setErrorMessage(null);
    try {
      const built = buildAssertionsFromEditable(assertionRows);
      const res = await testlabApi.evaluateDraftCriteria(scenario.scenario_id, {
        lab_run_id: dryRunLabRunId,
        assertions: built,
      });
      setDryResult(res);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setEvaluatingDry(false);
    }
  };

  const handleSaveNewVersion = async () => {
    setSavingVersion(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      // Fetch all existing package files + any newly edited/attached files so nothing is lost in v(N+1)
      const allKnownFiles = Array.from(new Set([...files, ...Object.keys(fileContents)]));
      const fullFiles: Record<string, string> = {};
      for (const f of allKnownFiles) {
        if (f === "scenario.yaml") continue;
        if (fileContents[f] !== undefined) {
          fullFiles[f] = fileContents[f]!;
        } else {
          const loaded = await testlabApi.readVersionFile(version.version_id, f);
          fullFiles[f] = loaded.content;
        }
      }
      const entrySource = fullFiles[version.entrypoint] ?? undefined;
      const builtAssertions = buildAssertionsFromEditable(assertionRows);

      const res = await testlabApi.createScenarioVersion(scenario.scenario_id, {
        title: version.manifest.title,
        goal: version.goal,
        mode: version.mode,
        ...(version.mode === "ui" && version.ui_scope ? { ui_scope: version.ui_scope } : {}),
        target: version.target,
        profile: version.profile,
        timeout_s: version.timeout_s,
        inputs: version.manifest.inputs,
        steps: version.manifest.steps,
        assertions: builtAssertions,
        entrypoint_source: entrySource,
        package_files: fullFiles,
        source_kind: fullFiles["reference.mx3"] ? "mx3" : (version.source_kind ?? undefined),
        study_family: version.study_family ?? null,
        default_variants: version.default_variants,
        fidelity_diagnostics: liveTranslation?.diagnostics ?? version.fidelity_diagnostics,
        test_level: version.test_level,
        purposes: version.purposes,
        product_area: version.product_area,
        evidence_tier: version.evidence_tier,
        execution_adapter: version.execution_adapter,
        requested_lane: version.requested_lane,
        watch_paths: version.watch_paths,
      });
      setDirtyFiles({});
      setAssertionsDirty(false);
      setStatusMessage(`Zapisano nową rewizję pakietu: ${res.latest_version_id}`);
      props.onVersionCreated(res, res.latest_version_id);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setSavingVersion(false);
    }
  };

  const hasAnyUnsaved = assertionsDirty || Object.values(dirtyFiles).some(Boolean);
  const scenarioRuns = props.recentRuns.filter((r) => r.scenario_id === scenario.scenario_id);

  return (
    <div className="tl-definition-workspace" data-testid="study-definition-tab">
      {errorMessage ? (
        <div className="tl-alert tl-alert--danger" role="alert">
          {errorMessage}
        </div>
      ) : null}
      {statusMessage ? (
        <div className="tl-alert tl-alert--ok" role="status">
          {statusMessage}
        </div>
      ) : null}

      {/* Side-by-Side Translator & Multi-File Script Editor */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <FileCode2 size={15} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
              <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                {hasMx3File
                  ? "Skrypt MuMax3 (.mx3) i translacja na Fullmaga (scenario.py)"
                  : `Skrypt badania (${version.entrypoint}) i pliki pakietu`}
              </h3>
              {hasAnyUnsaved ? (
                <span className="tl-pill tl-pill--warn">Niezapisane zmiany</span>
              ) : null}
            </div>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              {hasMx3File
                ? "Edytuj reference.mx3 i kliknij „Parsuj .mx3 → Fullmag”, aby odświeżyć skrypt bazowy Fullmaga, a następnie w zakładce 2 wygeneruj warianty FDM/FEM i uruchom kampanię."
                : "Bezpośredni podgląd i edycja skryptu bazowego. Warianty FDM/FEM i Airbox konfigurujesz w zakładce „2. Warianty FDM/FEM i start”."}
            </p>
          </div>
          <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
            {hasMx3File ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ fontSize: 12, paddingInline: 12 }}
                disabled={translating || loadingFile}
                onClick={() => void handleTranslateMx3()}
                data-testid="def-translate-mx3-btn"
              >
                {translating ? (
                  <RefreshCw size={13} className="tl-spin" aria-hidden="true" />
                ) : (
                  <Wand2 size={13} aria-hidden="true" />
                )}
                <span>{translating ? "Parsowanie…" : "Parsuj .mx3 → Fullmag"}</span>
              </button>
            ) : null}
            {hasAnyUnsaved ? (
              <button
                type="button"
                className="fm-button fm-button--ghost"
                style={{ fontSize: 12 }}
                onClick={() => {
                  setReloadTick((n) => n + 1);
                }}
              >
                <RotateCcw size={12} aria-hidden="true" />
                <span>Cofnij</span>
              </button>
            ) : null}
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 12, paddingInline: 12 }}
              disabled={savingVersion || !hasAnyUnsaved}
              onClick={() => void handleSaveNewVersion()}
              data-testid="definition-save-new-version-btn"
            >
              <Save size={13} aria-hidden="true" />
              <span>
                {savingVersion
                  ? "Zapisywanie…"
                  : `Zapisz jako v${scenario.latest_version_number + 1}`}
              </span>
            </button>
            {props.onProceedToVariants ? (
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ fontSize: 12, paddingInline: 12 }}
                onClick={props.onProceedToVariants}
                data-testid="def-proceed-variants-btn"
              >
                <span>Dalej: Warianty FDM/FEM i start</span>
                <ArrowRight size={13} aria-hidden="true" />
              </button>
            ) : null}
          </div>
        </div>

        {/* Translation summary & fidelity diagnostics right above editors */}
        {liveTranslation ? (
          <div
            className={`tl-fidelity-banner ${
              liveTranslation.diagnostics.length > 0 ? "tl-fidelity-banner--warn" : ""
            }`}
            style={{ marginBottom: 10 }}
            data-testid="def-translation-diagnostics"
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <strong>Wynik translacji .mx3 → Fullmag:</strong>
                <span className="tl-pill tl-pill--solver">Etapów: {liveTranslation.stages_detected}</span>
                {liveTranslation.detected_grid ? (
                  <span className="tl-pill tl-pill--mono">
                    Siatka: {liveTranslation.detected_grid.join("×")}
                  </span>
                ) : null}
                <span
                  className={`tl-pill ${
                    liveTranslation.diagnostics.length > 0 ? "tl-pill--warn" : "tl-pill--ok"
                  }`}
                >
                  {liveTranslation.diagnostics.length > 0
                    ? `Uwagi wierności: ${liveTranslation.diagnostics.length}`
                    : "Czysta translacja 1:1"}
                </span>
              </div>
              {liveTranslation.extracted_expects.length > 0 ? (
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ fontSize: 11, minHeight: 24, paddingInline: 8 }}
                  onClick={handleApplyExtractedExpects}
                >
                  Zastosuj wykryte expect() ({liveTranslation.extracted_expects.length})
                </button>
              ) : null}
            </div>
            {liveTranslation.diagnostics.length > 0 ? (
              <ul className="tl-fidelity-list">
                {liveTranslation.diagnostics.map((d, i) => (
                  <li key={`${d.line}-${d.symbol}-${i}`}>
                    <strong>Linia {d.line}</strong> (<code>{d.symbol}</code> · {d.severity}): {d.message}
                  </li>
                ))}
              </ul>
            ) : null}
          </div>
        ) : null}

        {/* Layout switch for .mx3 studies: Split side-by-side vs All Package Files */}
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            flexWrap: "wrap",
            gap: 8,
            marginBottom: 8,
          }}
        >
          {hasMx3File ? (
            <div className="tl-segmented" role="group" aria-label="Tryb widoku plików">
              <button
                type="button"
                className="tl-segmented__btn"
                aria-pressed={editorLayout === "split"}
                onClick={() => setEditorLayout("split")}
                data-testid="def-layout-split"
              >
                <Columns2 size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                Obok siebie (.mx3 ↔ Fullmag)
              </button>
              <button
                type="button"
                className="tl-segmented__btn"
                aria-pressed={editorLayout === "files"}
                onClick={() => setEditorLayout("files")}
                data-testid="def-layout-files"
              >
                <Files size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                Wszystkie pliki pakietu ({files.length})
              </button>
            </div>
          ) : (
            <div className="tl-variant-script-tabs" role="tablist" aria-label="Pliki pakietu badania" style={{ marginBottom: 0 }}>
              {files.map((relPath) => (
                <button
                  key={relPath}
                  type="button"
                  role="tab"
                  aria-selected={activeFile === relPath}
                  className="tl-center-tab"
                  onClick={() => setActiveFile(relPath)}
                  data-testid={`def-file-tab-${relPath}`}
                >
                  <span className="tl-mono">{relPath}</span>
                  {dirtyFiles[relPath] ? <span className="tl-pill tl-pill--warn">●</span> : null}
                </button>
              ))}
            </div>
          )}
        </div>

        {hasMx3File && editorLayout === "split" ? (
          <div className="tl-split-editor" data-testid="def-split-editor">
            <div className="tl-field">
              <span className="tl-label">
                Oryginał MuMax3 (<code>reference.mx3</code>)
              </span>
              <FullmagCodeEditor
                id="def-mx3-editor"
                language="mx3"
                fileLabel="reference.mx3"
                statusBadge={dirtyFiles["reference.mx3"] ? "zmieniony" : null}
                ariaLabel="Oryginał MuMax3 (reference.mx3)"
                value={fileContents["reference.mx3"] ?? ""}
                onChange={(next) => handleEditFile("reference.mx3", next)}
                minHeight={360}
                maxHeight={560}
                testId="def-mx3-textarea"
              />
            </div>
            <div className="tl-field">
              <span className="tl-label">
                Skrypt bazowy Fullmag (<code>{version.entrypoint}</code>)
              </span>
              <FullmagCodeEditor
                id="def-py-editor"
                language="python"
                fileLabel={version.entrypoint}
                statusBadge={dirtyFiles[version.entrypoint] ? "zmieniony" : null}
                ariaLabel={`Skrypt bazowy Fullmag (${version.entrypoint})`}
                value={fileContents[version.entrypoint] ?? ""}
                onChange={(next) => handleEditFile(version.entrypoint, next)}
                minHeight={360}
                maxHeight={560}
                testId="definition-code-editor"
              />
            </div>
          </div>
        ) : (
          <>
            {hasMx3File ? (
              <div className="tl-variant-script-tabs" role="tablist" aria-label="Pliki pakietu badania">
                {files.map((relPath) => (
                  <button
                    key={relPath}
                    type="button"
                    role="tab"
                    aria-selected={activeFile === relPath}
                    className="tl-center-tab"
                    onClick={() => setActiveFile(relPath)}
                    data-testid={`def-file-tab-${relPath}`}
                  >
                    <span className="tl-mono">{relPath}</span>
                    {dirtyFiles[relPath] ? <span className="tl-pill tl-pill--warn">●</span> : null}
                  </button>
                ))}
              </div>
            ) : null}

            <div style={{ marginTop: 8 }}>
              {loadingFile && fileContents[activeFile] === undefined ? (
                <p style={{ fontSize: 12, color: "var(--fm-text-secondary)" }}>Wczytywanie pliku…</p>
              ) : (
                <FullmagCodeEditor
                  language={inferEditorLanguageFromFilename(activeFile)}
                  fileLabel={activeFile}
                  statusBadge={dirtyFiles[activeFile] ? "zmieniony" : null}
                  readOnly={activeFile === "scenario.yaml"}
                  ariaLabel={`Zawartość pliku ${activeFile}`}
                  value={fileContents[activeFile] ?? ""}
                  onChange={handleEditActiveFile}
                  minHeight={360}
                  maxHeight={560}
                  testId="definition-code-editor"
                />
              )}
              {activeFile === "scenario.yaml" ? (
                <p style={{ margin: "4px 0 0", fontSize: 11, color: "var(--fm-text-muted)" }}>
                  Plik <code>scenario.yaml</code> jest generowany automatycznie z poniższej tabeli kryteriów.
                </p>
              ) : null}
            </div>
          </>
        )}
      </div>

      {/* Explicit Expected Values & Tolerances Table + Dry-run Evaluator */}
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Oczekiwane wyniki, wzorce i tolerancje ({assertionRows.length})
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              Edytuj wartości oczekiwane oraz tolerancje (<code>atol</code> / <code>rtol</code>) i
              przetestuj je na zapisanej próbie przed publikacją nowej wersji.
            </p>
          </div>
          <button
            type="button"
            className="fm-button fm-button--secondary"
            style={{ fontSize: 12, paddingInline: 10 }}
            onClick={handleAddNumericAssertion}
            data-testid="definition-add-assertion-btn"
          >
            <Plus size={12} aria-hidden="true" />
            <span>Dodaj kryterium liczbowe</span>
          </button>
        </div>

        <div className="tl-table-scroll" tabIndex={0} role="region" aria-label="Tabela asercji i wartości oczekiwanych">
          <table className="tl-table">
            <thead>
              <tr>
                <th scope="col">ID</th>
                <th scope="col">Rodzaj</th>
                <th scope="col">Artefakt : Obserwabla</th>
                <th scope="col">Oczekiwana wartość</th>
                <th scope="col">atol</th>
                <th scope="col">rtol</th>
                <th scope="col">Jedn.</th>
                <th scope="col" aria-label="Akcje" />
              </tr>
            </thead>
            <tbody>
              {assertionRows.map((row, idx) => (
                <tr key={`${row.assertion_id}-${idx}`}>
                  <td style={{ width: 130 }}>
                    <input
                      className="tl-input tl-input--mono"
                      style={{ height: 28, fontSize: 11.5 }}
                      value={row.assertion_id}
                      disabled={row.kind !== "numeric.close" && row.kind !== "parity.close"}
                      onChange={(e) => handleUpdateAssertion(idx, { assertion_id: e.target.value })}
                    />
                  </td>
                  <td>
                    <span className="tl-pill tl-pill--mono">{row.kind}</span>
                  </td>
                  <td>
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <div style={{ display: "flex", gap: 4 }}>
                        <input
                          className="tl-input tl-input--mono"
                          style={{ height: 28, fontSize: 11.5, width: 130 }}
                          value={row.artifact}
                          onChange={(e) => handleUpdateAssertion(idx, { artifact: e.target.value })}
                        />
                        <input
                          className="tl-input tl-input--mono"
                          style={{ height: 28, fontSize: 11.5, width: 120 }}
                          value={row.field}
                          onChange={(e) => handleUpdateAssertion(idx, { field: e.target.value })}
                        />
                      </div>
                    ) : (
                      <span style={{ fontSize: 11.5, color: "var(--fm-text-secondary)" }}>
                        {row.description || "Potwierdzenie wykonania bez cichego fallbacku"}
                      </span>
                    )}
                  </td>
                  <td style={{ width: 110 }}>
                    {row.kind === "numeric.close" ? (
                      <input
                        className="tl-input tl-input--mono"
                        style={{ height: 28, fontSize: 11.5 }}
                        placeholder={row.referenceSha256 ? `sha:${row.referenceSha256.slice(0, 6)}` : "np. 0"}
                        value={row.expectedValue}
                        onChange={(e) => handleUpdateAssertion(idx, { expectedValue: e.target.value })}
                        data-testid={`def-expected-val-${idx}`}
                      />
                    ) : (
                      <span className="tl-mono">—</span>
                    )}
                  </td>
                  <td style={{ width: 92 }}>
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <input
                        className="tl-input tl-input--mono"
                        style={{ height: 28, fontSize: 11.5 }}
                        value={row.atol}
                        onChange={(e) => handleUpdateAssertion(idx, { atol: e.target.value })}
                        data-testid={`def-atol-${idx}`}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  <td style={{ width: 82 }}>
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <input
                        className="tl-input tl-input--mono"
                        style={{ height: 28, fontSize: 11.5 }}
                        value={row.rtol}
                        onChange={(e) => handleUpdateAssertion(idx, { rtol: e.target.value })}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  <td style={{ width: 64 }}>
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <input
                        className="tl-input tl-input--mono"
                        style={{ height: 28, fontSize: 11.5 }}
                        value={row.unit}
                        onChange={(e) => handleUpdateAssertion(idx, { unit: e.target.value })}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  <td style={{ width: 36 }}>
                    {row.kind === "numeric.close" ? (
                      <button
                        type="button"
                        className="fm-button fm-button--ghost"
                        style={{ padding: 4, minHeight: 24 }}
                        aria-label={`Usuń asercję ${row.assertion_id}`}
                        onClick={() => handleRemoveAssertion(idx)}
                      >
                        <Trash2 size={12} aria-hidden="true" />
                      </button>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>

        {/* Dry-run Evaluator Bar */}
        <div className="tl-dryrun-bar" data-testid="definition-dryrun-bar">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <FlaskConical size={14} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
            <strong style={{ fontSize: 12 }}>Sprawdź zmienione kryterium na zapisanej próbie (dry-run):</strong>
            <select
              className="tl-select"
              style={{ width: "auto", minWidth: 200, height: 28, fontSize: 11.5 }}
              aria-label="Wybierz zapisane uruchomienie do symulacji kryteriów"
              value={dryRunLabRunId}
              onChange={(e) => setDryRunLabRunId(e.target.value)}
            >
              {scenarioRuns.length === 0 ? (
                <option value="">Brak zapisanych prób dla tego badania</option>
              ) : (
                scenarioRuns.map((r) => (
                  <option key={r.lab_run_id} value={r.lab_run_id}>
                    {r.lab_run_id} · {r.requested_profile} · {r.verdict ?? r.status}
                  </option>
                ))
              )}
            </select>
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 11.5, paddingInline: 10 }}
              disabled={!dryRunLabRunId || evaluatingDry}
              onClick={() => void handleEvaluateDryRun()}
              data-testid="definition-run-dry-eval-btn"
            >
              <Play size={12} aria-hidden="true" />
              <span>{evaluatingDry ? "Sprawdzanie…" : "Oceń bez ponownego uruchomienia"}</span>
            </button>
          </div>

          {dryResult ? (
            <div style={{ marginTop: 10 }} data-testid="definition-dryrun-results">
              <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 6 }}>
                {dryResult.would_pass ? (
                  <span className="tl-pill tl-pill--ok">
                    <CheckCircle2 size={12} aria-hidden="true" /> Nowe kryterium ZALICZYŁOBY próbę {dryResult.lab_run_id}
                  </span>
                ) : (
                  <span className="tl-pill tl-pill--danger">
                    <XCircle size={12} aria-hidden="true" /> Nowe kryterium ODRZUCIŁOBY próbę {dryResult.lab_run_id}
                  </span>
                )}
              </div>
              {dryResult.results.map((item) => (
                <div key={item.assertion_id} style={{ fontSize: 11.5, fontFamily: "var(--fm-font-mono)", padding: "3px 0" }}>
                  {item.passed ? "✓" : "✗"} <strong>{item.assertion_id}</strong> ({item.metric_key}):
                  obserwowane={formatScientific(item.observed, 4)}, oczekiwane=
                  {formatScientific(item.expected, 4)}, odchylenie=
                  {formatScientific(item.deviation, 3)} / limit=
                  {formatScientific(item.allowed, 3)}
                  {item.reason ? ` [${item.reason}]` : ""}
                </div>
              ))}
            </div>
          ) : null}
        </div>
      </div>

      {/* Importer Fidelity Diagnostics History if present */}
      {version.fidelity_diagnostics && version.fidelity_diagnostics.length > 0 ? (
        <div className="tl-surface-card">
          <h4 style={{ margin: "0 0 8px", fontSize: 13, fontWeight: 600, display: "flex", alignItems: "center", gap: 6 }}>
            <AlertTriangle size={14} style={{ color: "var(--fm-warning, #f9e2af)" }} aria-hidden="true" />
            Zapisana diagnostyka wierności translacji (.mx3)
          </h4>
          <ul className="tl-fidelity-list">
            {version.fidelity_diagnostics.map((d, i) => (
              <li key={`${d.line}-${i}`}>
                <strong>Linia {d.line}</strong> (<code>{d.symbol}</code>): {d.message}
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
