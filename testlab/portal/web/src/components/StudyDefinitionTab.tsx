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
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";

import type {
  DraftCriteriaEvalResponse,
  Mx3TranslateResponse,
  NumericCloseAssertion,
  OracleReferenceResponse,
  ScenarioDetailRecord,
  ScenarioDraftInput,
  ScenarioVersionRecord,
} from "@testlab/contracts";
import { StudyRunPages, type StudyRuns } from "./StudyRunPages";
import { usePortalReadOnly } from "../hooks/usePortalReadOnly";
import { useToolbarRovingFocus } from "../hooks/useToolbarRovingFocus";
import { createSubmissionKey } from "../model/draftFormModel";
import { testlabApi } from "../api/client";
import { FEM_AUTOMESH_PREVIEW_KEY, inferEditorLanguageFromFilename, resolveFileFocus } from "../editor/fileSelection";
import {
  buildNumericAssertionsFromMx3Expects,
  createFemPreviewRequest,
  createMx3TranslationScope,
  DEFAULT_STUDY_AIRBOX,
  isPhysicalSolverStudy,
  mx3ImportFailure,
  mx3ImportSummary,
  mx3ScriptConflict,
  formatScientific,
  presentFemPreview,
  resolveComparePairSelection,
  watchFemPreview,
  type FemPreviewResult,
} from "../model/v3Helpers";
import { FullmagCodeEditor } from "./FullmagCodeEditor";
import { ConfirmDialog } from "./ConfirmDialog";
import {
  appendOraclePresetRows,
  applyMx3SourceEditToCriteria,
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
  refreshDefinitionCriteria,
  replacedMx3Criteria,
  retainedDefinitionRows,
  switchEditableRowKind,
  toEditableRows,
  updateEditableAssertion,
  watchOracleReference,
  type SavedOracleScript,
  type EditableAssertionRow,
  type StudyLiveScriptDraft,
} from "../model/studyDefinitionDraft";
import { Mx3ExpectReview, Mx3ImportSummary } from "./Mx3ExpectReview";
import type {
  StudyDefinitionSectionMode,
  StudyNodeFocus,
} from "../model/studyStudioModel";

const DEFAULT_ATTACHED_MX3_TEMPLATE = `// Wklej skrypt MuMax3 (.mx3), a następnie wybierz „Analizuj .mx3”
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
  readonly studyRuns: StudyRuns;
  readonly liveDraft?: StudyLiveScriptDraft | null;
  readonly studyFocus?: StudyNodeFocus;
  readonly sectionMode?: StudyDefinitionSectionMode;
  readonly onSelectStudyFocus?: (focus: StudyNodeFocus) => void;
  readonly onOracleStatusChange?: (status: "ready" | "running" | "missing" | null) => void;
  readonly oracleRefresh?: number;
  readonly onOracleCalibrationStarted: (versionId: string) => void;
  readonly onVersionCreated: (updated: ScenarioDetailRecord, newVersionId: string) => void;
  readonly onDraftScriptsChange?: (draft: StudyLiveScriptDraft | null) => void;
  readonly onDirtyChange?: (dirty: boolean) => void;
  readonly onBusyChange?: (busy: boolean) => void;
  readonly planDirty?: boolean;
  readonly onProceedToVariants?: () => void;
}

export function StudyDefinitionTab(props: StudyDefinitionTabProps) {
  const readOnly = usePortalReadOnly();
  const { scenario, version } = props;
  const isSolver = version.mode === "solver_headless";
  const fileTabsId = useId();
  const fileTablistRef = useRef<HTMLDivElement>(null);
  const activeFileTab = useRef<HTMLButtonElement>(null);
  const [confirmation, setConfirmation] = useState<{
    title: string; message: string; confirmLabel: string; apply: () => void;
  } | null>(null);
  const [filesState, setFilesState] = useState<{ versionId: string; files: string[] }>({
    versionId: "",
    files: [],
  });
  const [activeFile, setActiveFile] = useState<string>("");
  const [fileContents, setFileContents] = useState<Record<string, string>>({});
  const [dirtyFiles, setDirtyFiles] = useState<Record<string, boolean>>({});
  const [loadingFile, setLoadingFile] = useState(false);
  const [reloadTick, setReloadTick] = useState(0);
  const [retryRead, setRetryRead] = useState(0);
  const [fileError, setFileError] = useState<string | null>(null);
  const loadedFilesRef = useRef<Set<string>>(new Set());
  const originalFilesRef = useRef(new Map<string, string>());

  const [assertionRows, setAssertionRows] = useState<EditableAssertionRow[]>(() =>
    toEditableRows(version.manifest.assertions),
  );
  const [assertionsDirty, setAssertionsDirty] = useState(false);
  const pendingRowFocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!pendingRowFocus.current) return;
    document.getElementById(`${fileTabsId}-criterion-${pendingRowFocus.current}`)?.focus();
    pendingRowFocus.current = null;
  }, [assertionRows, fileTabsId]);
  const [criteriaSource, setCriteriaSource] = useState<string | null>(null);

  // Dry-run draft criteria evaluator state
  const [dryRunLabRunId, setDryRunLabRunId] = useState<string>("");
  const [evaluatingDry, setEvaluatingDry] = useState(false);
  const [dryResult, setDryResult] = useState<DraftCriteriaEvalResponse | null>(null);
  const dryRunRevision = useRef(0);

  // Save new version state
  const [submissionKey] = useState(createSubmissionKey);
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
  const [editorLayout, setEditorLayout] = useState<"split" | "files">("files");
  const [leftCompareFile, setLeftCompareFile] = useState<string>("");
  const [rightCompareFile, setRightCompareFile] = useState<string>("");
  const [translationMode, setTranslationMode] = useState<"analysis" | "translate" | "criteria" | null>(null);
  const translating = translationMode !== null;
  const [translationScope] = useState(createMx3TranslationScope);
  const [analysis, setAnalysis] = useState<{ source: string; result: Mx3TranslateResponse } | null>(null);
  const [liveTranslation, setLiveTranslation] = useState<Mx3TranslateResponse | null>(null);
  const [femPreviewResult, setFemPreviewResult] = useState<FemPreviewResult | null>(null);
  const [previousEntrypointBeforeTranslate, setPreviousEntrypointBeforeTranslate] = useState<{
    readonly content: string;
    readonly wasDirty: boolean;
    readonly assertionRows: readonly EditableAssertionRow[];
    readonly assertionsWereDirty: boolean;
    readonly criteriaSource: string | null;
    readonly translation: Mx3TranslateResponse | null;
  } | null>(null);

  const onDraftScriptsChangeRef = useRef(props.onDraftScriptsChange);
  onDraftScriptsChangeRef.current = props.onDraftScriptsChange;
  const liveDraftRef = useRef(props.liveDraft);
  liveDraftRef.current = props.liveDraft;
  const skipDraftHydrateOnReloadRef = useRef(false);

  const filesReady = filesState.versionId === version.version_id;
  const files = filesReady ? filesState.files : [];
  const effectiveFiles = Array.from(
    new Set([
      ...(filesReady && !files.includes(version.entrypoint) ? [version.entrypoint] : []),
      ...(fileContents["reference.mx3"] !== undefined && !files.includes("reference.mx3")
        ? ["reference.mx3"]
        : []),
      ...files,
    ]),
  );
  const hasMx3File = isSolver && effectiveFiles.includes("reference.mx3");
  const isDraftAttachedMx3 =
    isSolver && fileContents["reference.mx3"] !== undefined && !files.includes("reference.mx3");
  const mx3Source = isSolver ? fileContents["reference.mx3"] : undefined;
  const reviewedSource = analysis && analysis.source === mx3Source ? analysis.result : null;
  const stepId = version.manifest.steps[0]?.step_id ?? "run_study";
  const sourceCriteriaStale = filesReady && hasMx3File && mx3Source !== (criteriaSource ?? savedMx3?.content)
    && retainedDefinitionRows(assertionRows, stepId).length !== assertionRows.length;
  const entrypointMissing = filesReady && !fileContents[version.entrypoint]?.trim();
  const saveBlocked = readOnly || props.planDirty || !filesReady || entrypointMissing || sourceCriteriaStale || savingVersion || translating;
  const oracleScriptSha = savedOracleScriptSha(version.version_id, mx3Source, savedMx3);
  const oracleRef = oracleReferenceForSource(receivedOracleRef, {
    scenarioId: scenario.scenario_id, versionId: version.version_id, scriptSha256: oracleScriptSha,
  });
  const freezeArtifact = oracleObservableArtifact(oracleRef);
  const supportsFemPreview = !readOnly && version.mode === "solver_headless" && isPhysicalSolverStudy(scenario)
    && version.entrypoint.endsWith(".py");
  const isTranslatedFdm = liveTranslation != null && fileContents[version.entrypoint] === liveTranslation.study_py;
  const baseLabel = !isSolver ? "Test Playwright" : isTranslatedFdm ? "Fullmag FDM" : "Skrypt bazowy Fullmag";
  const canSplitCompare = effectiveFiles.length >= 2 || hasMx3File || supportsFemPreview;

  const compareOptions = [
    ...effectiveFiles.map((relPath) => ({
      key: relPath,
      label:
        isSolver && relPath === "reference.mx3"
          ? "MuMax3 (reference.mx3)"
          : relPath === version.entrypoint
            ? `${baseLabel} (${relPath})`
            : isSolver && relPath === "observables.py"
              ? "Analiza i obserwable (observables.py)"
              : relPath,
    })),
    ...(supportsFemPreview
      ? [{ key: FEM_AUTOMESH_PREVIEW_KEY, label: "Fullmag FEM" }]
      : []),
  ];
  const preferredLeftFile = isSolver && effectiveFiles.includes("reference.mx3")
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
  const onFileTabsKeyDown = useToolbarRovingFocus(fileTablistRef, {
    itemSelector: '[role="tab"]:not(:disabled)',
    orientation: "horizontal",
    activateOnFocus: true,
    deps: [effectiveFiles.join("|"), activeFile, editorLayout],
  });

  const selectRightComparison = (key: string) => {
    if (key === comparePair.leftKey) setLeftCompareFile(comparePair.rightKey);
    setRightCompareFile(key);
  };

  const selection = resolveFileFocus({
    focus: props.studyFocus,
    files: filesReady ? effectiveFiles : [],
    entrypoint: version.entrypoint,
    solver: isSolver,
    supportsFem: supportsFemPreview,
  });
  const selectedFile = selection?.file;
  const selectedRight = selection?.layout === "split" ? selection.right : undefined;
  useLayoutEffect(() => {
    if (!selectedFile) return;
    if (selectedRight) {
      setEditorLayout("split");
      setLeftCompareFile(selectedFile);
      setRightCompareFile(selectedRight);
    } else {
      setEditorLayout("files");
      setActiveFile(selectedFile);
    }
  }, [selectedFile, selectedRight]);

  useEffect(() => {
    if (props.studyFocus?.kind === "file" && editorLayout === "files" && activeFile === selectedFile) {
      activeFileTab.current?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [activeFile, selectedFile, editorLayout, props.studyFocus?.kind]);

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
    originalFilesRef.current = new Map(Object.entries(pendingFiles).filter(([p]) => !draftForVersion?.dirtyFiles?.[p]));
    setFilesState({ versionId: "", files: [] });
    setActiveFile("");
    setFileContents(pendingFiles);
    setDirtyFiles({ ...draftForVersion?.dirtyFiles });
    setLoadingFile(true);
    setFileError(null);
    setConfirmation(null);
    setCriteriaSource(draftForVersion?.criteriaSource ?? null);
    setAssertionRows(draftForVersion ? [...draftForVersion.assertionRows] : toEditableRows(version.manifest.assertions));
    setAssertionsDirty(draftForVersion?.assertionsDirty ?? false);
    setTranslationMode(null);
    setDryResult(null);
    setStatusMessage(null);
    setErrorMessage(null);
    setAnalysis(null);
    setLiveTranslation(draftForVersion?.translation ?? null);
    setPreviousEntrypointBeforeTranslate(null);
    setOracleRef(null);
    setSavedMx3(null);
    setSelectedCalibFields([]);
    setRunningOracleCalibration(false);
    lastOracleAttemptRef.current = null;
    setLeftCompareFile("");
    setRightCompareFile("");

    void testlabApi
      .listVersionFiles(version.version_id)
      .then(async (listedPaths) => {
        if (cancelled) return;
        const list = [...new Set([...listedPaths, ...version.package_files])];
        const hasMx3InPkg = isSolver && (list.includes("reference.mx3") || draftForVersion?.mx3Source != null);

        // A dirty restored file still needs its original bytes for exact undo detection.
        const preloadPaths = list.filter(path =>
          (path === "reference.mx3" && isSolver) ||
          draftForVersion?.dirtyFiles?.[path] ||
          (pendingFiles[path] === undefined && (path === version.entrypoint || (isSolver && path === "observables.py"))),
        );
        const loaded = await Promise.all(preloadPaths.map(async path =>
          [path, await testlabApi.readVersionFile(version.version_id, path)] as const,
        ));
        if (cancelled) return;
        const nextMap: Record<string, string> = Object.create(null);
        if (!list.includes(version.entrypoint)) nextMap[version.entrypoint] = "";
        for (const [path, file] of loaded) {
          loadedFilesRef.current.add(`${version.version_id}::${path}`);
          originalFilesRef.current.set(path, file.content);
          nextMap[path] = file.content;
          if (path === "reference.mx3" && isSolver) {
            setSavedMx3({ versionId: version.version_id, content: file.content, sha256: file.sha256 });
          }
        }
        setLoadingFile(false);
        setFilesState({ versionId: version.version_id, files: list });
        setEditorLayout(hasMx3InPkg ? "split" : "files");
        setActiveFile(hasMx3InPkg ? "reference.mx3" : version.entrypoint);
        setFileContents(prev => ({ ...nextMap, ...prev }));
      })
      .catch((err) => {
        if (!cancelled) {
          setLoadingFile(false);
          setFileError(err instanceof Error ? err.message : String(err));
        }
      });

    return () => {
      cancelled = true;
      translationScope.invalidate();
    };
  }, [scenario.scenario_id, version.version_id, reloadTick, translationScope, isSolver]);

  // Publish only a hydrated package so a mount cannot clear a pending draft.
  useEffect(() => {
    if (filesState.versionId !== version.version_id) return;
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
        sourceCriteriaStale,
        criteriaSource,
        translation: liveTranslation,
      });
    }
  }, [fileContents, dirtyFiles, filesState.versionId, version.version_id, version.entrypoint, assertionRows, assertionsDirty, sourceCriteriaStale, criteriaSource, liveTranslation]);

  const studyPy = fileContents[version.entrypoint] ?? "";
  const referenceMx3 = fileContents["reference.mx3"] ?? null;
  const showScripts = !isSolver || !props.sectionMode || props.sectionMode === "all" || props.sectionMode === "scripts";
  const showFemPreview = supportsFemPreview && showScripts && editorLayout === "split" &&
    (comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY || comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY);
  const femPreviewRequest = useMemo(() => {
    if (!showFemPreview || filesState.versionId !== version.version_id) return null;
    return createFemPreviewRequest(studyPy, referenceMx3, DEFAULT_STUDY_AIRBOX, liveTranslation);
  }, [showFemPreview, filesState.versionId, version.version_id, studyPy, referenceMx3, liveTranslation]);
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
    setFileError(null);
    if (toFetch.length === 0) {
      setLoadingFile(false);
      return;
    }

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
            originalFilesRef.current.set(relPath, content);
            patch[relPath] = content;
          }
          setFileContents((prev) => ({ ...patch, ...prev }));
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setFileError(err instanceof Error ? err.message : String(err));
        }
      })
      .finally(() => {
        if (!cancelled) setLoadingFile(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeFile, editorLayout, comparePair.leftKey, comparePair.rightKey, filesState.versionId, filesState.files, version.version_id, retryRead]);

  useEffect(() => {
    const scenarioRuns = props.studyRuns.runs;
    setDryRunLabRunId((prev) => {
      if (prev && scenarioRuns.some((r) => r.lab_run_id === prev)) {
        return prev;
      }
      return scenarioRuns[0]?.lab_run_id ?? "";
    });
  }, [props.studyRuns.runs]);

  useEffect(() => {
    setDryResult(null);
    setEvaluatingDry(false);
    return () => { dryRunRevision.current++; };
  }, [dryRunLabRunId, assertionRows, sourceCriteriaStale, version.version_id]);

  const invalidateTranslation = () => {
    translationScope.invalidate();
    setTranslationMode(null);
    setPreviousEntrypointBeforeTranslate(null);
  };
  const discardSourceCriteria = () => {
    const kept = retainedDefinitionRows(assertionRows, stepId);
    if (kept.length !== assertionRows.length) {
      setAssertionRows(kept);
      setAssertionsDirty(true);
    }
    setAnalysis(null);
    setLiveTranslation(null);
  };

  const handleEditFile = (relPath: string, nextText: string) => {
    if (
      !relPath ||
      savingVersion ||
      fileContents[relPath] === undefined ||
      relPath === "scenario.yaml" ||
      relPath === FEM_AUTOMESH_PREVIEW_KEY ||
      fileContents[relPath] === nextText
    ) {
      return;
    }
    if (relPath === "reference.mx3" || relPath === version.entrypoint) invalidateTranslation();
    if (isSolver && relPath === "reference.mx3") {
      setAnalysis(null);
      setLiveTranslation(null);
      const baselineMx3 =
        criteriaSource ?? savedMx3?.content ?? originalFilesRef.current.get("reference.mx3") ?? null;
      setAssertionRows((prev) => applyMx3SourceEditToCriteria(prev, nextText, baselineMx3));
    }
    setStatusMessage(null);
    setFileContents((prev) => ({ ...prev, [relPath]: nextText }));
    setDirtyFiles((prev) => ({ ...prev, [relPath]: originalFilesRef.current.get(relPath) !== nextText }));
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
    setCriteriaSource(null);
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

  const applyTranslation = (result: Mx3TranslateResponse, updateScript: boolean) => {
    const independent = retainedDefinitionRows(assertionRows, stepId);
    const imported = buildNumericAssertionsFromMx3Expects(result.extracted_expects, stepId, independent.map(row => row.assertion_id));
    const next = refreshDefinitionCriteria(assertionRows, stepId, imported);
    const priorPy = fileContents[version.entrypoint];
    if (priorPy === undefined) return;
    const replaceScript = updateScript && mx3ScriptConflict(priorPy, result.study_py);
    const scriptChanged = updateScript && priorPy !== result.study_py;
    const replaced = replacedMx3Criteria(assertionRows, next);
    const criteriaChanged = replaced.length > 0 || next.length !== assertionRows.length
      || next.some((row, i) => row.sourceLine !== assertionRows[i]?.sourceLine);
    const apply = () => {
      if (scriptChanged || criteriaChanged) {
        setPreviousEntrypointBeforeTranslate({
          content: priorPy,
          wasDirty: Boolean(dirtyFiles[version.entrypoint]),
          assertionRows,
          assertionsWereDirty: assertionsDirty,
          criteriaSource,
          translation: liveTranslation,
        });
      }
      setAnalysis(null);
      setLiveTranslation(result);
      setCriteriaSource(mx3Source ?? null);
      // A source-only edit can leave the values intact but invalidate the previous review.
      if (criteriaChanged || sourceCriteriaStale) setAssertionRows(next);
      if (criteriaChanged) setAssertionsDirty(true);
      if (scriptChanged) {
        setFileContents(prev => ({ ...prev, [version.entrypoint]: result.study_py }));
        setDirtyFiles(prev => ({ ...prev, [version.entrypoint]: originalFilesRef.current.get(version.entrypoint) !== result.study_py }));
        setLeftCompareFile("reference.mx3");
        setRightCompareFile(version.entrypoint);
        setEditorLayout("split");
      }
      setStatusMessage(scriptChanged
        ? `Zaktualizowano ${version.entrypoint} w szkicu.`
        : criteriaChanged ? `Odświeżono kryteria. Kod ${version.entrypoint} pozostał bez zmian.`
          : "Skrypt i kryteria pozostały bez zmian.");
    };
    if (replaceScript || replaced.length > 0) {
      setConfirmation({
        title: replaceScript ? `Zastąpić kod w ${version.entrypoint}?` : "Zastąpić kryteria z .mx3?",
        message: [
          replaceScript && "Nowa translacja zastąpi cały skrypt, w tym ręcznie dodane funkcje.",
          replaced.length > 0 && `Te kryteria zmienią wartości lub znikną z tabeli: ${replaced.join(", ")}.`,
          "Po anulowaniu możesz przejrzeć analizę bez zmian w szkicu.",
        ].filter(Boolean).join(" "),
        confirmLabel: replaceScript ? "Zastąp skrypt i odśwież kryteria" : "Zastąp kryteria",
        apply,
      });
    } else {
      apply();
    }
  };

  const handleTranslateMx3 = async (mode: "analysis" | "criteria" | "translate" = "translate") => {
    if (!mx3Source?.trim()) {
      setErrorMessage("Uzupełnij kod w pliku reference.mx3.");
      return;
    }
    setErrorMessage(null);
    setStatusMessage(null);
    // Apply the exact translation the user reviewed. Explicit analysis always
    // retries the importer, as do edits, diagnostics and offline translations.
    if (mode !== "analysis" && reviewedSource?.translator_source === "fullmag_importer"
        && reviewedSource.fidelity_status === "verified" && !reviewedSource.diagnostics.length
        && !mx3ImportFailure(reviewedSource)) {
      applyTranslation(reviewedSource, mode === "translate");
      return;
    }
    const current = translationScope.begin();
    setTranslationMode(mode);
    setAnalysis(null);
    try {
      const result = await testlabApi.translateMx3(mx3Source);
      if (!current()) return;
      setAnalysis({ source: mx3Source, result });
      if (mode !== "analysis" && !mx3ImportFailure(result)) applyTranslation(result, mode === "translate");
    } catch (err) {
      if (current()) setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      if (current()) setTranslationMode(null);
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
    setCriteriaSource(previousEntrypointBeforeTranslate.criteriaSource);
    setAnalysis(null);
    setLiveTranslation(previousEntrypointBeforeTranslate.translation);
    setPreviousEntrypointBeforeTranslate(null);
    setStatusMessage(
      `Przywrócono poprzednią zawartość ${version.entrypoint} oraz tabelę kryteriów (reference.mx3 pozostaje bez zmian).`,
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
    let index = 1;
    const ids = new Set(assertionRows.map(row => row.assertion_id.trim()));
    while (ids.has(`metric_${index}`)) index++;
    const id = `metric_${index}`;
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
    pendingRowFocus.current = row!.rowKey;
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
    pendingRowFocus.current = nextRow.rowKey;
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
    const editable = (row: EditableAssertionRow) => row.kind === "numeric.close" || row.kind === "parity.close";
    const next = assertionRows.slice(idx + 1).find(editable) ?? assertionRows.slice(0, idx).findLast(editable);
    pendingRowFocus.current = next?.rowKey ?? null;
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
        : `Zapisz nową wersję, aby zachować stałe wartości z MuMax3 Oracle wraz z ich źródłem.`,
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
    if (!dryRunLabRunId || sourceCriteriaStale) return;
    const revision = ++dryRunRevision.current;
    setDryResult(null);
    setEvaluatingDry(true);
    setErrorMessage(null);
    try {
      const built = buildAssertionsFromEditable(assertionRows);
      const res = await testlabApi.evaluateDraftCriteria(scenario.scenario_id, {
        lab_run_id: dryRunLabRunId,
        assertions: built,
      });
      if (revision === dryRunRevision.current) setDryResult(res);
    } catch (err) {
      if (revision === dryRunRevision.current) setErrorMessage(err instanceof Error ? err.message : String(err));
    } finally {
      if (revision === dryRunRevision.current) setEvaluatingDry(false);
    }
  };

  const handleSaveNewVersion = async (): Promise<string | null> => {
    if (saveBlocked) return null;
    setSavingVersion(true);
    props.onBusyChange?.(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      // Fetch all existing package files + any newly edited/attached files so nothing is lost in v(N+1)
      const allKnownFiles = Array.from(new Set([...files, ...Object.keys(fileContents)]));
      const fullFiles: Record<string, string> = Object.create(null);
      for (const f of allKnownFiles) {
        if (f === "scenario.yaml") continue;
        if (fileContents[f] !== undefined) {
          fullFiles[f] = fileContents[f]!;
        } else {
          const loaded = await testlabApi.readVersionFile(version.version_id, f);
          fullFiles[f] = loaded.content;
        }
      }
      const entrySource = fullFiles[version.entrypoint];
      delete fullFiles[version.entrypoint];
      const builtAssertions = assertionsDirty ? buildAssertionsFromEditable(assertionRows) : version.manifest.assertions;

      const payload: Omit<ScenarioDraftInput, "scenario_id"> = {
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
        source_kind: isSolver && fullFiles["reference.mx3"]?.trim() ? "mx3" : (version.source_kind ?? undefined),
        study_family: version.study_family ?? null,
        default_variants: version.default_variants,
        fidelity_diagnostics: liveTranslation?.diagnostics ?? version.fidelity_diagnostics,
        test_level: version.test_level,
        purposes: version.purposes,
        product_area: version.product_area,
        evidence_tier: version.evidence_tier,
        execution_adapter: version.execution_adapter,
        requested_lane: version.requested_lane,
        repo_suite_key: version.repo_suite_key,
        watch_paths: version.watch_paths,
      };
      const res = await testlabApi.createScenarioVersion(scenario.scenario_id, payload, submissionKey(payload));
      setDirtyFiles({});
      setAssertionsDirty(false);
      props.onDirtyChange?.(false);
      setStatusMessage(`Zapisano wersję ${res.version.version_id}.`);
      props.onVersionCreated(res.scenario, res.version.version_id);
      return res.version.version_id;
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : String(err));
      return null;
    } finally {
      setSavingVersion(false);
      props.onBusyChange?.(false);
    }
  };

  const review = reviewedSource ?? liveTranslation;
  const importFailure = review && mx3ImportFailure(review);
  const comparableCount = review ? mx3ImportSummary(review).eligible : 0;
  const isComparison = ({ kind }: { kind: string }) => kind === "numeric.close" || kind === "parity.close";
  const hasAnyUnsaved = assertionsDirty || Object.values(dirtyFiles).some(Boolean);
  const changedVariants = supportsFemPreview && Object.entries(dirtyFiles)
    .some(([path, dirty]) => dirty && path.startsWith("variants/"));
  const scenarioRuns = props.studyRuns.runs;

  const { onDirtyChange } = props;
  useEffect(() => {
    if (filesReady) onDirtyChange?.(hasAnyUnsaved);
  }, [filesReady, hasAnyUnsaved, onDirtyChange]);

  const fileWarning = fileError && (
    <div className="tl-alert tl-alert--danger tl-definition-notice" role="alert">
      <span>Nie udało się odczytać plików. {fileError}</span>
      <button type="button" className="fm-button fm-button--secondary"
        onClick={() => filesReady ? setRetryRead(n => n + 1) : setReloadTick(n => n + 1)}>
        Spróbuj ponownie
      </button>
    </div>
  );

  if (!filesReady) {
    return (
      <div className="tl-definition-workspace" data-testid="study-definition-tab">
        {fileWarning || <p role="status" className="tl-surface-card__subtitle">Wczytywanie plików scenariusza…</p>}
      </div>
    );
  }

  const discardChanges = () => setConfirmation({
    title: "Odrzucić wszystkie zmiany?",
    message: "Edytor przywróci zapisane pliki i kryteria tej wersji.",
    confirmLabel: "Odrzuć zmiany",
    apply: () => {
      invalidateTranslation();
      onDraftScriptsChangeRef.current?.(null);
      onDirtyChange?.(false);
      skipDraftHydrateOnReloadRef.current = true;
      setReloadTick(n => n + 1);
    },
  });
  const saveButton = (
    <button type="button" className={`fm-button fm-button--${hasAnyUnsaved ? "primary" : "secondary"}`}
      disabled={saveBlocked || !hasAnyUnsaved}
      onClick={() => void handleSaveNewVersion()}
      data-testid="definition-save-new-version-btn">
      <Save size={13} aria-hidden="true" />
      {savingVersion ? "Zapisywanie…" : `Zapisz jako v${scenario.latest_version_number + 1}`}
    </button>
  );
  const discardButton = hasAnyUnsaved && (
    <button type="button" className="fm-button fm-button--ghost" disabled={savingVersion}
      onClick={discardChanges} data-testid="definition-discard-changes">
      <RotateCcw size={12} aria-hidden="true" />
      Odrzuć zmiany
    </button>
  );
  const variantsButton = isSolver && props.onProceedToVariants && (
    <button type="button" className="fm-button fm-button--secondary"
      onClick={props.onProceedToVariants} data-testid="def-proceed-variants-btn">
      Warianty
      <ArrowRight size={13} aria-hidden="true" />
    </button>
  );

  return (
    <div className="tl-definition-workspace" data-testid="study-definition-tab" aria-busy={savingVersion}>
      <ConfirmDialog
        open={!readOnly && confirmation !== null}
        title={confirmation?.title ?? ""}
        message={confirmation?.message ?? ""}
        confirmLabel={confirmation?.confirmLabel}
        destructive
        onCancel={() => setConfirmation(null)}
        onConfirm={() => {
          confirmation?.apply();
          setConfirmation(null);
        }}
      />
      {fileWarning}
      {!readOnly && entrypointMissing && (
        <div className="tl-alert tl-alert--danger tl-definition-notice" role="alert">
          <span>Uzupełnij kod w pliku <code>{version.entrypoint}</code>, aby zapisać tę wersję.</span>
          <button type="button" className="fm-button fm-button--secondary" onClick={() => {
            setActiveFile(version.entrypoint);
            setEditorLayout("files");
            props.onSelectStudyFocus?.({ kind: "file", path: version.entrypoint });
          }}>Otwórz plik</button>
        </div>
      )}
      {!readOnly && props.planDirty && (
        <div className="tl-alert tl-alert--info" role="status">
          Warianty mają niezapisane zmiany. Zapisz cały plan razem ze skryptami w sekcji „Warianty”.
          <button type="button" className="fm-button fm-button--secondary" onClick={props.onProceedToVariants}>
            Przejdź do wariantów
          </button>
        </div>
      )}
      {!readOnly && sourceCriteriaStale && (
        <div className="tl-fidelity-banner tl-fidelity-banner--warn tl-definition-notice"
          data-testid="definition-stale-criteria" role="status">
          <span>
            <strong>Kryteria wymagają odświeżenia.</strong>{" "}
            Zmieniono <code>reference.mx3</code>. Zachowamy dopasowane tolerancje i bieżący kod <code>{version.entrypoint}</code>.
          </span>
          <button type="button" className="fm-button fm-button--secondary"
            disabled={translating || savingVersion}
            data-testid="definition-refresh-criteria"
            onClick={() => void handleTranslateMx3("criteria")}>
            <RefreshCw size={13} aria-hidden="true" />
            {translationMode === "criteria" ? "Odświeżanie…" : "Odśwież kryteria"}
          </button>
        </div>
      )}
      {!readOnly && changedVariants && (
        <div className="tl-fidelity-banner tl-fidelity-banner--warn" role="status">
          Generowanie wariantów zastępuje pliki w <code>variants/</code>. Zapisz tutaj nową wersję lub przenieś zmiany do edytora wariantów.
        </div>
      )}
      {errorMessage ? (
        <div className="tl-alert tl-alert--danger" role="alert">
          {errorMessage}
        </div>
      ) : null}
      {statusMessage ? (
        <div className={review ? "tl-alert tl-alert--info" : "tl-alert tl-alert--ok"} role="status">
          {statusMessage}
        </div>
      ) : null}

      {!readOnly && isSolver && hasAnyUnsaved && (props.sectionMode === "oracle" || props.sectionMode === "criteria") ? (
        <div className="tl-unsaved-strip" data-testid="definition-unsaved-strip">
          <span className="tl-pill tl-pill--warn">Niezapisane zmiany</span>
          <div className="tl-definition-actions">
            {discardButton}
            {saveButton}
            {variantsButton}
          </div>
        </div>
      ) : null}

      {/* Side-by-Side Translator & Multi-File Script Editor */}
      {showScripts ? (
      <div className="tl-surface-card" inert={savingVersion}>
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <FileCode2 size={15} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
              <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
                {!isSolver ? "Test Playwright" : hasMx3File ? "MuMax3 i Fullmag" : "Skrypt badania"}
              </h3>
              {hasAnyUnsaved ? (
                <span className="tl-pill tl-pill--warn">Niezapisane zmiany</span>
              ) : null}
            </div>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              {readOnly ? <>Podgląd plików na podstawie wersji v{version.version_number}.</> : !isSolver
                ? <>Sprawdź, czy <code>test.step</code> i <code>lab.check</code> używają identyfikatorów z zakładki „Kroki i asercje”.</>
                : hasMx3File
                  ? <>Analiza pozostawia szkic bez zmian. Translacja zastępuje <code>{version.entrypoint}</code> i odświeża kryteria.</>
                  : <>Edytuj <code>{version.entrypoint}</code> i pozostałe pliki scenariusza.</>}
            </p>
          </div>
          {!readOnly && <div className="tl-definition-actions">
            {hasMx3File ? (
              <>
                <button type="button" className="fm-button fm-button--secondary"
                  disabled={translating || loadingFile || savingVersion}
                  onClick={() => void handleTranslateMx3("analysis")} data-testid="def-analyze-mx3-btn">
                  {translationMode === "analysis" ? "Analiza…" : "Analizuj .mx3"}
                </button>
                <button
                  type="button"
                  className="fm-button fm-button--primary"
                  style={{ fontSize: 12, paddingInline: 12 }}
                  disabled={translating || loadingFile || savingVersion}
                  onClick={() => void handleTranslateMx3()}
                  data-testid="def-translate-mx3-btn"
                >
                  {translationMode === "translate" ? (
                    <RefreshCw size={13} className="tl-spin" aria-hidden="true" />
                  ) : (
                    <Wand2 size={13} aria-hidden="true" />
                  )}
                  <span>{translationMode === "translate" ? "Tłumaczenie…" : "Przetłumacz .mx3"}</span>
                </button>
                {isDraftAttachedMx3 ? (
                  <button
                    type="button"
                    className="fm-button fm-button--ghost"
                    style={{ fontSize: 12 }}
                    onClick={() => setConfirmation({
                      title: "Usunąć dołączony skrypt MuMax3?",
                      message: "Edytor usunie szkic reference.mx3 i pobrane z niego kryteria.",
                      confirmLabel: "Usuń szkic",
                      apply: handleDetachDraftMx3,
                    })}
                    data-testid="def-detach-mx3-btn"
                  >
                    <Trash2 size={12} aria-hidden="true" />
                    <span>Usuń szkic .mx3</span>
                  </button>
                ) : null}
              </>
            ) : isSolver ? (
              <button
                type="button"
                className="fm-button fm-button--secondary"
                style={{ fontSize: 12, paddingInline: 11 }}
                disabled={loadingFile}
                onClick={handleAttachMx3}
                data-testid="def-attach-mx3-btn"
              >
                <Plus size={13} aria-hidden="true" />
                <span>Dołącz skrypt MuMax3</span>
              </button>
            ) : null}
            {discardButton}
            {saveButton}
            {variantsButton}
          </div>}
        </div>

        {!readOnly && isSolver && importFailure && (
          <div className="tl-alert tl-alert--warn" role="alert" data-testid="mx3-import-error">
            {importFailure} Skrypt i kryteria pozostały bez zmian.
          </div>
        )}
        {!readOnly && isSolver && review && !importFailure && (
          <div style={{ marginBottom: 10 }} data-testid="def-translation-diagnostics">
            <Mx3ImportSummary translation={review} draftCount={assertionRows.filter(isComparison).length}
              savedCount={version.manifest.assertions.filter(isComparison).length}>
              <div className="tl-plan-line">
                {comparableCount > 0 && (
                  <button type="button" className="fm-button fm-button--secondary" disabled={translating || savingVersion}
                    onClick={() => applyTranslation(review, false)} data-testid="def-reapply-expects-btn">
                    Zastosuj tylko kryteria ({comparableCount})
                  </button>
                )}
                {previousEntrypointBeforeTranslate && (
                  <button type="button" className="fm-button fm-button--ghost" disabled={translating || savingVersion}
                    onClick={handleUndoTranslation} data-testid="def-undo-translation-btn">
                    <RotateCcw size={12} aria-hidden="true" />
                    Cofnij ostatnią aktualizację
                  </button>
                )}
              </div>
            </Mx3ImportSummary>
            {review.extracted_expects.length > 0 && <Mx3ExpectReview expects={review.extracted_expects} />}
            {review.diagnostics.length > 0 && (
              <ul className="tl-fidelity-list">
                {review.diagnostics.map((d, i) => (
                  <li key={`${d.line}-${d.symbol}-${i}`}>
                    <strong>Linia {d.line} · {d.severity === "unsupported" ? "brak obsługi" : "częściowa obsługa"}</strong>
                    {" "}<code>{d.symbol}</code> {d.message}
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}

        {canSplitCompare && (
          <div className="tl-segmented tl-definition-layout" role="group" aria-label="Tryb widoku plików">
            <button type="button" className="tl-segmented__btn" aria-pressed={editorLayout === "files"}
              onClick={() => setEditorLayout("files")} data-testid="def-layout-files">
              <Files size={13} aria-hidden="true" />
              Pliki ({effectiveFiles.length})
            </button>
            <button type="button" className="tl-segmented__btn" aria-pressed={editorLayout === "split"}
              onClick={() => setEditorLayout("split")} data-testid="def-layout-split">
              <Columns2 size={13} aria-hidden="true" />
              Porównaj pliki
            </button>
          </div>
        )}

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
                    {isSolver && comparePair.leftKey === "reference.mx3" ? (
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
                key={comparePair.leftKey}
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
                  readOnly || savingVersion || fileContents[comparePair.leftKey] === undefined ||
                  comparePair.leftKey === "scenario.yaml" ||
                  comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY
                }
                ariaLabel={comparePair.leftKey === FEM_AUTOMESH_PREVIEW_KEY ? "Podgląd wariantu FEM" : `Zawartość pliku ${comparePair.leftKey}`}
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
                key={comparePair.rightKey}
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
                  readOnly || savingVersion || fileContents[comparePair.rightKey] === undefined ||
                  comparePair.rightKey === "scenario.yaml" ||
                  comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY
                }
                ariaLabel={comparePair.rightKey === FEM_AUTOMESH_PREVIEW_KEY ? "Podgląd wariantu FEM" : `Zawartość pliku ${comparePair.rightKey}`}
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
            <div
              ref={fileTablistRef}
              className="tl-variant-script-tabs"
              role="tablist"
              aria-label="Pliki scenariusza"
              onKeyDown={onFileTabsKeyDown}
            >
              {effectiveFiles.map((relPath, index) => (
                <button
                  key={relPath}
                  type="button"
                  role="tab"
                  id={`${fileTabsId}-tab-${index}`}
                  ref={activeFile === relPath ? activeFileTab : null}
                  aria-selected={activeFile === relPath}
                  aria-controls={`${fileTabsId}-panel`}
                  tabIndex={activeFile === relPath ? 0 : -1}
                  className="tl-center-tab"
                  onClick={() => {
                    setActiveFile(relPath);
                    props.onSelectStudyFocus?.({ kind: "file", path: relPath });
                  }}
                  data-testid={`def-file-tab-${relPath}`}
                >
                  <span className="tl-mono">{relPath}</span>
                  {dirtyFiles[relPath] && <span className="tl-pill tl-pill--warn">Zmieniony</span>}
                </button>
              ))}
            </div>

            <div role="tabpanel" className="tl-definition-file-panel"
              id={`${fileTabsId}-panel`}
              aria-labelledby={`${fileTabsId}-tab-${effectiveFiles.indexOf(activeFile)}`}>
              {fileContents[activeFile] === undefined ? (
                !fileError && <p className="tl-surface-card__subtitle" role="status">Wczytywanie pliku…</p>
              ) : (
                <FullmagCodeEditor
                  key={activeFile}
                  language={inferEditorLanguageFromFilename(activeFile)}
                  fileLabel={activeFile}
                  statusBadge={dirtyFiles[activeFile] ? "zmieniony" : null}
                  readOnly={readOnly || savingVersion || activeFile === "scenario.yaml"}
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
                  Plik <code>scenario.yaml</code> powstaje automatycznie przy zapisie wersji.
                </p>
              ) : null}
            </div>
          </>
        )}
      </div>
      ) : null}

      {/* Quick Context Footer when in focused Scripts view */}
      {isSolver && props.sectionMode === "scripts" && props.onSelectStudyFocus ? (
        <div className="tl-studio-quick-links">
          {hasMx3File ? (
            <button
              type="button"
              className="tl-quick-link-card"
              onClick={() => props.onSelectStudyFocus?.({ kind: "oracle" })}
            >
              <FlaskConical size={15} style={{ color: "var(--fm-warning-text)" }} aria-hidden="true" />
              <div>
                <strong>Wzorzec z MuMax3 Oracle</strong>
                <span>
                  {oracleRef?.found
                    ? `Gotowy (OVF ${oracleRef.ovf_summary?.grid_nodes.join("×") ?? "OK"})`
                    : readOnly ? "Sprawdź zapisany wzorzec" : "Uruchom MuMax3, aby wyznaczyć wartości końcowe"}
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
            <CheckCircle2 size={15} style={{ color: "var(--fm-success-text)" }} aria-hidden="true" />
            <div>
              <strong>Kryteria i tolerancje ({assertionRows.length})</strong>
              <span>{readOnly ? "Zobacz oczekiwane wartości" : "Oceń wyniki zapisanej próby bez ponownego uruchamiania obliczeń"}</span>
            </div>
            <ArrowRight size={13} aria-hidden="true" />
          </button>
        </div>
      ) : null}

      {/* MuMax3 Oracle Calibration & Reference Card (when reference.mx3 is present) */}
      {hasMx3File && (!props.sectionMode || props.sectionMode === "all" || props.sectionMode === "oracle") ? (
        <div className="tl-surface-card" inert={savingVersion} data-testid="definition-oracle-calibration-card">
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
                      ? "Uruchom kalibrację zmienionego skryptu" : "Brak zapisanego wyniku dla bieżącego .mx3"}
                  </span>
                )}
              </div>
              <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
                {oracleRef?.found ? (
                  <>
                    Wartości z <code>observables.json</code>
                    {oracleRef.ovf_summary
                      ? ` · OVF: ${oracleRef.ovf_summary.file} (${oracleRef.ovf_summary.grid_nodes.join("×")}, ${oracleRef.ovf_summary.format})`
                      : ""}
                    {oracleRef.lab_run_id ? ` · bieg ${oracleRef.lab_run_id}` : ""}
                  </>
                ) : readOnly ? null : (
                  "Nie znasz wartości oczekiwanych? Uruchom samo MuMax3, aby automatycznie zmierzyć końcowe m.average() z pliku .ovf oraz energie, a następnie użyj ich jako wzorzec dla Fullmaga."
                )}
              </p>
              {oracleRef?.ovf_summary?.ovf_masked_geometry ? (
                <p style={{ margin: "4px 0 0", fontSize: 11.5, color: "var(--fm-warning-text)" }}>
                  Wykryto geometrię z maską (aktywne komórki:{" "}
                  {(oracleRef.ovf_summary.active_fraction * 100).toFixed(1)}%). Kanoniczne{" "}
                  <code>mx_final/my_final/mz_final</code> odpowiadają średniej po aktywnych komórkach
                  magnetycznych zgodnie z konwencją Fullmaga. Pełną średnią siatki z próżnią znajdziesz pod{" "}
                  <code>ovf_grid_*</code>.
                </p>
              ) : null}
            </div>
            {!readOnly && <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
              <button
                type="button"
                className="fm-button fm-button--primary"
                style={{ fontSize: 12, paddingInline: 11 }}
                disabled={!mx3Source?.trim() || runningOracleCalibration || saveBlocked || Boolean(oracleRef?.inflight_run)}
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
            </div>}
          </div>

          {oracleRef?.found ? (
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }} data-testid="definition-oracle-measured-list">
                {CALIBRATION_OBSERVABLE_CATALOG.filter(
                  (item) => typeof oracleRef.observables[item.field] === "number",
                ).map((item) => {
                  const val = oracleRef.observables[item.field]!;
                  const isZeroEnergy = item.isEnergy && Math.abs(val) <= 1e-30;
                  const checked = !readOnly && selectedCalibFields.includes(item.field);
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
                        cursor: readOnly ? "text" : "pointer",
                      }}
                    >
                      {!readOnly && <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => handleToggleCalibField(item.field)}
                        data-testid={`calib-check-${item.field}`}
                      />}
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
              {!readOnly && <div style={{ display: "flex", gap: 8, flexWrap: "wrap", alignItems: "center" }}>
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
              </div>}
            </div>
          ) : null}
        </div>
      ) : null}

      {/* Explicit Expected Values & Tolerances Table + Dry-run Evaluator */}
      {(!readOnly || assertionsDirty) && isSolver && (!props.sectionMode || props.sectionMode === "all" || props.sectionMode === "criteria") ? (
      <div className="tl-surface-card" inert={savingVersion}>
        <div className="tl-surface-card__header" style={{ marginBottom: 10 }}>
          <div>
            <h3 style={{ margin: 0, fontSize: 14, fontWeight: 600 }}>
              Oczekiwane wyniki, wzorce i tolerancje ({assertionRows.length})
            </h3>
            <p className="tl-surface-card__subtitle" style={{ marginTop: 2 }}>
              {readOnly ? "Niezapisane kryteria. Możesz zaznaczyć i skopiować wartości ze szkicu." : (
                <>Porównaj wartości z wynikiem odniesienia. Ustaw tolerancję bezwzględną (<code>atol</code>) i względną (<code>rtol</code>).</>
              )}
            </p>
          </div>
          {!readOnly && <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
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
          </div>}
        </div>

        <div className="tl-table-scroll tl-criteria-table-wrap" tabIndex={0} role="region" aria-label="Tabela asercji i wartości oczekiwanych">
          <table className="tl-table tl-criteria-table">
            <thead>
              <tr>
                <th scope="col" className="tl-crit-col-id">ID</th>
                <th scope="col" className="tl-crit-col-source">Źródło</th>
                <th scope="col" className="tl-crit-col-field">Plik i pole wyniku</th>
                <th scope="col" className="tl-crit-col-expected">Wartość lub wzorzec</th>
                <th scope="col" className="tl-crit-col-tol">atol</th>
                <th scope="col" className="tl-crit-col-tol">rtol</th>
                <th scope="col" className="tl-crit-col-unit">Jedn.</th>
                {!readOnly && <th scope="col" className="tl-crit-col-act" aria-label="Akcje" />}
              </tr>
            </thead>
            <tbody>
              {assertionRows.map((row, idx) => {
                const baseline = editableParitySource(row);
                const otherBaseline = baseline && baseline !== "oracle_mumax3" ? baseline : null;
                const oracleObservedVal = baseline === "oracle_mumax3"
                  ? oracleRef?.observables[row.referenceField || row.field] : undefined;
                return (
                <tr key={row.rowKey}>
                  <td data-label="ID" className="tl-crit-col-id">
                    <input
                      readOnly={readOnly}
                      className="tl-input tl-input--mono"
                      style={{ height: 30, fontSize: 12 }}
                      id={`${fileTabsId}-criterion-${row.rowKey}`}
                      aria-label={`ID kryterium ${idx + 1}`}
                      value={row.assertion_id}
                      disabled={row.kind !== "numeric.close" && row.kind !== "parity.close"}
                      onChange={(e) => handleUpdateAssertion(idx, { assertion_id: e.target.value })}
                    />
                    {row.staleFromMx3 ? (
                      <span
                        className="tl-crit-stale-pill"
                        data-testid={`def-crit-stale-${idx}`}
                        title="Zmieniono reference.mx3 — odśwież kryteria, aby przeliczyć wartości oczekiwane z zachowaniem ręcznych tolerancji."
                      >
                        Nieaktualne (.mx3)
                      </span>
                    ) : null}
                  </td>
                  <td data-label="Źródło" className="tl-crit-col-source">
                    {hasMx3File && (row.kind === "numeric.close" || row.kind === "parity.close") ? (
                      <select
                        disabled={readOnly}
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
                  <td data-label="Plik i pole wyniku" className="tl-crit-col-field">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <div className="tl-crit-artifact-pair">
                        <input
                          readOnly={readOnly}
                          className="tl-input tl-input--mono"
                          style={{ height: 30, fontSize: 12 }}
                          aria-label={`Plik wyniku dla kryterium ${idx + 1}`}
                          value={row.artifact}
                          onChange={(e) => handleUpdateAssertion(idx, { artifact: e.target.value })}
                        />
                        <input
                          readOnly={readOnly}
                          className="tl-input tl-input--mono"
                          style={{ height: 30, fontSize: 12 }}
                          aria-label={`Pole wyniku dla kryterium ${idx + 1}`}
                          value={row.field}
                          onChange={(e) => handleUpdateAssertion(idx, { field: e.target.value })}
                        />
                      </div>
                    ) : (
                      <span style={{ fontSize: 12, color: "var(--fm-text-secondary)" }}>
                        {row.description || "Potwierdzenie wykonania solvera"}
                      </span>
                    )}
                  </td>
                  <td data-label="Wartość lub wzorzec" className="tl-crit-col-expected">
                    {row.kind === "numeric.close" ? (
                      <div>
                        <input
                          readOnly={readOnly}
                          className="tl-input tl-input--mono tl-input--numeric"
                          style={{ height: 30, fontSize: 12 }}
                          placeholder={row.referenceSha256 ? `sha:${row.referenceSha256.slice(0, 6)}` : "np. 0"}
                          aria-label={`Wartość oczekiwana dla kryterium ${idx + 1}`}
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
                          readOnly={readOnly}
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
                        readOnly={readOnly}
                        className="tl-input tl-input--mono tl-input--numeric"
                        style={{ height: 30, fontSize: 12 }}
                        aria-label={`Tolerancja bezwzględna (atol) dla kryterium ${idx + 1}`}
                        value={String(row.atol)}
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
                        readOnly={readOnly}
                        className="tl-input tl-input--mono tl-input--numeric"
                        style={{ height: 30, fontSize: 12 }}
                        aria-label={`Tolerancja względna (rtol) dla kryterium ${idx + 1}`}
                        value={String(row.rtol)}
                        onChange={(e) => handleUpdateAssertion(idx, { rtol: e.target.value })}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  <td data-label="Jedn." className="tl-crit-col-unit">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <input
                        readOnly={readOnly}
                        className="tl-input tl-input--mono"
                        style={{ height: 30, fontSize: 12 }}
                        aria-label={`Jednostka dla kryterium ${idx + 1}`}
                        value={row.unit}
                        onChange={(e) => handleUpdateAssertion(idx, { unit: e.target.value })}
                      />
                    ) : (
                      "—"
                    )}
                  </td>
                  {!readOnly && <td data-label="Akcje" className="tl-crit-col-act">
                    {row.kind === "numeric.close" || row.kind === "parity.close" ? (
                      <button
                        type="button"
                        className="fm-button fm-button--ghost"
                        style={{ padding: 4, minHeight: 28 }}
                        aria-label={`Usuń asercję ${row.assertion_id}`}
                        onClick={() => setConfirmation({
                          title: "Usunąć kryterium?",
                          message: `Scenariusz przestanie sprawdzać warunek „${row.assertion_id}”.`,
                          confirmLabel: "Usuń kryterium",
                          apply: () => handleRemoveAssertion(idx),
                        })}
                      >
                        <Trash2 size={13} aria-hidden="true" />
                      </button>
                    ) : null}
                  </td>}
                </tr>
                );
              })}
            </tbody>
          </table>
        </div>

        {/* Dry-run Evaluator Bar */}
        {!readOnly && <div className="tl-dryrun-bar" data-testid="definition-dryrun-bar">
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <FlaskConical size={14} style={{ color: "var(--fm-hue-physics)" }} aria-hidden="true" />
            <strong style={{ fontSize: 12 }}>Próba do oceny</strong>
            <select
              className="tl-select"
              style={{ width: "auto", minWidth: 200, height: 28, fontSize: 11.5 }}
              aria-label="Wybierz zapisane uruchomienie do symulacji kryteriów"
              disabled={evaluatingDry || props.studyRuns.pending || !scenarioRuns.length}
              value={dryRunLabRunId}
              onChange={(e) => setDryRunLabRunId(e.target.value)}
            >
              {scenarioRuns.length === 0 ? (
                <option value="">{props.studyRuns.pending ? "Wczytywanie…" : props.studyRuns.error
                  ? "Błąd odczytu prób" : "Brak prób tej wersji"}</option>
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
              disabled={!dryRunLabRunId || !scenarioRuns.length || props.studyRuns.pending || evaluatingDry || sourceCriteriaStale || savingVersion}
              onClick={() => void handleEvaluateDryRun()}
              data-testid="definition-run-dry-eval-btn"
            >
              <Play size={12} aria-hidden="true" />
              <span>{evaluatingDry ? "Sprawdzanie…" : "Oceń kryteria"}</span>
            </button>
          </div>

          <StudyRunPages page={props.studyRuns} />

          {dryResult ? (
            <div className="tl-dryrun-results" role="status" data-testid="definition-dryrun-results">
              <div style={{ display: "flex", alignItems: "center", gap: 8, marginBottom: 6 }}>
                {dryResult.would_pass ? (
                  <span className="tl-pill tl-pill--ok">
                    <CheckCircle2 size={12} aria-hidden="true" /> Kryteria są spełnione w próbie {dryResult.lab_run_id}
                  </span>
                ) : (
                  <span className="tl-pill tl-pill--danger">
                    <XCircle size={12} aria-hidden="true" /> Kryteria nie są spełnione w próbie {dryResult.lab_run_id}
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
        </div>}
      </div>
      ) : null}

      {/* Importer Fidelity Diagnostics History if present */}
      {isSolver && (!props.sectionMode || props.sectionMode === "all" || props.sectionMode === "scripts") &&
      version.fidelity_diagnostics &&
      version.fidelity_diagnostics.length > 0 ? (
        <div className="tl-surface-card">
          <h4 style={{ margin: "0 0 8px", fontSize: 13, fontWeight: 600, display: "flex", alignItems: "center", gap: 6 }}>
            <AlertTriangle size={14} style={{ color: "var(--fm-warning-text)" }} aria-hidden="true" />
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
