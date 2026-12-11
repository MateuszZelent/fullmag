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
import { useEffect, useMemo, useRef, useState } from "react";

import type {
  DraftCriteriaEvalResponse,
  LabRunRecord,
  Mx3TranslateResponse,
  NumericCloseAssertion,
  OracleReferenceResponse,
  ScenarioDetailRecord,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { testlabApi } from "../api/client";
import { inferEditorLanguageFromFilename } from "../editor/cmLanguages";
import {
  buildNumericAssertionsFromMx3Expects,
  createFemPreviewRequest,
  createMx3TranslationScope,
  DEFAULT_STUDY_AIRBOX,
  isPhysicalSolverStudy,
  mx3ComparisonIssue,
  formatScientific,
  presentFemPreview,
  resolveComparePairSelection,
  watchFemPreview,
  type FemPreviewResult,
} from "../model/v3Helpers";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import {
  appendOraclePresetRows,
  applyOracleCalibrationSelection,
  buildAssertionsFromEditable,
  CALIBRATION_OBSERVABLE_CATALOG,
  createOracleParityRow,
  defaultSelectedCalibrationFields,
  editableParitySource,
  freezeOracleRow,
  oracleObservableArtifact,
  oracleReferenceForSource,
  savedOracleScriptSha,
  retainedDefinitionRows,
  switchEditableRowKind,
  toEditableRows,
  updateEditableAssertion,
  watchOracleReference,
  type SavedOracleScript,
  type EditableAssertionRow,
  type StudyLiveScriptDraft,
} from "../model/studyDefinitionDraft";
import { Mx3ExpectReview } from "./Mx3ExpectReview";
import type {
  StudyDefinitionSectionMode,
  StudyNodeFocus,
} from "../model/studyStudioModel";

const FEM_AUTOMESH_PREVIEW_KEY = "__fem_automesh_preview__";

const DEFAULT_ATTACHED_MX3_TEMPLATE = `// Wklej skrypt MuMax3 (.mx3), aby porównać go z Fullmagiem lub kliknąć „Parsuj .mx3 → Fullmag”
SetGridsize(32, 32, 1)
SetCellsize(4e-9, 4e-9, 4e-9)

Msat = 800e3
Aex = 13e-12
alpha = 0.02
m = uniform(1, 0, 0.1)
Run(1e-9)
`;

export interface StudyDefinitionTabProps {
  readonly scenario: ScenarioDetailRecord;
  readonly version: ScenarioVersionRecord;
  readonly recentRuns: readonly LabRunRecord[];
  readonly liveDraft?: StudyLiveScriptDraft | null;
  readonly studyFocus?: StudyNodeFocus;
  readonly sectionMode?: StudyDefinitionSectionMode;
  readonly onSelectStudyFocus?: (focus: StudyNodeFocus) => void;
  readonly onOracleStatusChange?: (status: "ready" | "running" | "missing" | null) => void;
  readonly oracleRefresh?: number;
  readonly onOracleCalibrationStarted: (versionId: string) => void;
  readonly onVersionCreated: (updated: ScenarioDetailRecord, newVersionId: string) => void;
  readonly onDraftScriptsChange?: (draft: StudyLiveScriptDraft | null) => void;
  readonly onProceedToVariants?: () => void;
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

  // MuMax3 Oracle calibration reference state
  const [receivedOracleRef, setOracleRef] = useState<OracleReferenceResponse | null>(null);
  const [loadingOracleRef, setLoadingOracleRef] = useState(false);
  const [runningOracleCalibration, setRunningOracleCalibration] = useState(false);
  const [selectedCalibFields, setSelectedCalibFields] = useState<string[]>([]);
  const lastOracleAttemptRef = useRef<string | null>(null);
  const [savedMx3, setSavedMx3] = useState<SavedOracleScript | null>(null);

  // Side-by-side .mx3 -> Fullmag translator & multi-file compare state
  const [editorLayout, setEditorLayout] = useState<"split" | "files">(() =>
    version.source_kind === "mx3" ||
    (version.package_files ?? []).includes("reference.mx3") ||
    Boolean(props.liveDraft?.versionId === version.version_id && props.liveDraft.mx3Source !== null)
      ? "split"
      : "files",
  );
  const [leftCompareFile, setLeftCompareFile] = useState<string>("");
  const [rightCompareFile, setRightCompareFile] = useState<string>("");
  const [translating, setTranslating] = useState(false);
  const [translationScope] = useState(createMx3TranslationScope);
  const [liveTranslation, setLiveTranslation] = useState<Mx3TranslateResponse | null>(null);
  const [femPreviewResult, setFemPreviewResult] = useState<FemPreviewResult | null>(null);
  const [previousEntrypointBeforeTranslate, setPreviousEntrypointBeforeTranslate] = useState<{
    readonly content: string;
    readonly wasDirty: boolean;
    readonly assertionRows: readonly EditableAssertionRow[];
    readonly assertionsWereDirty: boolean;
    readonly translation: Mx3TranslateResponse | null;
  } | null>(null);

  const onDraftScriptsChangeRef = useRef(props.onDraftScriptsChange);
  onDraftScriptsChangeRef.current = props.onDraftScriptsChange;
  const liveDraftRef = useRef(props.liveDraft);
  liveDraftRef.current = props.liveDraft;
  const skipDraftHydrateOnReloadRef = useRef(false);

  const files = filesState.versionId === version.version_id ? filesState.files : [];
  const effectiveFiles = Array.from(
    new Set([
      ...(fileContents["reference.mx3"] !== undefined && !files.includes("reference.mx3")
        ? ["reference.mx3"]
        : []),
      ...files,
    ]),
  );
  const hasMx3File =
    version.source_kind === "mx3" ||
    effectiveFiles.includes("reference.mx3") ||
    fileContents["reference.mx3"] !== undefined;
  const isDraftAttachedMx3 =
    fileContents["reference.mx3"] !== undefined && !files.includes("reference.mx3");
  const mx3Source = fileContents["reference.mx3"];
  const oracleScriptSha = savedOracleScriptSha(version.version_id, mx3Source, savedMx3);
  const oracleRef = oracleReferenceForSource(receivedOracleRef, {
    scenarioId: scenario.scenario_id, versionId: version.version_id, scriptSha256: oracleScriptSha,
  });
  const freezeArtifact = oracleObservableArtifact(oracleRef);
  const supportsFemPreview = version.mode === "solver_headless" && isPhysicalSolverStudy(scenario)
    && version.entrypoint.endsWith(".py");
  const isTranslatedFdm = liveTranslation != null && fileContents[version.entrypoint] === liveTranslation.study_py;
  const baseLabel = isTranslatedFdm ? "Fullmag FDM" : "Skrypt bazowy Fullmag";
  const canSplitCompare = effectiveFiles.length >= 2 || hasMx3File || supportsFemPreview;

  const compareOptions = [
    ...effectiveFiles.map((relPath) => ({
      key: relPath,
      label:
        relPath === "reference.mx3"
          ? "MuMax3 (reference.mx3)"
          : relPath === version.entrypoint
            ? `${baseLabel} (${relPath})`
            : relPath === "observables.py"
              ? "Analiza i obserwable (observables.py)"
              : relPath,
    })),
    ...(supportsFemPreview
      ? [{ key: FEM_AUTOMESH_PREVIEW_KEY, label: "Fullmag FEM" }]
      : []),
  ];
  const preferredLeftFile = effectiveFiles.includes("reference.mx3")
    ? "reference.mx3"
    : effectiveFiles.includes(version.entrypoint)
      ? version.entrypoint
      : (effectiveFiles[0] ?? "");
  const defaultRightFile =
    preferredLeftFile === "reference.mx3" && effectiveFiles.includes(version.entrypoint)
      ? version.entrypoint
      : preferredLeftFile === version.entrypoint && supportsFemPreview
        ? FEM_AUTOMESH_PREVIEW_KEY
        : effectiveFiles.includes("observables.py") && preferredLeftFile !== "observables.py"
          ? "observables.py"
          : "";
  const comparePair = resolveComparePairSelection(
    compareOptions,
    leftCompareFile,
    rightCompareFile || defaultRightFile,
    preferredLeftFile,
  );

  const selectRightComparison = (key: string) => {
    if (key === comparePair.leftKey) setLeftCompareFile(comparePair.rightKey);
    setRightCompareFile(key);
  };

  // Sync editor layout & active file when user clicks nodes in the Left Study Tree.
  const studyFocusKind = props.studyFocus?.kind;
  const studyFocusFile = props.studyFocus?.kind === "file" ? props.studyFocus.path : null;
  useEffect(() => {
    if (!studyFocusKind) return;
    if (studyFocusKind === "source_mx3") {
      setEditorLayout("split");
      if (effectiveFiles.includes("reference.mx3")) setLeftCompareFile("reference.mx3");
      if (effectiveFiles.includes(version.entrypoint)) setRightCompareFile(version.entrypoint);
    } else if (studyFocusKind === "script_fdm") {
      setEditorLayout("split");
      if (effectiveFiles.includes("reference.mx3")) setLeftCompareFile("reference.mx3");
      if (effectiveFiles.includes(version.entrypoint)) setRightCompareFile(version.entrypoint);
    } else if (studyFocusKind === "script_fem") {
      setEditorLayout("split");
      setLeftCompareFile(
        effectiveFiles.includes("reference.mx3") ? "reference.mx3" : version.entrypoint,
      );
      setRightCompareFile(FEM_AUTOMESH_PREVIEW_KEY);
    } else if (studyFocusKind === "script_base") {
      if (hasMx3File) {
        setEditorLayout("split");
        setLeftCompareFile("reference.mx3");
        setRightCompareFile(version.entrypoint);
      } else {
        setEditorLayout("files");
        setActiveFile(version.entrypoint);
      }
    } else if (studyFocusKind === "file" && studyFocusFile) {
      setEditorLayout("files");
      setActiveFile(studyFocusFile);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [studyFocusKind, studyFocusFile, version.version_id]);

  // Publish live MuMax3 Oracle calibration status up to Left Study Tree badges.
  const onOracleStatusChangeRef = useRef(props.onOracleStatusChange);
  onOracleStatusChangeRef.current = props.onOracleStatusChange;
  useEffect(() => {
    if (!hasMx3File) {
      onOracleStatusChangeRef.current?.(null);
      return;
    }
    if (runningOracleCalibration || oracleRef?.inflight_run) {
      onOracleStatusChangeRef.current?.("running");
    } else if (oracleRef?.found) {
      onOracleStatusChangeRef.current?.("ready");
    } else {
      onOracleStatusChangeRef.current?.("missing");
    }
  }, [hasMx3File, runningOracleCalibration, oracleRef?.inflight_run, oracleRef?.found]);

  useEffect(() => {
    let cancelled = false;
    const shouldHydrateDraft = !skipDraftHydrateOnReloadRef.current;
    skipDraftHydrateOnReloadRef.current = false;
    const draftForVersion =
      shouldHydrateDraft && liveDraftRef.current?.versionId === version.version_id
        ? liveDraftRef.current
        : null;

    const pendingFiles: Record<string, string> = { ...draftForVersion?.extraFiles };
    if (draftForVersion?.studyPy != null) pendingFiles[version.entrypoint] = draftForVersion.studyPy;
    if (draftForVersion?.mx3Source != null) pendingFiles["reference.mx3"] = draftForVersion.mx3Source;
    loadedFilesRef.current = new Set(Object.keys(pendingFiles).map(p => `${version.version_id}::${p}`));
    setFilesState({ versionId: "", files: [] });
    setActiveFile("");
    setFileContents(pendingFiles);
    setDirtyFiles({ ...draftForVersion?.dirtyFiles });
    setLoadingFile(false);
    setAssertionRows(draftForVersion ? [...draftForVersion.assertionRows] : toEditableRows(version.manifest.assertions));
    setAssertionsDirty(draftForVersion?.assertionsDirty ?? false);
    setTranslating(false);
    setDryResult(null);
    setStatusMessage(null);
    setErrorMessage(null);
    setLiveTranslation(draftForVersion?.translation ?? null);
    setPreviousEntrypointBeforeTranslate(null);
    setOracleRef(null);
    setSavedMx3(null);
    setSelectedCalibFields([]);
    setRunningOracleCalibration(false);
    lastOracleAttemptRef.current = null;
    setLeftCompareFile("");
    setRightCompareFile("");
    setEditorLayout(
      version.source_kind === "mx3" ||
        (version.package_files ?? []).includes("reference.mx3") ||
        Boolean(draftForVersion?.mx3Source !== null && draftForVersion?.mx3Source !== undefined)
        ? "split"
        : "files",
    );

    void testlabApi
      .listVersionFiles(version.version_id)
      .then(async (list) => {
        if (cancelled) return;
        setFilesState({ versionId: version.version_id, files: list });
        const hasMx3InPkg =
          list.includes("reference.mx3") ||
          (draftForVersion?.mx3Source !== null && draftForVersion?.mx3Source !== undefined);
        if (hasMx3InPkg) {
          setEditorLayout("split");
        }
        const preferred =
          list.find((f) => f === "reference.mx3") ??
          list.find((f) => f === version.entrypoint) ??
          list[0] ??
          "";
        setActiveFile(preferred);

        // Preload reference.mx3, entrypoint (scenario.py), and companion observables.py in parallel.
        const preloadPaths = Array.from(
          new Set(
            [
              list.includes("reference.mx3") ? "reference.mx3" : null,
              list.includes(version.entrypoint) ? version.entrypoint : null,
              list.includes("observables.py") ? "observables.py" : null,
            ].filter((p): p is string => p !== null && (pendingFiles[p] === undefined || p === "reference.mx3")),
          ),
        );
        const nextMap: Record<string, string> = {};
        if (preloadPaths.length > 0) {
          setLoadingFile(true);
          try {
            const loadedPairs = await Promise.all(
              preloadPaths.map(async (p) => {
                const res = await testlabApi.readVersionFile(version.version_id, p);
                return [p, res] as const;
              }),
            );
            if (!cancelled) {
              for (const [p, file] of loadedPairs) {
                loadedFilesRef.current.add(`${version.version_id}::${p}`);
                nextMap[p] = file.content;
                if (p === "reference.mx3") {
                  setSavedMx3({ versionId: version.version_id, content: file.content, sha256: file.sha256 });
                }
              }
            }
          } finally {
            if (!cancelled) setLoadingFile(false);
          }
        }
        if (!cancelled) {
          setFileContents(prev => ({ ...nextMap, ...prev }));
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setErrorMessage(err instanceof Error ? err.message : String(err));
        }
      });

    return () => {
      cancelled = true;
      translationScope.invalidate();
    };
  }, [scenario.scenario_id, version.version_id, reloadTick, translationScope]);

  // Propagate live edited/translated scripts (including attached reference.mx3 & observables.py) to ScenarioCard / Tab 2
  useEffect(() => {
    if (filesState.versionId !== version.version_id && !assertionsDirty) return;
    const py = fileContents[version.entrypoint];
    const mx3 = fileContents["reference.mx3"];
    const extraFiles: Record<string, string> = {};
    for (const [relPath, content] of Object.entries(fileContents)) {
      if (relPath !== version.entrypoint && relPath !== "reference.mx3" && relPath !== "scenario.yaml") {
        extraFiles[relPath] = content;
      }
    }
    const dirty = assertionsDirty || Object.values(dirtyFiles).some(Boolean);
    if (py !== undefined || mx3 !== undefined || Object.keys(extraFiles).length > 0 || assertionsDirty) {
      onDraftScriptsChangeRef.current?.({
        versionId: version.version_id,
        mx3Source: mx3 ?? null,
        studyPy: py ?? null,
        extraFiles,
        dirty,
        dirtyFiles: { ...dirtyFiles },
        assertionRows,
        assertionsDirty,
        translation: liveTranslation,
      });
    }
  }, [fileContents, dirtyFiles, filesState.versionId, version.version_id, version.entrypoint, assertionRows, assertionsDirty, liveTranslation]);

  const studyPy = fileContents[version.entrypoint] ?? "";
  const referenceMx3 = fileContents["reference.mx3"] ?? null;
  const femPreviewRequest = useMemo(() => {
    if (!supportsFemPreview || filesState.versionId !== version.version_id) return null;
    return createFemPreviewRequest(studyPy, referenceMx3, DEFAULT_STUDY_AIRBOX, liveTranslation);
  }, [supportsFemPreview, filesState.versionId, version.version_id, studyPy, referenceMx3, liveTranslation]);
  useEffect(() => watchFemPreview(femPreviewRequest, testlabApi.renderStudyVariants, setFemPreviewResult), [femPreviewRequest]);
  const femPreview = presentFemPreview(femPreviewRequest, femPreviewResult);

  // Lazy-load any file selected in single-file tab view or side-by-side compare panes
  useEffect(() => {
    if (filesState.versionId !== version.version_id) return;
    const requested =
      editorLayout === "split"
        ? [comparePair.leftKey, comparePair.rightKey]
        : [activeFile];
    const toFetch = Array.from(
      new Set(
        requested.filter(
          (relPath) =>
            Boolean(relPath) &&
            filesState.files.includes(relPath) &&
            !loadedFilesRef.current.has(`${version.version_id}::${relPath}`),
        ),
      ),
    );
    if (toFetch.length === 0) return;

    let cancelled = false;
    setLoadingFile(true);
    void Promise.all(
      toFetch.map(async (relPath) => {
        const res = await testlabApi.readVersionFile(version.version_id, relPath);
        return [relPath, res.content] as const;
      }),
    )
      .then((pairs) => {
        if (!cancelled) {
          const patch: Record<string, string> = {};
          for (const [relPath, content] of pairs) {
            loadedFilesRef.current.add(`${version.version_id}::${relPath}`);
            patch[relPath] = content;
          }
          setFileContents((prev) => ({ ...patch, ...prev }));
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
  }, [activeFile, editorLayout, comparePair.leftKey, comparePair.rightKey, filesState.versionId, filesState.files, version.version_id, reloadTick]);

  useEffect(() => {
    const scenarioRuns = props.recentRuns.filter((r) => r.scenario_id === scenario.scenario_id);
    setDryRunLabRunId((prev) => {
      if (prev && scenarioRuns.some((r) => r.lab_run_id === prev)) {
        return prev;
      }
      return scenarioRuns[0]?.lab_run_id ?? "";
    });
  }, [props.recentRuns, scenario.scenario_id]);

  const stepId = version.manifest.steps[0]?.step_id ?? "run_study";
  const invalidateTranslation = () => {
    translationScope.invalidate();
    setTranslating(false);
    setPreviousEntrypointBeforeTranslate(null);
  };
  const discardSourceCriteria = () => {
    const kept = retainedDefinitionRows(assertionRows, stepId);
    if (kept.length !== assertionRows.length) {
      setAssertionRows(kept);
      setAssertionsDirty(true);
    }
    setLiveTranslation(null);
  };

  const handleEditFile = (relPath: string, nextText: string) => {
    if (
      !relPath ||
      relPath === "scenario.yaml" ||
      relPath === FEM_AUTOMESH_PREVIEW_KEY ||
      fileContents[relPath] === nextText
    ) {
      return;
    }
    if (relPath === "reference.mx3" || relPath === version.entrypoint) invalidateTranslation();
    if (relPath === "reference.mx3") discardSourceCriteria();
    setFileContents((prev) => ({ ...prev, [relPath]: nextText }));
    setDirtyFiles((prev) => ({ ...prev, [relPath]: true }));
  };

  const handleEditActiveFile = (nextText: string) => {
    handleEditFile(activeFile, nextText);
  };

  const handleAttachMx3 = () => {
    setErrorMessage(null);
    setFileContents((prev) => ({
      ...prev,
      "reference.mx3": prev["reference.mx3"] ?? DEFAULT_ATTACHED_MX3_TEMPLATE,
    }));
    setDirtyFiles((prev) => ({ ...prev, "reference.mx3": true }));
    setLeftCompareFile("reference.mx3");
    setRightCompareFile(version.entrypoint);
    setEditorLayout("split");
    setStatusMessage(
      "Dołączono edytor MuMax3 (reference.mx3) obok skryptu Fullmaga. Wklej kod .mx3, aby go porównać lub przetłumaczyć.",
    );
  };

  const handleDetachDraftMx3 = () => {
    if (!isDraftAttachedMx3) return;
    invalidateTranslation();
    discardSourceCriteria();
    setFileContents((prev) => {
      const next = { ...prev };
      delete next["reference.mx3"];
      return next;
    });
    setDirtyFiles((prev) => {
      const next = { ...prev };
      delete next["reference.mx3"];
      return next;
    });
    setLeftCompareFile("");
    setRightCompareFile("");
    setActiveFile((prev) => (prev === "reference.mx3" ? version.entrypoint : prev));
    setEditorLayout("files");
    setStatusMessage(null);
  };

  const mergeExtractedExpectsIntoRows = (expects: Mx3TranslateResponse["extracted_expects"]): number => {
    const independent = retainedDefinitionRows(assertionRows, stepId);
    const imported = buildNumericAssertionsFromMx3Expects(expects, stepId, independent.map(row => row.assertion_id));
    if (independent.length !== assertionRows.length || imported.length > 0) {
      setAssertionRows([...independent, ...toEditableRows(imported)]);
      setAssertionsDirty(true);
    }
    return imported.length;
  };

  const handleTranslateMx3 = async () => {
    const mx3 = (fileContents["reference.mx3"] ?? "").trim();
    if (!mx3) {
      setErrorMessage("Brak kodu MuMax3 w pliku reference.mx3 do przetłumaczenia.");
      return;
    }
    const current = translationScope.begin();
    setTranslating(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      const result = await testlabApi.translateMx3(fileContents["reference.mx3"] ?? "");
      if (!current()) return;
      const priorPy = fileContents[version.entrypoint];
      if (priorPy !== undefined) {
        setPreviousEntrypointBeforeTranslate({
          content: priorPy,
          wasDirty: Boolean(dirtyFiles[version.entrypoint]),
          assertionRows: [...assertionRows],
          assertionsWereDirty: assertionsDirty,
          translation: liveTranslation,
        });
      }
      setLiveTranslation(result);
      setFileContents((prev) => ({ ...prev, [version.entrypoint]: result.study_py }));
      setDirtyFiles((prev) => ({ ...prev, [version.entrypoint]: true }));
      const autoAppliedCount = mergeExtractedExpectsIntoRows(result.extracted_expects);
      setLeftCompareFile("reference.mx3");
      setRightCompareFile(version.entrypoint);
      setEditorLayout("split");
      setStatusMessage(
        `Przetłumaczono reference.mx3 → ${version.entrypoint} (etapów: ${result.stages_detected}${
          result.detected_grid ? `, siatka ${result.detected_grid.join("×")}` : ""
        }${
          autoAppliedCount > 0
            ? `, automatycznie załadowano ${autoAppliedCount} kryteriów z expect()/expectv()`
            : ""
        }). Oba skrypty pozostają widoczne obok siebie; możesz też przywrócić poprzedni ${version.entrypoint} lub przejść do zakładki „2. Warianty FDM/FEM i start”.`,
      );
    } catch (err) {
      if (current()) setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      if (current()) setTranslating(false);
    }
  };

  const handleUndoTranslation = () => {
    if (previousEntrypointBeforeTranslate === null) return;
    invalidateTranslation();
    setFileContents((prev) => ({
      ...prev,
      [version.entrypoint]: previousEntrypointBeforeTranslate.content,
    }));
    setDirtyFiles((prev) => {
      if (previousEntrypointBeforeTranslate.wasDirty) {
        return { ...prev, [version.entrypoint]: true };
      }
      const next = { ...prev };
      delete next[version.entrypoint];
      return next;
    });
    setAssertionRows([...previousEntrypointBeforeTranslate.assertionRows]);
    setAssertionsDirty(previousEntrypointBeforeTranslate.assertionsWereDirty);
    setLiveTranslation(previousEntrypointBeforeTranslate.translation);
    setPreviousEntrypointBeforeTranslate(null);
    setStatusMessage(
      `Przywrócono poprzednią zawartość ${version.entrypoint} oraz tabelę kryteriów (reference.mx3 pozostaje bez zmian).`,
    );
  };

  const handleApplyExtractedExpects = () => {
    if (!liveTranslation || liveTranslation.extracted_expects.length === 0) return;
    invalidateTranslation();
    const count = mergeExtractedExpectsIntoRows(liveTranslation.extracted_expects);
    setStatusMessage(
      `Zaktualizowano tabelę kryteriów na podstawie ${count} wykrytych wywołań expect()/expectv() z reference.mx3.`,
    );
  };

  const handleUpdateAssertion = (idx: number, patch: Partial<EditableAssertionRow>) => {
    invalidateTranslation();
    setAssertionRows((prev) => prev.map((row, i) => i === idx ? updateEditableAssertion(row, patch) : row));
    setAssertionsDirty(true);
  };

  const handleSwitchAssertionKind = (idx: number, nextKind: "numeric.close" | "parity.close") => {
    invalidateTranslation();
    setAssertionRows((prev) =>
      prev.map((r, i) => {
        if (i !== idx) return r;
        const field = r.referenceField || r.field;
        if (nextKind === "numeric.close" && editableParitySource(r) === "oracle_mumax3" && oracleRef &&
          freezeArtifact && Number.isFinite(oracleRef.observables[field])) {
          return freezeOracleRow(r, oracleRef, field);
        }
        return switchEditableRowKind(r, nextKind);
      }),
    );
    setAssertionsDirty(true);
  };

  const handleAddNumericAssertion = () => {
    invalidateTranslation();
    const stepId = version.manifest.steps[0]?.step_id ?? "s1";
    const id = `metric_${assertionRows.length + 1}`;
    const nextRaw: NumericCloseAssertion = {
      assertion_id: id,
      step_id: stepId,
      kind: "numeric.close",
      actual: { artifact: "observables.json", field: "mz_final" },
      reference: { field: "mz_final" },
      atol: 0,
      rtol: 0,
      unit: "1",
    };
    const [row] = toEditableRows([nextRaw]);
    setAssertionRows((prev) => [...prev, { ...row!, atol: "" }]);
    setAssertionsDirty(true);
  };

  const handleAddOracleParityAssertion = () => {
    invalidateTranslation();
    const stepId = version.manifest.steps[0]?.step_id ?? "s1";
    const existingIds = new Set(assertionRows.map((r) => r.assertion_id));
    const nextRow = createOracleParityRow({
      stepId,
      field: "mz_final",
      atol: "0.001",
      rtol: "0",
      unit: "1",
      existingIds,
    });
    setAssertionRows((prev) => [...prev, nextRow]);
    setAssertionsDirty(true);
  };

  const handleAppendOraclePreset = (preset: "m_average" | "energies") => {
    invalidateTranslation();
    const stepId = version.manifest.steps[0]?.step_id ?? "s1";
    const next = appendOraclePresetRows(assertionRows, preset, stepId, fileContents["reference.mx3"]);
    if (next.length === assertionRows.length) {
      setStatusMessage("Wszystkie obserwable z wybranego presetu są już w tabeli kryteriów.");
      return;
    }
    setAssertionRows(next);
    setAssertionsDirty(true);
    setStatusMessage(
      preset === "m_average"
        ? "Dodano dynamiczne kryteria m.average() (mx_final, my_final, mz_final) względem MuMax3 Oracle."
        : "Dodano dynamiczne kryteria energii (atol=1e-24 J, rtol=1%) względem MuMax3 Oracle.",
    );
  };

  const handleRemoveAssertion = (idx: number) => {
    invalidateTranslation();
    setAssertionRows((prev) => prev.filter((_, i) => i !== idx));
    setAssertionsDirty(true);
  };

  useEffect(() => {
    if (!oracleScriptSha) {
      setLoadingOracleRef(false);
      return;
    }
    const scope = { scenarioId: scenario.scenario_id, versionId: version.version_id, scriptSha256: oracleScriptSha };
    setLoadingOracleRef(true);
    return watchOracleReference(
      () => testlabApi.getStudyOracleReference(scope.scenarioId, scope.versionId),
      (response) => {
        const matched = oracleReferenceForSource(response, scope);
        setLoadingOracleRef(false);
        setOracleRef(matched);
        if (matched?.found && matched.attempt_id && matched.attempt_id !== lastOracleAttemptRef.current) {
          lastOracleAttemptRef.current = matched.attempt_id;
          setSelectedCalibFields(defaultSelectedCalibrationFields(matched.observables, mx3Source));
        }
      },
      () => setLoadingOracleRef(false),
    );
  }, [oracleScriptSha, mx3Source, scenario.scenario_id, version.version_id, props.oracleRefresh, reloadTick]);

  const handleToggleCalibField = (field: string) => {
    setSelectedCalibFields((prev) =>
      prev.includes(field) ? prev.filter((f) => f !== field) : [...prev, field],
    );
  };

  const handleApplyCalibration = (mode: "parity" | "freeze") => {
    if (!oracleRef?.found || !selectedCalibFields.length || (mode === "freeze" && !freezeArtifact)) return;
    invalidateTranslation();
    const stepId = version.manifest.steps[0]?.step_id ?? "s1";
    const nextRows = applyOracleCalibrationSelection(assertionRows, {
      stepId,
      mode,
      selectedFields: selectedCalibFields,
      oracleRef,
    });
    setAssertionRows(nextRows);
    setAssertionsDirty(true);
    setStatusMessage(
      mode === "parity"
        ? `Ustawiono ${selectedCalibFields.length} obserwabli jako dynamiczne kryteria MuMax3 Oracle (parity.close). Zapisz nową wersję, aby utrwalić.`
        : `Zamrożono ${selectedCalibFields.length} zmierzonych wartości z MuMax3 Oracle jako stałe kryteria (numeric.close) z provenance. Zapisz nową wersję, aby utrwalić.`,
    );
  };

  const handleRunMumaxCalibration = async (forceRerun = false) => {
    setRunningOracleCalibration(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      let targetVersionId = version.version_id;
      if (dirtyFiles["reference.mx3"] || isDraftAttachedMx3) {
        const savedId = await handleSaveNewVersion();
        if (!savedId) {
          setRunningOracleCalibration(false);
          return;
        }
        targetVersionId = savedId;
      }
      const camp = await testlabApi.createStudyCampaign(scenario.scenario_id, {
        version_id: targetVersionId,
        title: `${scenario.title} — kalibracja wzorca MuMax3`,
        include_mumax3_oracle: true,
        mumax3_force_rerun: forceRerun,
        baseline_mode: "oracle_mumax3",
        variants: [],
      });
      props.onOracleCalibrationStarted(targetVersionId);
      setStatusMessage(`Zlecono kalibrację MuMax3 (${camp.campaign_id}). Wynik pojawi się po zakończeniu biegu.`);
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      setRunningOracleCalibration(false);
    }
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

  const handleSaveNewVersion = async (): Promise<string | null> => {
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
          if (f === "reference.mx3" && !fileContents[f]!.trim()) continue;
          fullFiles[f] = fileContents[f]!;
        } else {
          const loaded = await testlabApi.readVersionFile(version.version_id, f);
          fullFiles[f] = loaded.content;
        }
      }
      const entrySource = fullFiles[version.entrypoint] ?? undefined;
      const builtAssertions = assertionsDirty ? buildAssertionsFromEditable(assertionRows) : version.manifest.assertions;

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
        source_kind: fullFiles["reference.mx3"]?.trim() ? "mx3" : (version.source_kind ?? undefined),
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
      return res.latest_version_id;
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      setSavingVersion(false);
    }
  };

  const comparableCount = liveTranslation?.extracted_expects.filter(ex => !mx3ComparisonIssue(ex)).length ?? 0;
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

      {/* Compact Sticky Unsaved Changes Strip when focused on Oracle or Criteria */}
      {hasAnyUnsaved && (props.sectionMode === "oracle" || props.sectionMode === "criteria") ? (
        <div className="tl-unsaved-strip" data-testid="definition-unsaved-strip">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span className="tl-pill tl-pill--warn">Niezapisane zmiany w kryteriach / skryptach</span>
            <span style={{ fontSize: 12, color: "var(--fm-text-secondary)" }}>
              Zapisz jako <code>v{scenario.latest_version_number + 1}</code> przed uruchomieniem nowej kampanii.
            </span>
          </div>
          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
            <button
              type="button"
              className="fm-button fm-button--primary"
              style={{ fontSize: 12, paddingInline: 12 }}
              disabled={savingVersion}
              onClick={() => void handleSaveNewVersion()}
              data-testid="definition-save-new-version-btn"
            >
              <Save size={13} aria-hidden="true" />
              <span>
                {savingVersion ? "Zapisywanie…" : `Zapisz jako v${scenario.latest_version_number + 1}`}
              </span>
            </button>
            {props.onProceedToVariants ? (
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ fontSize: 12, paddingInline: 10 }}
                onClick={props.onProceedToVariants}
              >
                <span>Dalej: Warianty</span>
                <ArrowRight size={12} aria-hidden="true" />
              </button>
            ) : null}
          </div>
        </div>
      ) : null}

      {/* Side-by-Side Translator & Multi-File Script Editor */}
      {(!props.sectionMode || props.sectionMode === "all" || props.sectionMode === "scripts") ? (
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
              <>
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
                {isDraftAttachedMx3 ? (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ fontSize: 12 }}
                    onClick={handleDetachDraftMx3}
                    data-testid="def-detach-mx3-btn"
                  >
                    <Trash2 size={12} aria-hidden="true" />
                    <span>Usuń szkic .mx3</span>
                  </button>
                ) : null}
              </>
            ) : (
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ fontSize: 12, paddingInline: 11 }}
                disabled={loadingFile}
                onClick={handleAttachMx3}
                data-testid="def-attach-mx3-btn"
              >
                <Plus size={13} aria-hidden="true" />
                <span>Dołącz / porównaj z MuMax3 (.mx3)</span>
              </button>
            )}
            {hasAnyUnsaved ? (
              <button
                type="button"
                className="fm-button fm-button--ghost"
                style={{ fontSize: 12 }}
                onClick={() => {
                  invalidateTranslation();
                  onDraftScriptsChangeRef.current?.(null);
                  skipDraftHydrateOnReloadRef.current = true;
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
                {liveTranslation.extracted_expects.length > 0 ? (
                  <span className="tl-pill" data-testid="def-extracted-expects-pill">
                    Wykryte: {liveTranslation.extracted_expects.length} · porównywalne: {comparableCount}
                  </span>
                ) : null}
              </div>
              <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                {previousEntrypointBeforeTranslate !== null ? (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ fontSize: 11, minHeight: 24, paddingInline: 8 }}
                    onClick={handleUndoTranslation}
                    data-testid="def-undo-translation-btn"
                  >
                    <RotateCcw size={11} aria-hidden="true" />
                    <span>Cofnij translację skryptu i kryteriów</span>
                  </button>
                ) : null}
                {comparableCount > 0 ? (
                  <button
                    type="button"
                    className="fm-button fm-button--secondary"
                    style={{ fontSize: 11, minHeight: 24, paddingInline: 8 }}
                    onClick={handleApplyExtractedExpects}
                    data-testid="def-reapply-expects-btn"
                  >
                    Ponownie zastosuj porównywalne kryteria ({comparableCount})
                  </button>
                ) : null}
              </div>
            </div>
            {liveTranslation.extracted_expects.length > 0 ? (
              <Mx3ExpectReview expects={liveTranslation.extracted_expects} />
            ) : null}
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

        {/* Layout switch: Side-by-side comparison vs All Package Files */}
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
          {canSplitCompare ? (
            <div className="tl-segmented" role="group" aria-label="Tryb widoku plików">
              <button
                type="button"
                className="tl-segmented__btn"
                aria-pressed={editorLayout === "split"}
                onClick={() => setEditorLayout("split")}
                data-testid="def-layout-split"
              >
                <Columns2 size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                {hasMx3File ? "Obok siebie (.mx3 ↔ Fullmag)" : "Porównaj obok siebie"}
              </button>
              <button
                type="button"
                className="tl-segmented__btn"
                aria-pressed={editorLayout === "files"}
                onClick={() => setEditorLayout("files")}
                data-testid="def-layout-files"
              >
                <Files size={12} style={{ verticalAlign: "-2px", marginRight: 4 }} aria-hidden="true" />
                Wszystkie pliki pakietu ({effectiveFiles.length})
              </button>
            </div>
          ) : (
            <div className="tl-variant-script-tabs" role="tablist" aria-label="Pliki pakietu badania" style={{ marginBottom: 0 }}>
              {effectiveFiles.map((relPath) => (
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

        {canSplitCompare && editorLayout === "split" ? (
          <div className="tl-split-editor" data-testid="def-split-editor">
            <div className="tl-field">
              <div className="tl-split-pane-header">
                {compareOptions.length > 2 ? (
                  <select
                    className="tl-select tl-input--mono"
                    aria-label="Wybierz plik dla lewego panelu porównania"
                    value={comparePair.leftKey}
                    onChange={(e) => setLeftCompareFile(e.target.value)}
                    data-testid="def-compare-left-select"
                  >
                    {compareOptions.map((opt) => (
                      <option key={opt.key} value={opt.key}>
                        {opt.label}
                      </option>
                    ))}
                  </select>
                ) : (
                  <span className="tl-label" style={{ margin: 0 }}>
                    {comparePair.leftKey === "reference.mx3" ? (
                      <>
                        Oryginał MuMax3 (<code>reference.mx3</code>)
                      </>
                    ) : (
                      <>
                        Lewy panel (<code>{comparePair.leftKey}</code>)
                      </>
                    )}
                  </span>
                )}
              </div>
              <FullmagCodeEditor
                id="def-left-editor"
                language={
                  comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? "python"
                    : inferEditorLanguageFromFilename(comparePair.leftKey)
                }
                fileLabel={
                  comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? "variants/fem.py"
                    : comparePair.leftKey
                }
                statusBadge={
                  comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? femPreview.badge
                    : dirtyFiles[comparePair.leftKey]
                      ? "zmieniony"
                      : null
                }
                readOnly={
                  comparePair.leftKey === "scenario.yaml" ||
                  comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY
                }
                ariaLabel={`Zawartość pliku ${comparePair.leftKey}`}
                value={
                  comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? femPreview.text
                    : (fileContents[comparePair.leftKey] ?? "")
                }
                onChange={(next) => handleEditFile(comparePair.leftKey, next)}
                minHeight={360}
                maxHeight={560}
                testId={
                  comparePair.leftKey === "reference.mx3"
                    ? "def-mx3-textarea"
                    : comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY
                      ? "def-fem-preview-editor"
                      : "def-left-editor"
                }
              />
            </div>
            <div className="tl-field">
              <div className="tl-split-pane-header tl-split-pane-header--with-toggle">
                {compareOptions.length > 2 ? (
                  <select
                    className="tl-select tl-input--mono tl-split-pane-select"
                    aria-label="Wybierz plik dla prawego panelu porównania"
                    value={comparePair.rightKey}
                    onChange={(e) => selectRightComparison(e.target.value)}
                    data-testid="def-compare-right-select"
                  >
                    {compareOptions.map((opt) => (
                      <option key={opt.key} value={opt.key}>
                        {opt.label}
                      </option>
                    ))}
                  </select>
                ) : (
                  <span className="tl-label" style={{ margin: 0 }}>
                    {comparePair.rightKey === version.entrypoint ? (
                      <>
                        {baseLabel} (<code>{version.entrypoint}</code>)
                      </>
                    ) : comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY ? (
                      <>
                        Fullmag FEM
                      </>
                    ) : (
                      <>
                        Prawy panel (<code>{comparePair.rightKey}</code>)
                      </>
                    )}
                  </span>
                )}
                {supportsFemPreview ? (
                  <div className="tl-segmented tl-segmented--nowrap" role="group" aria-label="Skrypt bazowy i wariant FEM">
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={comparePair.rightKey === version.entrypoint}
                      onClick={() => selectRightComparison(version.entrypoint)}
                      data-testid="def-right-fdm-btn"
                    >
                      {isTranslatedFdm || hasMx3File ? "FDM" : "Bazowy"}
                    </button>
                    <button
                      type="button"
                      className="tl-segmented__btn"
                      aria-pressed={comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY}
                      onClick={() => selectRightComparison(FEM_AUTOMESH_PREVIEW_KEY)}
                      data-testid="def-right-fem-btn"
                    >
                      FEM
                    </button>
                  </div>
                ) : null}
              </div>
              <FullmagCodeEditor
                id="def-right-editor"
                language={
                  comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? "python"
                    : inferEditorLanguageFromFilename(comparePair.rightKey)
                }
                fileLabel={
                  comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? "variants/fem.py"
                    : comparePair.rightKey
                }
                statusBadge={
                  comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? femPreview.badge
                    : dirtyFiles[comparePair.rightKey]
                      ? "zmieniony"
                      : null
                }
                readOnly={
                  comparePair.rightKey === "scenario.yaml" ||
                  comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY
                }
                ariaLabel={`Zawartość pliku ${comparePair.rightKey}`}
                value={
                  comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? femPreview.text
                    : (fileContents[comparePair.rightKey] ?? "")
                }
                onChange={(next) => handleEditFile(comparePair.rightKey, next)}
                minHeight={360}
                maxHeight={560}
                testId={
                  comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY
                    ? "def-fem-preview-editor"
                    : "definition-code-editor"
                }
              />
            </div>
          </div>
        ) : (
          <>
            {canSplitCompare ? (
              <div className="tl-variant-script-tabs" role="tablist" aria-label="Pliki pakietu badania">
                {effectiveFiles.map((relPath) => (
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
      ) : null}

      {/* Quick Context Footer when in focused Scripts view */}
      {props.sectionMode === "scripts" && props.onSelectStudyFocus ? (
        <div className="tl-studio-quick-links">
          {hasMx3File ? (
            <button
              type="button"
              className="tl-quick-link-card"
              onClick={() => props.onSelectStudyFocus?.({ kind: "oracle" })}
            >
              <FlaskConical size={15} style={{ color: "var(--fm-warning, #f9e2af)" }} aria-hidden="true" />
              <div>
                <strong>Wzorzec z MuMax3 Oracle</strong>
                <span>
                  {oracleRef?.found
                    ? `Gotowy (OVF ${oracleRef.ovf_summary?.grid_nodes.join("×") ?? "OK"})`
                    : "Uruchom MuMax3, aby wyznaczyć wartości końcowe"}
                </span>
              </div>
              <ArrowRight size={13} aria-hidden="true" />
            </button>
          ) : null}
          <button
            type="button"
            className="tl-quick-link-card"
            onClick={() => props.onSelectStudyFocus?.({ kind: "criteria" })}
          >
            <CheckCircle2 size={15} style={{ color: "var(--fm-success, #a6e3a1)" }} aria-hidden="true" />
            <div>
              <strong>Kryteria i tolerancje ({assertionRows.length})</strong>
              <span>Wartości oczekiwane, tolerancje atol/rtol oraz symulacja dry-run</span>
            </div>
            <ArrowRight size={13} aria-hidden="true" />
          </button>
        </div>
      ) : null}

      {/* MuMax3 Oracle Calibration & Reference Card (when reference.mx3 is present) */}
      {hasMx3File && (!props.sectionMode || props.sectionMode === "all" || props.sectionMode === "oracle") ? (
        <div className="tl-surface-card" data-testid="definition-oracle-calibration-card">
          <div className="tl-surface-card__header" style={{ marginBottom: 8 }}>
            <div>
              <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                <FlaskConical size={15} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
                <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                  Wzorzec z MuMax3 Oracle (automatyczny odczyt OVF + table.txt)
                </h3>
                {oracleRef?.inflight_run || runningOracleCalibration ? (
                  <span className="tl-pill tl-pill--warn">
                    <RefreshCw size={11} className="tl-spin" aria-hidden="true" /> W trakcie ({oracleRef?.inflight_run?.status ?? "queued"})
                  </span>
                ) : oracleRef?.found ? (
                  <span className="tl-pill tl-pill--ok">
                    Gotowy{oracleRef.gpu_model ? ` · ${oracleRef.gpu_model}` : ""}
                  </span>
                ) : (
                  <span className="tl-pill">
                    {loadingOracleRef ? "Sprawdzanie…" : !oracleScriptSha && dirtyFiles["reference.mx3"]
                      ? "Zmodyfikowany skrypt — uruchom kalibrację tej wersji" : "Brak zapisanego wyniku dla bieżącego .mx3"}
                  </span>
                )}
              </div>
              <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
                {oracleRef?.found ? (
                  <>
                    Wartości: <code>observables.json</code>
                    {oracleRef.ovf_summary
                      ? ` · OVF: ${oracleRef.ovf_summary.file} (${oracleRef.ovf_summary.grid_nodes.join("×")}, ${oracleRef.ovf_summary.format})`
                      : ""}
                    {oracleRef.lab_run_id ? ` · bieg ${oracleRef.lab_run_id}` : ""}
                  </>
                ) : (
                  "Nie znasz wartości oczekiwanych? Uruchom samo MuMax3, aby automatycznie zmierzyć końcowe m.average() z pliku .ovf oraz energie, a następnie użyj ich jako wzorzec dla Fullmaga."
                )}
              </p>
              {oracleRef?.ovf_summary?.ovf_masked_geometry ? (
                <p style={{ margin: "4px 0 0", fontSize: 11.5, color: "var(--fm-warning, #f59e0b)" }}>
                  Wykryto geometrię z maską (aktywne komórki:{" "}
                  {(oracleRef.ovf_summary.active_fraction * 100).toFixed(1)}%). Kanoniczne{" "}
                  <code>mx_final/my_final/mz_final</code> odpowiadają średniej po aktywnych komórkach
                  magnetycznych (zgodnej z Fullmagiem); pełna średnia siatki z próżnią jest zapisana pod{" "}
                  <code>ovf_grid_*</code>.
                </p>
              ) : null}
            </div>
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ fontSize: 12, paddingInline: 11 }}
                disabled={!mx3Source?.trim() || runningOracleCalibration || savingVersion || Boolean(oracleRef?.inflight_run)}
                onClick={() => void handleRunMumaxCalibration(Boolean(oracleRef?.found))}
                data-testid="definition-run-mumax-calibration-btn"
              >
                {runningOracleCalibration || oracleRef?.inflight_run ? (
                  <RefreshCw size={12} className="tl-spin" aria-hidden="true" />
                ) : (
                  <Play size={12} aria-hidden="true" />
                )}
                <span>
                  {oracleRef?.found
                    ? "Przelicz ponownie w MuMax3"
                    : "Uruchom MuMax3, aby wyznaczyć wartości końcowe"}
                </span>
              </button>
            </div>
          </div>

          {oracleRef?.found ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }} data-testid="definition-oracle-measured-list">
                {CALIBRATION_OBSERVABLE_CATALOG.filter(
                  (item) => typeof oracleRef.observables[item.field] === "number",
                ).map((item) => {
                  const val = oracleRef.observables[item.field]!;
                  const isZeroEnergy = item.isEnergy && Math.abs(val) <= 1e-30;
                  const checked = selectedCalibFields.includes(item.field);
                  return (
                    <label
                      key={item.field}
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        padding: "4px 9px",
                        borderRadius: 6,
                        border: "1px solid var(--fm-border-subtle)",
                        background: checked ? "var(--fm-bg-selected)" : "var(--fm-field-bg)",
                        fontSize: 11.5,
                        cursor: "pointer",
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => handleToggleCalibField(item.field)}
                        data-testid={`calib-check-${item.field}`}
                      />
                      <code style={{ fontWeight: 600 }}>{item.field}</code>
                      <span className="tl-mono">
                        = {formatScientific(val, 5)} {item.unit !== "1" ? item.unit : ""}
                      </span>
                      {isZeroEnergy ? (
                        <span style={{ fontSize: 10.5, color: "var(--fm-text-muted)" }}>
                          (0 J — nieaktywne)
                        </span>
                      ) : null}
                    </label>
                  );
                })}
              </div>
              <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ fontSize: 11.5, paddingInline: 10 }}
                  disabled={selectedCalibFields.length === 0}
                  onClick={() => handleApplyCalibration("parity")}
                  data-testid="definition-apply-oracle-parity-btn"
                >
                  Ustaw wybrane ({selectedCalibFields.length}) jako dynamiczny wzorzec MuMax3 (parity.close)
                </button>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ fontSize: 11.5, paddingInline: 10 }}
                  disabled={!freezeArtifact || selectedCalibFields.length === 0}
                  onClick={() => handleApplyCalibration("freeze")}
                  data-testid="definition-freeze-oracle-numeric-btn"
                >
                  Zamroź wybrane ({selectedCalibFields.length}) jako stałe wartości (numeric.close)
                </button>
                {!freezeArtifact ? <span className="tl-field-help">Zamrożenie wymaga potwierdzonego pliku observables.json tej próby.</span> : null}
              </div>
            </div>
          ) : null}
        </div>
      ) : null}

      {/* Explicit Expected Values & Tolerances Table + Dry-run Evaluator */}
      {(!props.sectionMode || props.sectionMode === "all" || props.sectionMode === "criteria") ? (
      <div className="tl-surface-card">
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Oczekiwane wyniki, wzorce i tolerancje ({assertionRows.length})
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              Wybierz dla każdego kryterium stałą wartość (<code>numeric.close</code>) albo dynamiczny
              wzorzec z <strong>MuMax3 Oracle</strong> (<code>parity.close</code>) oraz tolerancje (<code>atol</code> / <code>rtol</code>).
            </p>
          </div>
          <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
            {hasMx3File ? (
              <>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ fontSize: 11.5, paddingInline: 9 }}
                  onClick={() => handleAppendOraclePreset("m_average")}
                  data-testid="definition-preset-oracle-m-avg-btn"
                >
                  <Plus size={12} aria-hidden="true" />
                  <span>m.average() z MuMax3</span>
                </button>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ fontSize: 11.5, paddingInline: 9 }}
                  onClick={() => handleAppendOraclePreset("energies")}
                  data-testid="definition-preset-oracle-energies-btn"
                >
                  <Plus size={12} aria-hidden="true" />
                  <span>Energie z MuMax3</span>
                </button>
                <button
                  type="button"
                  className="fm-button fm-button--secondary"
                  style={{ fontSize: 11.5, paddingInline: 9 }}
                  onClick={handleAddOracleParityAssertion}
                  data-testid="definition-add-oracle-parity-btn"
                >
                  <Plus size={12} aria-hidden="true" />
                  <span>Kryterium MuMax3</span>
                </button>
              </>
            ) : null}
            <button
              type="button"
              className="fm-button fm-button--secondary"
              style={{ fontSize: 11.5, paddingInline: 9 }}
              onClick={handleAddNumericAssertion}
              data-testid="definition-add-assertion-btn"
            >
              <Plus size={12} aria-hidden="true" />
              <span>Dodaj stałe kryterium</span>
            </button>
          </div>
        </div>

        <div className="tl-table-scroll tl-criteria-table-wrap" tabIndex={0} role="region" aria-label="Tabela asercji i wartości oczekiwanych">
          <table className="tl-table tl-criteria-table">
            <thead>
              <tr>
                <th scope="col" className="tl-crit-col-id">ID</th>
                <th scope="col" className="tl-crit-col-source">Źródło / Rodzaj</th>
                <th scope="col" className="tl-crit-col-field">Artefakt : Obserwabla</th>
                <th scope="col" className="tl-crit-col-expected">Oczekiwana wartość / Baza</th>
                <th scope="col" className="tl-crit-col-tol">atol</th>
                <th scope="col" className="tl-crit-col-tol">rtol</th>
                <th scope="col" className="tl-crit-col-unit">Jedn.</th>
                <th scope="col" className="tl-crit-col-act" aria-label="Akcje" />
              </tr>
            </thead>
            <tbody>
              {assertionRows.map((row, idx) => {
                const baseline = editableParitySource(row);
                const otherBaseline = baseline && baseline !== "oracle_mumax3" ? baseline : null;
                const oracleObservedVal = baseline === "oracle_mumax3"
                  ? oracleRef?.observables[row.referenceField || row.field] : undefined;
                return (
                <tr key={`${row.assertion_id}-${idx}`}>
                  <td data-label="ID" className="tl-crit-col-id">
                    <input
                      className="tl-input tl-input--mono"
                      style={{ height: 30, fontSize: 12 }}
                      value={row.assertion_id}
                      disabled={row.kind !== "numeric.close" && row.kind !== "parity.close"}
                      onChange={(e) => handleUpdateAssertion(idx, { assertion_id: e.target.value })}
                    />
                  </td>
                  <td data-label="Źródło" className="tl-crit-col-source">
                    {hasMx3File && (row.kind === "numeric.close" || row.kind === "parity.close") ? (
                      <select
                        className="tl-select"
                        style={{ height: 30, fontSize: 12 }}
                        aria-label={`Źródło wartości oczekiwanej dla ${row.assertion_id}`}
                        value={otherBaseline ?? row.kind}
                        onChange={(e) =>
                          handleSwitchAssertionKind(
                            idx,
                            e.target.value as "numeric.close" | "parity.close",
                          )
                        }
                        data-testid={`def-kind-select-${idx}`}
                      >
                        {otherBaseline ? <option value={otherBaseline}>{otherBaseline === "baseline_variant" ? "Wariant bazowy" : "Wzorzec analityczny"}</option> : null}
                        <option value="numeric.close">Stała wartość (numeric.close)</option>
                        <option value="parity.close">MuMax3 Oracle (parity.close)</option>
                      </select>
                    ) : (
                      <span className="tl-pill tl-pill--mono">{row.kind}</span>
                    )}
                  </td>
                  <td data-label="Artefakt : Obserwabla" className="tl-crit-col-field">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <div className="tl-crit-artifact-pair">
                        <input
                          className="tl-input tl-input--mono"
                          style={{ height: 30, fontSize: 12 }}
                          value={row.artifact}
                          onChange={(e) => handleUpdateAssertion(idx, { artifact: e.target.value })}
                        />
                        <input
                          className="tl-input tl-input--mono"
                          style={{ height: 30, fontSize: 12 }}
                          value={row.field}
                          onChange={(e) => handleUpdateAssertion(idx, { field: e.target.value })}
                        />
                      </div>
                    ) : (
                      <span style={{ fontSize: 12, color: "var(--fm-text-secondary)" }}>
                        {row.description || "Potwierdzenie wykonania bez cichego fallbacku"}
                      </span>
                    )}
                  </td>
                  <td data-label="Wartość / Baza" className="tl-crit-col-expected">
                    {row.kind === "numeric.close" ? (
                      <div>
                        <input
                          className="tl-input tl-input--mono tl-input--numeric"
                          style={{ height: 30, fontSize: 12 }}
                          placeholder={row.referenceSha256 ? `sha:${row.referenceSha256.slice(0, 6)}` : "np. 0"}
                          value={row.expectedValue}
                          onChange={(e) => handleUpdateAssertion(idx, { expectedValue: e.target.value })}
                          data-testid={`def-expected-val-${idx}`}
                        />
                        {row.oracleRunId ? (
                          <div style={{ fontSize: 10.5, color: "var(--fm-text-muted)", marginTop: 2 }}>
                            MuMax3{row.oracleArtifactPath ? ` · ${row.oracleArtifactPath}` : ""}
                            {row.oracleArtifactSha256 ? ` (${row.oracleArtifactSha256.slice(0, 6)})` : ""}
                          </div>
                        ) : null}
                      </div>
                    ) : row.kind === "parity.close" ? (
                      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                        <span className="tl-pill tl-pill--solver" style={{ fontSize: 11 }}>
                          {typeof oracleObservedVal === "number"
                            ? `Oracle: ${formatScientific(oracleObservedVal, 5)}`
                            : otherBaseline === "baseline_variant" ? "Z wariantu bazowego" : otherBaseline === "analytical" ? "Ze wzorca analitycznego" : "Z MuMax3 Oracle"}
                        </span>
                        <input
                          className="tl-input tl-input--mono"
                          style={{ height: 24, fontSize: 11 }}
                          aria-label={`Pole bazowe dla ${row.assertion_id}`}
                          placeholder="pole bazowe"
                          value={row.referenceField}
                          onChange={(e) => handleUpdateAssertion(idx, { referenceField: e.target.value })}
                          data-testid={`def-baseline-field-${idx}`}
                        />
                      </div>
                    ) : (
                      <span className="tl-mono">—</span>
                    )}
                  </td>
                  <td data-label="atol" className="tl-crit-col-tol">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <input
                        className="tl-input tl-input--mono tl-input--numeric"
                        style={{ height: 30, fontSize: 12 }}
                        value={row.atol}
                        onChange={(e) => handleUpdateAssertion(idx, { atol: e.target.value })}
                        data-testid={`def-atol-${idx}`}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  <td data-label="rtol" className="tl-crit-col-tol">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <input
                        className="tl-input tl-input--mono tl-input--numeric"
                        style={{ height: 30, fontSize: 12 }}
                        value={row.rtol}
                        onChange={(e) => handleUpdateAssertion(idx, { rtol: e.target.value })}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  <td data-label="Jedn." className="tl-crit-col-unit">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <input
                        className="tl-input tl-input--mono"
                        style={{ height: 30, fontSize: 12 }}
                        value={row.unit}
                        onChange={(e) => handleUpdateAssertion(idx, { unit: e.target.value })}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  <td data-label="Akcje" className="tl-crit-col-act">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <button
                        type="button"
                        className="fm-button fm-button--ghost"
                        style={{ padding: 4, minHeight: 28 }}
                        aria-label={`Usuń asercję ${row.assertion_id}`}
                        onClick={() => handleRemoveAssertion(idx)}
                      >
                        <Trash2 size={13} aria-hidden="true" />
                      </button>
                    ) : null}
                  </td>
                </tr>
                );
              })}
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
      ) : null}

      {/* Importer Fidelity Diagnostics History if present */}
      {(!props.sectionMode || props.sectionMode === "all" || props.sectionMode === "scripts") &&
      version.fidelity_diagnostics &&
      version.fidelity_diagnostics.length > 0 ? (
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
