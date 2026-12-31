"use client";

import { useSyncExternalStore } from "react";
import { resolveStudyTextureSource } from "./textureStudySource";
import { maxTextureSampleIndex, nearestTextureTimeIndex, resolveTextureSampleIndex } from "./textureTimeCursor";
import { hydrateLatticeSummary } from "./magneticLatticeBlocks";
import { TextureJobObserver } from "./textureJobObserver";
import { resolveTextureWorkspaceScope } from "./textureWorkspaceScope";
import { populationComparisonKey, readPopulationWindow } from "./textureSweepDiagnostics";
import { measurementRecord, type TextureMeasurementKind, type TextureMeasurementResult } from "./textureDomainMeasurements";
import fegeReport from "./fig3_5.skyrmion.json";

import { extractActiveStudySourceIdentity } from "@/kernel/analysis";
import type { AnalysisContextStore, AnalysisSource, AnalysisPersistenceAdapter, ActiveResultFieldRef, FolderBatchAnalysisSource } from "@/kernel/analysis";
import { readTextureWorkspaceSettings, textureWorkspaceSettings, textureWorkspaceSettingsRecord } from "./textureWorkspaceSettings";
import { bindTextureScene, compactTextureSceneBinding, rebindTextureIds, textureSourceProof, sameTextureSourceProof,
  type TextureSceneBinding, type TextureSourceProof } from "./textureSceneBinding";
import { readTextureAnalysisRecipes, textureAnalysisRecipeRecord, textureRecipeParametersForSource,
  type TextureAnalysisRecipe } from "./textureAnalysisHistory";
import { textureReviewOwnerId, findSceneTextureReview, buildTextureReviewPythonScript, createTextureReviewPersistence, isMissingTextureReview, liveTextureReviewRevision, readTextureReview, resolveTextureReviewSource, textureReviewRecord,
  type TextureReview, type TextureReviewHistoryEntry, type TextureTrackCorrection } from "./textureReviewPersistence";
import { createTrajectoryPostprocessingClient } from "@/shared/domain/analysis/trajectoryPostprocessingApi";
import { isGyrotropicCandidate, runTextureBatch, textureBatchMembers } from "./textureBatchAnalysis";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { liveTextureTracksStore } from "@/kernel/resources/textureResources";
import { analysisTextureInteractionKey, liveTextureInteractionKey, type TextureInteraction } from "@/kernel/resources/textureInteraction";
import { texturePlaneCoordinate, textureSupportToOverlay } from "@/shared/domain/analysis/textureSpatialGeometry";
import type {
  PptxUiCaptureAttachmentV2,
  TextureExecutionProvenanceV2,
  TextureJobSourceSpecV2,
  TextureAnalysisJobOperationV2,
  TextureLiveFrameResourceV2,
  TextureResultManifestResourceV2,
  TextureTrackSampleWireV2,
  TopologicalPptxExportReceiptV2,
  TopologicalPptxExportRequestV2,
} from "@/kernel/api/apiTypes";
import type { ComplexModeSlice2D, ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import { parseSkyrmionReport, type SkyrmionReport } from "@/shared/domain/analysis/skyrmionReport";
import {
  unwrapPolarModeSlice,
  type MagneticTextureClass,
  type EquilibriumSlice2D,
  type PolarUnwrappedMap,
} from "@/shared/domain/analysis/topologicalModes";
import { textureWireToTracks, modeWireToView, measuredModeSlices, hydrateRecordedModeProfiles } from "./magneticTexturesData";
import type { TrajectoryModeSlice2D } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

import {
  ALL_PPTX_SECTIONS,
  buildSpatialOverlaySpecFromState,
  convertSkyrmionReportToTrackSeries,
} from "./magneticTexturesModel";
import type {
  CoreDynamicsSeriesId,
  CoreSubViewId,
  DrivenAntennaFilterId,
  MagneticTexturesClassifierConfig,
  MagneticTexturesDomainId,
  MagneticTexturesDynamicsConfig,
  MagneticTexturesModuleState,
  MagneticTexturesReportConfig,
  MagneticTexturesSpatialOverlayConfig,
  ModesRegimeTabId,
  WaveguideControlProtocolId,
} from "./magneticTexturesTypes";

type StoreListener = () => void;

const DEFAULT_PROVENANCE: TextureExecutionProvenanceV2 = {
  requested_execution: "unknown",
  resolved_execution: "unknown",
  discretization: "unknown",
  analysis_device: "unknown",
};

const DEFAULT_CLASSIFIER_CONFIG: MagneticTexturesClassifierConfig = {
  centerMode: "auto_core",
  manualCenterXyM: [0, 0],
  rMinM: 0,
  rMaxM: 95e-9,
  mMax: 8,
  nR: 96,
  nPhi: 192,
  projection: "tangent_psi",
  purityThreshold: 0.7,
  standingAsymmetryThreshold: 0.2,
  radialNodeNoiseRel: 0.05,
  phasorConvention: "exp_plus_i_omega_t",
  showAnalyticBesselOverlay: false,
};

const DEFAULT_DYNAMICS_CONFIG: MagneticTexturesDynamicsConfig = {
  savgolWindow: 7,
  savgolPolyOrder: 3,
  includeMassTerm: true,
  calibratedForceScaleN: null,
  hilbertAmplitudeFloorRel: 0.05,
  welchSegmentLength: 256,
  welchOverlapFraction: 0.5,
  floquetSectorM: 0,
};

const DEFAULT_OVERLAY_CONFIG: MagneticTexturesSpatialOverlayConfig = {
  showCoreOrbit: true,
  showDynamicMzZeroContour: true,
  showReferenceRings: true,
  showVelocityVectors: true,
  showUncertainty: false,
  maxTrailSamples: 64,
  enforceNanodisk1To1: true,
};

const DEFAULT_REPORT_CONFIG: MagneticTexturesReportConfig = {
  dialogOpen: false,
  resultId:null,
  outputFilename: "topological_excitation_report.pptx",
  theme: "publication_light",
  overwrite: true,
  includeSections: ALL_PPTX_SECTIONS.map((s) => s.id),
  attachUiCapture: false,
  exporting: false,
  lastReceipt: null,
  lastReceiptScopeKey: null,
  exportError: null,
};

/** The bundled reference is an exact copy of the published FeGe report. */
export function buildEmbeddedFeGeSkyrmionReport(): SkyrmionReport {
  return parseSkyrmionReport(JSON.stringify(fegeReport));
}

export function buildTrajectoryModeSliceFromComplex(
  slice: ComplexModeSlice2D,
  frequencyHz: number,
): TrajectoryModeSlice2D {
  const count = slice.nu * slice.nv;
  const amplitude = new Array<number>(count);
  const phase = new Array<number>(count);
  for (let i = 0; i < count; i += 1) {
    if (slice.occupancyMask && slice.occupancyMask[i] === 0) {
      amplitude[i] = 0;
      phase[i] = 0;
      continue;
    }
    const reZ = slice.vector.reZ[i] ?? 0;
    const imZ = slice.vector.imZ[i] ?? 0;
    const amp = Math.hypot(reZ, imZ);
    amplitude[i] = amp;
    phase[i] = Math.atan2(imZ, reZ);
  }
  const dx = (slice.uMax - slice.uMin) / Math.max(1, slice.nu);
  const dy = (slice.vMax - slice.vMin) / Math.max(1, slice.nv);
  return {
    amplitude,
    phase,
    nx: slice.nu,
    ny: slice.nv,
    focus_frequency_hz: frequencyHz,
    cell_size_m: [dx, dy, dx],
    component: "mz",
    m0_dir: null,
  };
}

function createInitialBundle() {
  const state: MagneticTexturesModuleState = {
    ownerSourceId: null, spatialSupport:null, spatialResultId:null, spatialResultRevision:null,
    reportResults: [],
    activeDomain: "core",
    coreSubView: "overview",
    coreSeriesView: "position",
    modesRegimeTab: "eigensolve",
    polarRepresentation: "phase",
    antennaFilter: "all",
    followMode: "follow_live",
    inspectedFrameIndex: 0,
    waveguideCursorIndex: 0,
    waveguideMapTimeS: null,
    trackFilterQuery: "",
    filterNr: null, filterM: null, filterNz: null,
    selectedTrackIds: [], focusedTrackId: null,
    selectedModeId: null, compareSecondaryModeId: null,
    hasSavedFieldFrames: false,
    sourceDatasetLabel: "No source selected",
    invariants: { q: null, trust: "unavailable", p: null, c: null, w: null,
      helicityRad: null, textureClass: "Uniform / Unresolved", centerXyM: null, coreRadiusM: null,
      coreLocalEnergyJ: null, multiCoreDetected: false },
    tracks: [], events: [], eventLinkOverrides: {}, hasSavedTrackReview:false,
    lattice: { sites: [], delaunayEdges: [], globalPsi6Abs: 0, meanLocalPsi6Abs: 0,
      globalPsi4Abs: NaN, meanLocalPsi4Abs: NaN, latticeConstantMeanM: 0, bulkDefect5Count: 0, bulkDefect7Count: 0,
      disclination57Pairs: 0, boundaryExcludedCount: 0, pairCorrelationR_M: [],
      pairCorrelationG: [], structureFactorKxRadPerM: [], structureFactorKyRadPerM: [],
      structureFactorS: [], collectiveTimeS: [], labDriftRmsM: [], comovingResidualRmsM: [],
      collectiveFrequenciesHz: [], collectivePower: [] },
    waveguide: { resultId:null, fieldFrameCount:null, activeProtocol: null, measuredProtocol: null, probeTimeS:[], netWaveDisplacementSM:[], netWaveDisplacementUM:[],
      netWaveVelocityMS:[], controlWarnings:[], movingScattering:null, protocols: [
      { id: "W0", title: "W0 · Empty guide, no wave", summary: "Background", meanVelocityMS: null, stationaryValid: false },
      { id: "W1", title: "W1 · Empty guide, wave", summary: "Incident reference", meanVelocityMS: null, stationaryValid: false },
      { id: "W2", title: "W2 · Texture, no wave", summary: "Intrinsic drift", meanVelocityMS: null, stationaryValid: false },
      { id: "W3", title: "W3 · Pinned texture, wave", summary: "Stationary scattering", meanVelocityMS: null, stationaryValid: false },
      { id: "W4", title: "W4 · Free texture, wave", summary: "Backaction", meanVelocityMS: null, stationaryValid: false },
      { id: "W5", title: "W5 · Reversed wave", summary: "Direction reversal", meanVelocityMS: null, stationaryValid: false },
    ], timeS: [], sCurvilinearM: [], uTransverseM: [], edgeClearanceM: [],
      tangentialSpeedMS: [], probeUpstreamSignal: [], probeDownstreamSignal: [], frequenciesHz: [],
      transmissionPowerT: null, reflectionPowerR: null, balanceResidual: null,
      amplitudeRatioTransmitted: [], phaseShiftRad: [], fluxNormalized: false,
      kinematicAngleDeg: null, glsHallAngleDeg: null, glsHallAngleStdDeg: null,
      glsQualified: false, glsGateSummary: "No waveguide measurement loaded." },
    polarMap: null, classifiedModes: [], doublets: [],
    spectroscopy: { frequenciesHz: [], chiPlusImag: [], chiMinusImag: [], circularDichroism: [],
      frcFrequenciesHz: [], frcAmplitude: [], frcStableMask: [], backboneFrequenciesHz: [],
      backboneAmplitude: [], slavinTiberkevichCoeffN_Hz: 0, hilbertTimeS: [], hilbertEnvelopeM: [],
      hilbertInstFreqHz: [], coreEnergyJ: [], dynamicChargeQ: [], floquetExponentsRealPerS: [],
      floquetGrowthResolutionPerS: NaN, hasThieleFit: false,
      thieleFit: { schema_version: "thiele_fit.v1", gyromagnetic_z: null, mass_kg: null,
        dissipation_tensor_2x2: null, spring_tensor_2x2: null,
        skyrmion_hall_angle_rad: null, hall_angle_qualified: false, std_errors: {},
        r_squared: null, residual_rms_n: null, fit_regime: "unknown", provenance: DEFAULT_PROVENANCE },
      bicoherence: { schema_version: "bicoherence_3ms.v1", f_axis_hz: [], bicoherence_sq: [],
        segment_count: 0, significance_threshold_95: 0, detected_channels: [], provenance: DEFAULT_PROVENANCE } },
    measurementResults: {},
    sweepRows: [], provenance: DEFAULT_PROVENANCE,
    classifierConfig: DEFAULT_CLASSIFIER_CONFIG, dynamicsConfig: DEFAULT_DYNAMICS_CONFIG,
    overlayConfig: DEFAULT_OVERLAY_CONFIG, reportConfig: DEFAULT_REPORT_CONFIG, statusMessage: null,
  };
  return { state, equilibrium: null as EquilibriumSlice2D | null,
    modeSlicesById: {} as Readonly<Record<string, ComplexModeSlice2D>>,
    polarMapsById: {} as Readonly<Record<string, PolarUnwrappedMap>> };
}

export class MagneticTexturesModuleStore {
  private snapshot: MagneticTexturesModuleState;
  private equilibrium: EquilibriumSlice2D | null;
  private modeSlicesById: Readonly<Record<string, ComplexModeSlice2D>>;
  private polarMapsById: Readonly<Record<string, PolarUnwrappedMap>>;
  private source: AnalysisSource | null = null;
  private resultId: string | null = null;
  private generation = 0;
  private liveFrames = new Map<string, TextureLiveFrameResourceV2>();
  private liveSubscriptionId: string | null = null;
  private liveMonitorId: string | null = null;
  private liveStageId: string | null = null;
  private liveScopeKey: string | null = null;
  private liveApi: ControlRoomApi | null = null;
  private liveFaulted = false;
  private liveStartRequest = 0;
  private previousLiveVisibility: boolean | null = null;
  private jobInFlight: string | null = null;
  private analysisRequest = 0;
  private analysisController: AbortController | null = null;
  private readonly reportScopes = new Map<string, string>();
  private reportAnalyses = new Map<string, NonNullable<MagneticTexturesModuleStore["lastAnalysis"]>>();
  private classificationParameters: Readonly<Record<string, unknown>> | null = null;
  private overrides: readonly TextureTrackCorrection[] = [];
  private reviewHistory: readonly TextureReviewHistoryEntry[] = [];
  private analysisHistory: readonly TextureAnalysisRecipe[] = [];
  private overrideEventIds: readonly string[] = [];
  private baseTrackRevision: string | null = null;
  private baseSceneBinding: TextureSceneBinding | null = null;
  private reviewRecordSourceId: string | null = null;
  private baseLiveReviewSource: TextureReview["liveSource"] = undefined;
  private baseTrackPhasor: TextureReview["phasorConvention"] = "exp_plus_i_omega_t";
  private baseTrackParameters: Readonly<Record<string, unknown>> = {};
  private reviewAdapter: AnalysisPersistenceAdapter | null = null;
  private reviewSource: AnalysisSource | null = null;
  private savedReview: TextureReview | null = null;
  private reviewActive = false;
  private reviewMutation = 0;
  private reviewWrites: Promise<void> = Promise.resolve();
  private reviewTimer: ReturnType<typeof setTimeout> | null = null;
  private reviewFlush: (() => void) | null = null;
  private uiCaptures: readonly PptxUiCaptureAttachmentV2[] = [];
  private uiCaptureBinding: {resultId: string; modeId: string | null} | null = null;
  private lastAnalysis: { operation: TextureAnalysisJobOperationV2; parameters: Readonly<Record<string, unknown>>;
    phasorConvention: TextureReview["phasorConvention"];
    source: TextureJobSourceSpecV2; referenceSource:TextureJobSourceSpecV2 | null;
    objectId: string | null; support: Readonly<Record<string, unknown>> | null } | null = null;
  private readonly listeners = new Set<StoreListener>();

  constructor(readonly jobObserver = new TextureJobObserver()) {
    const initial = createInitialBundle();
    this.generation += 1;
    this.resultId = null;
    this.source = null;
    this.liveFrames.clear();
    this.snapshot = initial.state;
    this.equilibrium = initial.equilibrium;
    this.modeSlicesById = initial.modeSlicesById;
    this.polarMapsById = initial.polarMapsById;
  }

  readonly subscribe = (listener: StoreListener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): MagneticTexturesModuleState => this.snapshot;

  getEquilibriumSlice(): EquilibriumSlice2D | null {
    return this.equilibrium;
  }

  getModeSlice(modeId: string): ComplexModeSlice2D | null {
    return this.modeSlicesById[modeId] ?? null;
  }

  getPolarMap(modeId: string): PolarUnwrappedMap | null {
    return this.polarMapsById[modeId] ?? null;
  }

  patchState(patch: Partial<MagneticTexturesModuleState>): void {
    this.snapshot = { ...this.snapshot, ...patch };
    this.emit();
  }

  resetToDefault(): void {
    // Release the owned server subscription before dropping its identity.
    if (this.liveApi) void this.stopLive(this.liveApi).catch(() => undefined);
    const initial = createInitialBundle();
    this.analysisController?.abort();
    this.analysisController = null;
    this.generation += 1;
    this.resultId = null;
    this.lastAnalysis = null;
    this.reportAnalyses.clear();
    this.reportScopes.clear();
    this.classificationParameters = null;
    this.resetReview();
    this.uiCaptures = [];
    this.uiCaptureBinding = null;
    this.liveFrames.clear();
    this.liveSubscriptionId = null;
    this.liveMonitorId = null;
    this.liveStageId = null;
    this.liveScopeKey = null;
    this.liveFaulted = false;
    this.liveStartRequest += 1;
    this.previousLiveVisibility = null;
    this.snapshot = { ...initial.state, ownerSourceId: this.source?.id ?? null,
      sourceDatasetLabel: this.source?.label ?? "No source selected" };
    this.equilibrium = initial.equilibrium;
    this.modeSlicesById = initial.modeSlicesById;
    this.polarMapsById = initial.polarMapsById;
    this.emit();
  }

  private resetReview(): void {
    this.flushTrackReviewSave();
    this.overrides = [];
    this.reviewHistory = [];
    this.analysisHistory = [];
    this.overrideEventIds = [];
    this.baseTrackRevision = null;
    this.baseLiveReviewSource = undefined;
    this.baseSceneBinding = null;
    this.reviewRecordSourceId = null;
    this.baseTrackPhasor = "exp_plus_i_omega_t";
    this.baseTrackParameters = {};
    this.reviewAdapter = null;
    this.reviewSource = null;
    this.savedReview = null;
    this.reviewActive = false;
    this.reviewMutation += 1;
  }

  async loadSavedTrackReview(api: ControlRoomApi, adapterOverride?: AnalysisPersistenceAdapter): Promise<void> {
    const source = this.source;
    if (!source) return;
    const generation = this.generation;
    const mutation = this.reviewMutation;
    const resolved = adapterOverride ? source : await resolveTextureReviewSource(api, source);
    if (!resolved || generation !== this.generation || mutation !== this.reviewMutation) return;
    const adapter = adapterOverride ?? createTextureReviewPersistence(api, resolved);
    if (!adapter) return;
    this.reviewAdapter = adapter;
    this.reviewSource = resolved;
    const settingsBefore = JSON.stringify(textureWorkspaceSettings(this.snapshot));
    let records;
    try {
      records = await adapter.listRecords(resolved);
    } catch (error) {
      if (!isMissingTextureReview(error)) return;
      records = [];
    }
    if (generation !== this.generation || mutation !== this.reviewMutation) return;
    if (source.kind === "active-study") this.analysisHistory = readTextureAnalysisRecipes(records);
    if (source.kind === "active-study" && settingsBefore === JSON.stringify(textureWorkspaceSettings(this.snapshot))) {
      const settings = readTextureWorkspaceSettings(records, this.snapshot);
      if (settings) this.patchState(settings);
    }
    const found = source.kind === "active-study" ? findSceneTextureReview(records, source.id) : null;
    this.savedReview = found?.review ?? readTextureReview(records, source.id);
    this.reviewRecordSourceId = found?.sourceId ?? (this.savedReview ? source.id : null);
    this.patchState({hasSavedTrackReview:this.savedReview !== null});
  }

  getAnalysisHistory(): readonly TextureAnalysisRecipe[] { return this.analysisHistory; }

  async replayAnalysisRecipe(api: ControlRoomApi, recordId: string): Promise<void> {
    const source = this.source;
    const recipe = this.analysisHistory.find(r => r.recordId === recordId);
    if (!source || source.kind !== "active-study" || !recipe) throw new Error("Select the study containing this recipe.");
    const parameters = textureRecipeParametersForSource(recipe, source.id, this.baseSceneBinding);
    await this.runAnalysis(api, recipe.operation, {...parameters, overrides:parameters.overrides ?? []},
      recipe.phasor, undefined, {expectedSourceProof:recipe.sourceProof});
  }

  private async saveAnalysisRecipe(api: ControlRoomApi, manifest: TextureResultManifestResourceV2,
      resultId: string, operation: TextureAnalysisJobOperationV2, parameters: Readonly<Record<string,unknown>>,
      phasor: TextureReview["phasorConvention"], generation: number): Promise<void> {
    const source = this.source, proof = textureSourceProof(manifest);
    if (!source || source.kind !== "active-study" || !proof || generation !== this.generation) return;
    const adapter = this.reviewAdapter ?? createTextureReviewPersistence(api, source);
    if (!adapter) return;
    const record = textureAnalysisRecipeRecord(source, resultId, operation, parameters, phasor, proof, this.baseSceneBinding);
    if (!record) return;
    const write = this.reviewWrites.catch(() => undefined).then(async () => {
      if (generation !== this.generation) return;
      await adapter.saveRecord(source, record);
      if (generation === this.generation) {
        this.analysisHistory = [...readTextureAnalysisRecipes([record]),
          ...this.analysisHistory.filter(r => r.recordId !== record.recordId)];
        this.patchState({});
      }
    });
    this.reviewWrites = write;
    try { await write; } catch (error) {
      if (generation === this.generation) this.patchState({statusMessage:
        "Analysis completed, but its recipe could not be saved: " + (error instanceof Error ? error.message : "persistence unavailable")});
    }
  }

  canSaveWorkspaceSettings(): boolean {
    return this.source?.kind === "active-study";
  }

  async saveWorkspaceSettings(api: ControlRoomApi): Promise<void> {
    const source = this.source;
    if (!source || source.kind !== "active-study") throw new Error("Select an active study first.");
    const adapter = this.reviewAdapter ?? createTextureReviewPersistence(api, source);
    if (!adapter) throw new Error("Scene settings cannot be saved.");
    const generation = this.generation;
    const record = textureWorkspaceSettingsRecord(source, this.snapshot);
    const write = this.reviewWrites.catch(() => undefined).then(async () => {
      await adapter.saveRecord(source, record);
    });
    this.reviewWrites = write;
    await write;
    if (generation === this.generation) this.patchState({statusMessage:"Workspace settings saved to the study."});
  }

  private captureReview(): TextureReview | null {
    if (!this.baseTrackRevision) return null;
    const trackIds = [...this.snapshot.selectedTrackIds, ...(this.snapshot.focusedTrackId ? [this.snapshot.focusedTrackId] : []),
      ...this.overrides.flatMap(c=>[c.from_track_id,c.to_track_id]),
      ...(typeof this.baseTrackParameters.track_id === "string" ? [this.baseTrackParameters.track_id] : [])];
    const sceneBinding = compactTextureSceneBinding(this.baseSceneBinding, trackIds, this.overrideEventIds);
    return {baseRevision:this.baseTrackRevision, history:this.reviewHistory.map(h=>({...h,sourceId:textureReviewOwnerId(h.sourceId)})),
      ...(sceneBinding ? {sceneBinding} : {}), ...(this.baseLiveReviewSource ? {liveSource:this.baseLiveReviewSource} : {}),
      phasorConvention:this.baseTrackPhasor, baseParameters:this.baseTrackParameters,
      corrections:[...this.overrides], eventIds:[...this.overrideEventIds],
      selectedTrackIds:[...this.snapshot.selectedTrackIds], focusedTrackId:this.snapshot.focusedTrackId,
      frameIndex:this.snapshot.inspectedFrameIndex, followMode:this.snapshot.followMode};
  }

  private applyReviewSelection(review: Pick<TextureReview, "selectedTrackIds" | "focusedTrackId" | "frameIndex" | "followMode">): void {
    const ids = new Set(this.snapshot.tracks.map(t=>t.trackId));
    const selected = review.selectedTrackIds.filter(id=>ids.has(id));
    const maxIndex = maxTextureSampleIndex(this.snapshot.tracks);
    this.patchState({selectedTrackIds:selected.length ? selected : this.snapshot.selectedTrackIds,
      focusedTrackId:review.focusedTrackId && ids.has(review.focusedTrackId) ? review.focusedTrackId : this.snapshot.focusedTrackId,
      inspectedFrameIndex:Math.min(maxIndex, review.frameIndex), followMode:review.followMode});
  }

  private flushTrackReviewSave(): void {
    if (this.reviewTimer !== null) clearTimeout(this.reviewTimer);
    this.reviewTimer = null;
    const flush = this.reviewFlush;
    this.reviewFlush = null;
    flush?.();
  }

  getBaseTrackParameters(): Readonly<Record<string, unknown>> | null {
    if (!this.baseTrackRevision) return null;
    return this.overrides.length ? {...this.baseTrackParameters, overrides:this.overrides} : this.baseTrackParameters;
  }

  canSaveTrackSelection(): boolean {
    return Boolean(this.baseTrackRevision && this.snapshot.tracks.length &&
      this.lastAnalysis?.operation === "track" && this.liveSubscriptionId === null &&
      (this.source?.kind === "standalone-file" || this.source?.kind === "saved-run" ||
        (this.source?.kind === "active-study" && this.baseSceneBinding !== null)));
  }

  async saveTrackSelection(api: ControlRoomApi): Promise<void> {
    if (!this.canSaveTrackSelection()) throw new Error("Load tracks from a saved trajectory first.");
    const generation = this.generation;
    this.reviewMutation += 1;
    await this.saveTrackReview(api);
    if (generation === this.generation) this.patchState({statusMessage:"Track selection and frame saved."});
  }

  private async saveTrackReview(api: ControlRoomApi): Promise<void> {
    this.flushTrackReviewSave();
    const source = this.source;
    const review = this.captureReview();
    if (!source || !review) return Promise.resolve();
    const generation = this.generation;
    const resolved = this.reviewSource ?? await resolveTextureReviewSource(api, source);
    const adapter = resolved && (this.reviewAdapter ?? createTextureReviewPersistence(api, resolved));
    if (!resolved || !adapter) throw new Error("Track review could not be saved. Export the review recipe or select a source with a verified writable folder.");
    if (generation === this.generation) {
      this.reviewAdapter = adapter;
      this.reviewSource = resolved;
    }
    const record = textureReviewRecord({...resolved, id:this.reviewRecordSourceId ?? resolved.id}, review);
    const write = this.reviewWrites.catch(() => undefined).then(async () => {
      await adapter.saveRecord(resolved, record);
      if (generation === this.generation) {
        this.savedReview = review;
        this.reviewRecordSourceId = record.sourceId;
        this.reviewActive = true;
        this.patchState({hasSavedTrackReview:true});
      }
    });
    this.reviewWrites = write;
    return write;
  }

  private queueTrackReviewSave(): void {
    if (!this.reviewActive || !this.reviewAdapter) return;
    if (this.reviewTimer !== null) clearTimeout(this.reviewTimer);
    const adapter = this.reviewAdapter;
    const source = this.reviewSource;
    const review = this.captureReview();
    const generation = this.generation;
    if (!source || !review) return;
    this.reviewFlush = () => {
      const write = this.reviewWrites.catch(() => undefined).then(async () => {
        const record = textureReviewRecord({...source, id:this.reviewRecordSourceId ?? source.id}, review);
        await adapter.saveRecord(source, record);
        if (generation === this.generation) this.savedReview = review;
      });
      this.reviewWrites = write;
      void write.catch(error => {
        if (generation === this.generation) this.patchState({statusMessage:error instanceof Error ? error.message : "Could not save track selection."});
      });
    };
    this.reviewTimer = setTimeout(() => this.flushTrackReviewSave(), 500);
  }

  async restoreSavedTrackReview(api: ControlRoomApi): Promise<void> {
    const review = this.savedReview;
    if (!review) throw new Error("No saved track review is available.");
    const generation = this.generation;
    this.reviewMutation += 1;
    await this.runAnalysis(api, "track", {...review.baseParameters, overrides:[]}, review.phasorConvention,
      undefined, {recordHistory:false});
    if (generation !== this.generation) return;
    const rebound = !this.source || !this.reviewRecordSourceId ||
      textureReviewOwnerId(this.reviewRecordSourceId) !== textureReviewOwnerId(this.source.id);
    let restored = review;
    if (rebound) {
      const mapping = review.sceneBinding && this.baseSceneBinding
        ? rebindTextureIds(review.sceneBinding, this.baseSceneBinding) : null;
      if (!mapping) throw new Error("The source result has changed. Saved corrections were not applied.");
      const parameters = {...review.baseParameters};
      if (typeof parameters.track_id === "string") parameters.track_id = mapping.track(parameters.track_id);
      restored = {...review, baseParameters:parameters,
        corrections:review.corrections.map(c => ({...c, from_track_id:mapping.track(c.from_track_id),
          to_track_id:mapping.track(c.to_track_id)})),
        eventIds:review.eventIds.map(mapping.event), selectedTrackIds:review.selectedTrackIds.map(mapping.track),
        focusedTrackId:review.focusedTrackId ? mapping.track(review.focusedTrackId) : null};
    } else if (this.baseTrackRevision !== review.baseRevision ||
        (review.sceneBinding && (!this.baseSceneBinding || !rebindTextureIds(review.sceneBinding, this.baseSceneBinding)))) {
      throw new Error("The source result has changed. Saved corrections were not applied.");
    }
    if (restored.corrections.length) {
      await this.runAnalysis(api, "track", {...restored.baseParameters, overrides:restored.corrections}, restored.phasorConvention,
        undefined, {recordHistory:false});
      if (generation !== this.generation) return;
    }
    this.overrides = restored.corrections;
    this.reviewHistory = restored.history ?? [];
    this.overrideEventIds = restored.eventIds;
    this.reviewActive = true;
    const links = Object.fromEntries(restored.eventIds.map((id, i)=>[id, restored.corrections[i].to_track_id]));
    this.patchState({eventLinkOverrides:links, statusMessage:"Saved track review restored."});
    this.applyReviewSelection(restored);
  }

  getTrackReviewPythonScript(): string | null {
    const review = this.reviewActive ? this.captureReview() : this.savedReview ?? this.captureReview();
    if (!review || !this.source || this.source.kind === "folder-batch") return null;
    return buildTextureReviewPythonScript(review, this.resolveJobSourceSpec());
  }

  getLastAnalysis() {
    return (this.snapshot.reportConfig.resultId ? this.reportAnalyses.get(this.snapshot.reportConfig.resultId) : null) ?? this.lastAnalysis;
  }
  getAnalysisForResult(id: string) {
    return this.reportAnalyses.get(id) ?? null;
  }
  selectReportResult(id: string): void {
    if (this.snapshot.reportResults.some(r=>r.id === id)) this.patchReportConfig({resultId:id});
  }
  getUiCaptureIdentity(): string | null {
    const {activeDomain, selectedModeId, reportConfig, reportResults} = this.snapshot;
    const result = reportResults.find(r=>r.id === this.resultId);
    if (!result || reportConfig.resultId !== result.id) return null;
    if (activeDomain === "modes" && (result.operation !== "classify_modes" ||
        !selectedModeId || !result.modeIds.includes(selectedModeId))) return null;
    if (activeDomain === "lattice" && result.operation !== "lattice") return null;
    if (activeDomain !== "modes" && activeDomain !== "lattice") return null;
    return JSON.stringify([result.id, activeDomain, activeDomain === "modes" ? selectedModeId : null]);
  }
  getUiCaptures(): readonly PptxUiCaptureAttachmentV2[] {
    const binding = this.uiCaptureBinding;
    return binding && binding.resultId === this.snapshot.reportConfig.resultId &&
      (binding.modeId === null || binding.modeId === this.snapshot.selectedModeId) ? this.uiCaptures : [];
  }
  setUiCaptures(captures: readonly PptxUiCaptureAttachmentV2[], identity: string): void {
    if (identity !== this.getUiCaptureIdentity()) return;
    const modeId = this.snapshot.activeDomain === "modes" ? this.snapshot.selectedModeId : null;
    this.uiCaptures = captures;
    this.uiCaptureBinding = this.resultId ? {resultId:this.resultId, modeId} : null;
    this.patchState({statusMessage: captures.length ? "Workspace view captured." : "No workspace view was captured."});
  }

  /** Ensures owner-scoped isolation whenever the active Analyze source changes. */
  syncSourceOwner(source: AnalysisSource | null, analysisContext?: AnalysisContextStore): void {
    const nextOwnerId = source?.id ?? null;
    if (this.snapshot.ownerSourceId === nextOwnerId) return;
    if (this.liveApi) void this.stopLive(this.liveApi).catch(() => undefined);

    const initial = createInitialBundle();
    this.equilibrium = null;
    this.modeSlicesById = {};
    this.polarMapsById = {};
    this.source = source;
    this.lastAnalysis = null;
    this.reportAnalyses.clear();
    this.reportScopes.clear();
    this.classificationParameters = null;
    this.resetReview();
    this.uiCaptures = [];
    this.uiCaptureBinding = null;
    this.liveFrames.clear();
    this.liveSubscriptionId = null;
    this.liveMonitorId = null;
    this.liveStageId = null;
    this.liveScopeKey = null;
    this.liveFaulted = false;
    this.liveStartRequest += 1;
    this.resultId = null;
    this.analysisController?.abort();
    this.analysisController = null;
    this.generation += 1;
    this.snapshot = {
      ...initial.state,
      ownerSourceId: nextOwnerId,
      sourceDatasetLabel: source?.label ?? "No source selected",
    };
    this.emit();
    if (analysisContext) {
      this.publishSpatialContext(analysisContext);
    }
  }

  setDomain(domain: MagneticTexturesDomainId, analysisContext?: AnalysisContextStore): void {
    this.patchState({ activeDomain: domain });
    if (analysisContext) {
      this.publishSpatialContext(analysisContext);
    }
  }

  setCoreSubView(coreSubView: CoreSubViewId): void {
    this.patchState({ coreSubView });
  }

  setCoreSeriesView(coreSeriesView: CoreDynamicsSeriesId): void {
    this.patchState({ coreSeriesView });
  }

  setModesRegimeTab(modesRegimeTab: ModesRegimeTabId): void {
    this.patchState({ modesRegimeTab });
  }

  setPolarRepresentation(polarRepresentation: ModeScalarRepresentation): void {
    this.patchState({ polarRepresentation });
  }

  setAntennaFilter(antennaFilter: DrivenAntennaFilterId): void {
    this.patchState({ antennaFilter });
  }

  setFollowMode(
    followMode: "follow_live" | "inspect_frame",
    analysisContext?: AnalysisContextStore,
  ): void {
    const key = this.spatialInteractionKey();
    if (key) liveTextureTracksStore.acknowledgeOwnedSelection(key);
    const latestIdx = maxTextureSampleIndex(this.snapshot.tracks);
    this.patchState({
      followMode,
      inspectedFrameIndex:
        followMode === "follow_live" ? latestIdx : this.snapshot.inspectedFrameIndex,
    });
    this.queueTrackReviewSave();
    if (analysisContext) {
      this.publishSpatialContext(analysisContext);
    }
  }

  setWaveguideProtocol(protocol: WaveguideControlProtocolId | null): void {
    this.patchState({
      waveguide: { ...this.snapshot.waveguide, activeProtocol: protocol },
      waveguideCursorIndex: 0,
      waveguideMapTimeS: null,
    });
  }

  // A field map can outlive a texture. Keep untracked times on the map only.
  setWaveguideMapTime(timeS: number, analysisContext?: AnalysisContextStore): void {
    const {timeS:times, resultId, activeProtocol, measuredProtocol} = this.snapshot.waveguide;
    if (!resultId || activeProtocol !== measuredProtocol || !Number.isFinite(timeS)) return;
    const index = nearestTextureTimeIndex(times, timeS);
    if (index === null || Math.abs(times[index]! - timeS) > Math.max(1e-21, Math.abs(timeS)*1e-10)) {
      this.patchState({waveguideMapTimeS:timeS});
      return;
    }
    this.setWaveguideCursorIndex(index, analysisContext);
  }

  setWaveguideCursorIndex(index: number, analysisContext?: AnalysisContextStore): void {
    const times = this.snapshot.waveguide.timeS;
    if (!times.length || !Number.isFinite(index)) return;
    const next = Math.max(0, Math.min(times.length - 1, Math.trunc(index)));
    const time = times[next];
    this.patchState({waveguideCursorIndex:next,waveguideMapTimeS:null});
    const track = this.snapshot.tracks.find(t => t.trackId === this.snapshot.focusedTrackId);
    if (time == null || !track) return;
    const i = nearestTextureTimeIndex(track.points.map(p => p.timeS), time);
    if (i !== null) this.selectTrackAndFrame({trackId:track.trackId, frameIndex:track.points[i]!.sampleIndex}, analysisContext);
  }

  setTrackFilterQuery(trackFilterQuery: string): void {
    this.patchState({ trackFilterQuery });
  }

  setQuantumFilter(patch: {
    readonly filterNr?: number | null;
    readonly filterM?: number | null;
    readonly filterNz?: number | null;
  }): void {
    this.patchState({
      filterNr: patch.filterNr !== undefined ? patch.filterNr : this.snapshot.filterNr,
      filterM: patch.filterM !== undefined ? patch.filterM : this.snapshot.filterM,
      filterNz: patch.filterNz !== undefined ? patch.filterNz : this.snapshot.filterNz,
    });
  }

  toggleTrackSelection(trackId: string, analysisContext?: AnalysisContextStore): void {
    const key = this.spatialInteractionKey();
    if (key) liveTextureTracksStore.acknowledgeOwnedSelection(key);
    const current = this.snapshot.selectedTrackIds;
    const exists = current.includes(trackId);
    const next = exists ? current.filter((id) => id !== trackId) : [...current, trackId];
    const selected = next.length > 0 ? next : [trackId];
    const focused = !exists || selected.length === 1 && selected[0] === trackId ? trackId
      : this.snapshot.focusedTrackId && selected.includes(this.snapshot.focusedTrackId)
        ? this.snapshot.focusedTrackId : selected[0] ?? null;
    const points = this.snapshot.tracks.find(t => t.trackId === focused)?.points ?? [];
    const frame = resolveTextureSampleIndex(points, this.snapshot.inspectedFrameIndex) ?? this.snapshot.inspectedFrameIndex;
    this.patchState({
      selectedTrackIds: selected, focusedTrackId: focused, inspectedFrameIndex: frame,
      ...(frame !== this.snapshot.inspectedFrameIndex ? {followMode:"inspect_frame" as const} : {}),
    });
    this.queueTrackReviewSave();
    if (analysisContext) {
      this.publishSpatialContext(analysisContext);
    }
  }

  selectTrackAndFrame(
    input: {
      readonly trackId?: string | null;
      readonly frameIndex?: number | null;
    },
    analysisContext?: AnalysisContextStore,
  ): void {
    const key = this.spatialInteractionKey();
    if (key) liveTextureTracksStore.acknowledgeOwnedSelection(key);
    const maxIdx = maxTextureSampleIndex(this.snapshot.tracks);
    const requested = typeof input.frameIndex === "number" && Number.isFinite(input.frameIndex)
      ? Math.max(0, Math.min(maxIdx, Math.trunc(input.frameIndex))) : this.snapshot.inspectedFrameIndex;
    const nextTrack = input.trackId ?? this.snapshot.focusedTrackId;
    const points = this.snapshot.tracks.find(t => t.trackId === nextTrack)?.points ?? [];
    const direction = input.trackId == null && typeof input.frameIndex === "number"
      ? Math.sign(requested - this.snapshot.inspectedFrameIndex) : 0;
    const nextFrame = resolveTextureSampleIndex(points, requested, direction) ?? requested;
    const nextSelected =
      nextTrack && !this.snapshot.selectedTrackIds.includes(nextTrack)
        ? [...this.snapshot.selectedTrackIds, nextTrack]
        : this.snapshot.selectedTrackIds;

    this.patchState({
      focusedTrackId: nextTrack,
      selectedTrackIds: nextSelected,
      inspectedFrameIndex: nextFrame,
      ...(this.snapshot.waveguide.resultId && this.snapshot.waveguide.activeProtocol === this.snapshot.waveguide.measuredProtocol
        ? {waveguideMapTimeS:null, waveguideCursorIndex: this.waveguideIndexForFrame(nextTrack, nextFrame) ?? this.snapshot.waveguideCursorIndex} : {}),
      followMode:
        typeof input.frameIndex === "number" && nextFrame < maxIdx
          ? "inspect_frame"
          : this.snapshot.followMode,
    });
    this.queueTrackReviewSave();
    if (analysisContext) {
      this.publishSpatialContext(analysisContext);
    }
  }

  private waveguideIndexForFrame(trackId: string | null, frameIndex: number): number | null {
    const point = this.snapshot.tracks.find(t => t.trackId === trackId)?.points.find(p => p.sampleIndex === frameIndex);
    return point ? nearestTextureTimeIndex(this.snapshot.waveguide.timeS, point.timeS) : null;
  }

  getReviewHistory(): readonly TextureReviewHistoryEntry[] { return this.reviewHistory; }

  async overrideEventLink(api: ControlRoomApi, eventId: string, linkedTrackId: string, reason: string): Promise<void> {
    const event = this.snapshot.events.find(e => e.event_id === eventId);
    const from = event?.after_ids[0];
    const sample = this.snapshot.tracks.find(t=>t.trackId === from)?.points.find(p=>p.timeS >= (event?.t_end_s ?? Infinity));
    if (!this.baseTrackRevision || !from || !sample || sample.sequence == null || !linkedTrackId || !reason.trim()) {
      throw new Error("Select an event with a sequenced outgoing track, a destination, and an explanation.");
    }
    const selection = this.captureReview();
    const oldIndex = this.overrideEventIds.indexOf(eventId);
    const correction: TextureTrackCorrection = {from_track_id:from, to_track_id:linkedTrackId,
      from_sequence:sample.sequence, reason:reason.trim(), operator:"control-room"};
    const next = [...this.overrides];
    const eventIds = [...this.overrideEventIds];
    if (oldIndex < 0) { next.push(correction); eventIds.push(eventId); }
    else next[oldIndex] = correction;
    this.reviewMutation += 1;
    await this.runAnalysis(api, "track", {...this.baseTrackParameters, overrides:next}, this.baseTrackPhasor);
    this.overrides = next;
    this.reviewHistory = [...this.reviewHistory, {action:"apply", eventId, correction,
      sourceId:textureReviewOwnerId(this.source?.id ?? ""), atIso:new Date().toISOString()}];
    this.overrideEventIds = eventIds;
    this.patchState({eventLinkOverrides:Object.fromEntries(eventIds.map((id, i)=>[id, next[i].to_track_id])),
      statusMessage:"Track assignment recomputed with the recorded override."});
    if (selection) this.applyReviewSelection(selection);
    await this.saveTrackReview(api);
  }

  async undoEventOverride(api: ControlRoomApi, eventId?: string): Promise<void> {
    if (!this.baseTrackRevision) throw new Error("No source-bound track result is available.");
    const selection = this.captureReview();
    const keep = this.overrideEventIds.map((id, i)=>({id, correction:this.overrides[i]}))
      .filter(item=>eventId !== undefined && item.id !== eventId);
    this.reviewMutation += 1;
    await this.runAnalysis(api, "track", {...this.baseTrackParameters, overrides:keep.map(item=>item.correction)}, this.baseTrackPhasor);
    const removed = this.overrideEventIds.map((id, i)=>({id, correction:this.overrides[i]!}))
      .filter(item => !keep.some(k => k.id === item.id));
    this.reviewHistory = [...this.reviewHistory, ...removed.map(item => ({action:"undo" as const, eventId:item.id,
      correction:item.correction, sourceId:textureReviewOwnerId(this.source?.id ?? ""), atIso:new Date().toISOString()}))];
    this.overrides = keep.map(item=>item.correction);
    this.overrideEventIds = keep.map(item=>item.id);
    this.patchState({eventLinkOverrides:Object.fromEntries(keep.map(item=>[item.id, item.correction.to_track_id])),
      statusMessage:"Original track assignments restored."});
    if (selection) this.applyReviewSelection(selection);
    await this.saveTrackReview(api);
  }

  async clearEventOverrides(api: ControlRoomApi): Promise<void> {
    await this.undoEventOverride(api);
  }

  selectMode(modeId: string, analysisContext?: AnalysisContextStore): void {
    const polarMap = this.polarMapsById[modeId] ?? null;
    this.patchState({
      selectedModeId: modeId,
      polarMap,
    });
    if (analysisContext) {
      this.publishModeFieldToContext(modeId, analysisContext);
      this.publishSpatialContext(analysisContext);
    }
  }

  patchClassifierConfig(
    patch: Partial<MagneticTexturesClassifierConfig>,
    reclassifyImmediately = true,
  ): void {
    const nextConfig: MagneticTexturesClassifierConfig = {
      ...this.snapshot.classifierConfig,
      ...patch,
    };
    this.patchState({ classifierConfig: nextConfig });
    if (reclassifyImmediately && this.classificationParameters) {
      this.patchState({statusMessage:"Classifier settings changed. Reclassify to apply them."});
    }
  }

  patchDynamicsConfig(patch: Partial<MagneticTexturesDynamicsConfig>): void {
    this.patchState({
      dynamicsConfig: {
        ...this.snapshot.dynamicsConfig,
        ...patch,
      },
    });
  }

  patchOverlayConfig(
    patch: Partial<MagneticTexturesSpatialOverlayConfig>,
    analysisContext?: AnalysisContextStore,
  ): void {
    this.patchState({
      overlayConfig: {
        ...this.snapshot.overlayConfig,
        ...patch,
      },
    });
    if (analysisContext) {
      this.publishSpatialContext(analysisContext);
    }
  }

  patchReportConfig(patch: Partial<MagneticTexturesReportConfig>): void {
    this.patchState({
      reportConfig: {
        ...this.snapshot.reportConfig,
        ...patch,
      },
    });
  }

  /** Re-run the authoritative classifier with the measured fields and current settings. */
  async reclassifyModes(api: ControlRoomApi, analysisContext?: AnalysisContextStore): Promise<void> {
    if (!this.classificationParameters) throw new Error("Load measured complex modes and equilibrium first.");
    await this.runAnalysis(api, "classify_modes", this.classificationParameters);
    if (analysisContext) this.publishSpatialContext(analysisContext);
  }

  /** One-click gyroscopic doublet `Mode A vs B` comparison in `SpatialModeViewerPane` with strict 1:1 nanodisk aspect. */
  compareDoublet(
    analysisContext?: AnalysisContextStore,
    explicitDoubletIndex = 0,
  ): { readonly modeMinusId: string; readonly modePlusId: string } | null {
    const doublet =
      this.snapshot.doublets[explicitDoubletIndex] ?? this.snapshot.doublets[0] ?? null;
    if (!doublet) {
      this.patchState({
        statusMessage: "No gyroscopic (n_r, ±|m|) doublet available in the current spectrum.",
      });
      return null;
    }

    const nextOverlayConfig: MagneticTexturesSpatialOverlayConfig = {
      ...this.snapshot.overlayConfig,
      enforceNanodisk1To1: true,
    };

    this.patchState({
      activeDomain: "modes",
      selectedModeId: doublet.modeMinusId,
      compareSecondaryModeId: doublet.modePlusId,
      polarMap: this.polarMapsById[doublet.modeMinusId] ?? this.snapshot.polarMap,
      overlayConfig: nextOverlayConfig,
      statusMessage: `Comparing doublet (n_r=${doublet.nR}, |m|=${doublet.absM}): ${doublet.modeMinusId} (CCW) vs ${doublet.modePlusId} (CW), Δf = ${(doublet.splittingHz * 1e-6).toFixed(1)} MHz.`,
    });

    if (analysisContext) {
      const sourceId = analysisContext.getSnapshot().activeSource?.id ?? "magtex-reference";
      const refMinus = this.buildFieldRefForMode(doublet.modeMinusId, sourceId);
      const refPlus = this.buildFieldRefForMode(doublet.modePlusId, sourceId);
      analysisContext.setComparisonFieldRefs(refMinus, refPlus, { activateCompareAB: true });
      analysisContext.setViewSurface("analyze-2d");
      this.publishSpatialContext(analysisContext);
    }

    return {
      modeMinusId: doublet.modeMinusId,
      modePlusId: doublet.modePlusId,
    };
  }

  private resolveJobSourceSpec(): TextureJobSourceSpecV2 {
    const source = this.source;
    if (!source) throw new Error("Select an analysis source first.");
    if (source.kind === "active-study") return { kind: "active_session", stage_id: this.liveStageId ?? source.stageId ?? null, monitor_id: this.liveMonitorId };
    if (source.kind === "saved-run") {
      const study = resolveStudyTextureSource(source);
      if (study) return study;
      if (source.folderPath) return {kind:"artifact_path", path:source.folderPath};
      return {kind:"saved_run", run_id:source.runId};
    }
    if (source.kind === "standalone-file") return { kind: "artifact_path", path: source.path, dataset_id: source.arrayName ?? null };
    throw new Error("Select a single run or file from the batch.");
  }

  getResultId(): string | null { return this.resultId; }
  getLiveMonitorId(): string | null { return this.liveMonitorId; }
  getLiveSubscriptionId(): string | null { return this.liveSubscriptionId; }
  getLiveScopeKey(): string | null { return this.liveScopeKey; }
  getLastLiveSequence(): number { return Math.max(-1, ...[...this.liveFrames.values()].map(f => f.sequence)); }

  private clearLiveMeasurements(): void {
    this.liveFrames.clear();
    this.patchState({
      tracks: [], events: [], eventLinkOverrides: {}, selectedTrackIds: [], focusedTrackId: null,
      spatialSupport:null, spatialResultId:null, spatialResultRevision:null,
      inspectedFrameIndex: 0, hasSavedFieldFrames: false,
    });
  }

  failLiveMonitor(subscriptionId: string, message: string): void {
    if (subscriptionId !== this.liveSubscriptionId) return;
    if (this.liveFaulted && this.snapshot.statusMessage === message) return;
    this.liveFaulted = true;
    this.clearLiveMeasurements();
    this.patchState({ statusMessage: message });
  }

  resumeLiveMonitor(subscriptionId: string): void {
    if (subscriptionId === this.liveSubscriptionId) this.liveFaulted = false;
  }

  async startLive(api: ControlRoomApi, objectId: string, monitorId: string | undefined,
    authored: import("@/kernel/api/apiTypes").TextureMonitorSummaryV2 | undefined,
    sessionScopeKey: string | null): Promise<void> {
    if (this.source?.kind !== "active-study") throw new Error("Select an active study.");
    if (!objectId.trim()) throw new Error("Enter the source object ID.");
    if (!sessionScopeKey) throw new Error("A confirmed session scope is required.");
    const generation = this.generation;
    const stopping = this.stopLive(api);
    const request = this.liveStartRequest;
    await stopping;
    if (generation !== this.generation || request !== this.liveStartRequest) return;
    const sub = await api.analysis.textures.createSubscription({
      object_id: objectId.trim(), ...(monitorId?.trim() ? { monitor_id: monitorId.trim() } : {}),
      ...(authored?.stage_id ? {stage_id:authored.stage_id} : {}),
      support: authored?.support ?? { plane: "xy", slice_mode: "midplane" },
      ...(authored?.texture_family ? {texture_family:authored.texture_family} : {}),
      ...(!authored ? {storage_policy:"preview" as const} : {}),
      ...(authored && authored.every_s > 0 ? {config:{every_s:authored.every_s}} : {}),
      analysis_device: authored?.requested_analysis_device ?? "cpu",
    }, {sessionScopeKey});
    if (generation !== this.generation || request !== this.liveStartRequest) {
      await api.analysis.textures.deleteSubscription(sub.subscription_id, {sessionScopeKey});
      return;
    }
    if (!sub.subscription_id || !sub.monitor_id) throw new Error("The server returned an invalid texture subscription.");
    this.liveSubscriptionId = sub.subscription_id;
    this.liveMonitorId = sub.monitor_id;
    this.liveStageId = authored?.stage_id ?? null;
    this.liveScopeKey = sessionScopeKey;
    this.liveApi = api;
    this.liveFaulted = false;
    this.previousLiveVisibility = liveTextureTracksStore.getSnapshot().visible;
    liveTextureTracksStore.toggleVisible(true);
    this.clearLiveMeasurements();
    this.patchState({ statusMessage: "Live subscription active." });
  }

  async stopLive(api: ControlRoomApi): Promise<void> {
    const ownerKey = this.spatialInteractionKey();
    if (ownerKey && this.liveSubscriptionId) liveTextureTracksStore.clearOwnedSelection(ownerKey);
    this.liveStartRequest += 1;
    const id = this.liveSubscriptionId;
    const scope = this.liveScopeKey;
    this.liveSubscriptionId = null;
    this.liveMonitorId = null;
    this.liveStageId = null;
    this.liveScopeKey = null;
    this.liveApi = null;
    this.liveFaulted = false;
    if (this.previousLiveVisibility !== null) liveTextureTracksStore.toggleVisible(this.previousLiveVisibility);
    this.previousLiveVisibility = null;
    if (id) {
      this.clearLiveMeasurements();
      this.patchState({ statusMessage: "Live subscription closed." });
      await api.analysis.textures.deleteSubscription(id, {sessionScopeKey:scope ?? undefined});
    }
  }

  acceptLiveFrame(frame: TextureLiveFrameResourceV2, subscriptionId: string, sessionScopeKey: string): void {
    if (subscriptionId !== this.liveSubscriptionId || sessionScopeKey !== this.liveScopeKey ||
        this.liveFaulted || frame.monitor_id !== this.liveMonitorId || this.source?.kind !== "active-study") return;
    if (this.liveFrames.has(frame.frame_id)) return;
    if (this.snapshot.spatialSupport && JSON.stringify(this.snapshot.spatialSupport) !== JSON.stringify(frame.support)) {
      this.failLiveMonitor(subscriptionId, "Texture support changed within the live subscription. History was cleared.");
      return;
    }
    this.liveFrames.set(frame.frame_id, frame);
    const frames = [...this.liveFrames.values()].sort((a,b) => a.sequence - b.sequence);
    const samples = frames.flatMap((f) => [...f.track_samples]);
    const metadata = frames.flatMap(f => f.detections.flatMap(d => {
      const sample = f.track_samples.find(s=>s.detection_id === d.detection_id);
      return sample ? [{track_id:sample.track_id, object_id:d.object_id ?? "", dominant_class:d.texture_class}] : [];
    }));
    const tracks = textureWireToTracks(samples, metadata);
    const events = frames.flatMap((f) => [...f.events]);
    // Live field availability does not imply a saved vector slice for this inspector.
    this.patchState({ tracks, events, spatialSupport:frame.support, spatialResultId:null, spatialResultRevision:null, hasSavedFieldFrames: Object.keys(this.modeSlicesById).length > 0,
      selectedTrackIds: this.snapshot.selectedTrackIds.length ? this.snapshot.selectedTrackIds : tracks.map(t=>t.trackId),
      focusedTrackId: this.snapshot.focusedTrackId ?? tracks[0]?.trackId ?? null,
      inspectedFrameIndex: this.snapshot.followMode === "follow_live" ? maxTextureSampleIndex(tracks) : this.snapshot.inspectedFrameIndex,
      statusMessage: `Live frame ${frame.frame_id} at ${frame.source_time_s} s.` });
  }

  private beginAnalysis(parentSignal?: AbortSignal) {
    this.analysisController?.abort();
    const controller = new AbortController();
    const abort = () => controller.abort();
    if (parentSignal?.aborted) abort();
    else parentSignal?.addEventListener("abort", abort, {once:true});
    this.analysisController = controller;
    const request = ++this.analysisRequest;
    return {request, signal:controller.signal, finish:() => {
      parentSignal?.removeEventListener("abort", abort);
      if (this.analysisController === controller) this.analysisController = null;
    }};
  }

  private async runBatchAnalysis(api: ControlRoomApi, source: FolderBatchAnalysisSource,
    operation: TextureAnalysisJobOperationV2, parameters: Readonly<Record<string, unknown>>, parentSignal?: AbortSignal): Promise<void> {
    const generation = this.generation;
    const key = JSON.stringify([generation,operation,source.id,parameters]);
    if (this.jobInFlight === key) return;
    const analysis = this.beginAnalysis(parentSignal);
    const {request} = analysis;
    this.jobInFlight = key;
    this.patchState({statusMessage:"Reading batch manifest."});
    try {
      if (!source.memberPaths.length) throw new Error("The folder batch has no members.");
      const workspaceScope = await resolveTextureWorkspaceScope(api);
      if (generation !== this.generation || request !== this.analysisRequest) return;
      let scan: import("@/shared/domain/analysis/trajectoryPostprocessingApi").TrajectoryFolderScanResponse | null = null;
      let scanWarning = "";
      try {
        const client = createTrajectoryPostprocessingClient({api,sessionless:true,fallbackToLocal:false});
        scan = await client.scanTrajectoryFolder({folder_path:source.rootPath,recursive:true});
      } catch {
        scanWarning = " Manifest unavailable. Comparison is disabled.";
      }
      const members = textureBatchMembers(source, scan);
      const outcomes = await runTextureBatch(members, async member => {
        const child = new MagneticTexturesModuleStore(this.jobObserver);
        child.syncSourceOwner({kind:"standalone-file",id:"batch-member:" + member.path,path:member.path,
          format:member.path.endsWith(".h5") || member.path.endsWith(".hdf5") ? "hdf5" : "zarr_v2",label:member.name});
        child.patchClassifierConfig(this.snapshot.classifierConfig);
        child.patchDynamicsConfig(this.snapshot.dynamicsConfig);
        await child.runAnalysis(api, operation, parameters, undefined, analysis.signal, {workspaceScope});
        const id = child.getResultId();
        if (!id) throw new Error("The member returned no result.");
        return {id, child};
      }, () => generation === this.generation && request === this.analysisRequest);
      if (generation !== this.generation || request !== this.analysisRequest) return;
      const successful = outcomes.flatMap(o=>o.result ? [{member:o.member,...o.result}] : []);
      const eligible = successful.flatMap(o => {
        const state = o.child.getSnapshot();
        const report = state.reportResults.find(r=>r.id === o.id);
        const scope = populationComparisonKey(report?.populationWindow, state.spatialSupport);
        return operation === "track" && !parameters.overrides && o.member.parameterValue != null &&
          report?.complete === true && scope ? [{id:o.id, value:o.member.parameterValue, scope}] : [];
      });
      const comparable = new Set(eligible.map(o=>o.scope)).size === 1 &&
        new Set(eligible.map(o=>o.value)).size > 1
        ? new Set(eligible.map(o=>o.id)) : new Set<string>();
      const sweepRows = outcomes.map(({member,result,error}) => {
        const state = result?.child.getSnapshot();
        const report = state?.reportResults.find(r=>r.id === result?.id);
        const window = operation === "track" ? report?.populationWindow : null;
        const complete = report?.complete === true;
        return {runId:member.path,label:member.name,parameterName:member.parameterName,
          parameterValue:member.parameterValue,parameterUnit:member.parameterUnit,
          coreCount:window ? window.objectCounts.reduce((n,g)=>n + g.count,0) : null,
          meanSpeedMS:window?.speedMS ?? null,
          hallAngleDeg:null, gyrotropicFreqGHz:null, doubletSplittingMHz:null,
          status:(!result ? "failed" : complete ? "ok" : "partial") as "failed" | "ok" | "partial",
          resultId:result?.id ?? null,comparisonEligible:result ? comparable.has(result.id) : false,error:error ?? null};
      });
      const first = successful[0];
      const results = successful.flatMap(({id,child})=>{
        const record = child.getLastAnalysis();
        if (record) this.reportAnalyses.set(id, record);
        const scope = child.reportScopes.get(id);
        if (scope) this.reportScopes.set(id, scope);
        return child.getSnapshot().reportResults.filter(r=>r.id === id);
      });
      if (first) {
        const child = first.child;
        this.resultId = first.id;
        this.lastAnalysis = child.lastAnalysis;
        this.equilibrium = child.equilibrium;
        this.modeSlicesById = child.modeSlicesById;
        this.polarMapsById = child.polarMapsById;
        this.classificationParameters = child.classificationParameters;
        this.patchState({...child.getSnapshot(),ownerSourceId:source.id,sourceDatasetLabel:source.label,
          activeDomain:this.snapshot.activeDomain,reportResults:results,
          reportConfig:{...this.snapshot.reportConfig,resultId:first.id},sweepRows,
          statusMessage:`Batch completed: ${successful.length} of ${members.length} members.${scanWarning}`});
      } else {
        this.patchState({sweepRows,reportResults:[],reportConfig:{...this.snapshot.reportConfig,resultId:null},
          statusMessage:`All ${members.length} batch members failed.${scanWarning}`});
      }
    } finally {
      analysis.finish();
      if (request === this.analysisRequest && this.jobInFlight === key) this.jobInFlight = null;
    }
  }

  async runAnalysis(api: ControlRoomApi, operation: TextureAnalysisJobOperationV2,
      parameters: Readonly<Record<string, unknown>> = {},
      phasorOverride?: TextureReview["phasorConvention"], parentSignal?: AbortSignal,
      options?: {readonly expectedSourceProof?:TextureSourceProof; readonly recordHistory?:boolean; readonly workspaceScope?:string;
        readonly validateManifest?:(manifest:TextureResultManifestResourceV2) => boolean}): Promise<void> {
    if (this.source?.kind === "folder-batch") {
      if (options?.validateManifest) throw new Error("Select a single source for validated evidence.");
      return this.runBatchAnalysis(api, this.source, operation, parameters, parentSignal);
    }
    const source = this.resolveJobSourceSpec();
    const generation = this.generation;
    // Pin each request and its observer to the source incarnation.
    const scope = this.source?.kind === "active-study"
      ? extractActiveStudySourceIdentity(this.source).sessionScopeKey
      : options?.workspaceScope ?? api.getSessionScopeKey?.() ?? await resolveTextureWorkspaceScope(api);
    if (generation !== this.generation) return;
    if (!scope) {
      throw new Error("A confirmed source session scope is required.");
    }
    const requestOptions = {sessionScopeKey:scope};
    const cfg = this.snapshot.classifierConfig;
    const phasor = phasorOverride ?? (cfg.phasorConvention === "exp_minus_i_omega_t" ? "exp_minus_i_omega_t" : "exp_plus_i_omega_t");
    const classifierConfig = {center_mode:cfg.centerMode, ...(cfg.centerMode === "manual" ? {center_xy_m:cfg.manualCenterXyM} : {}),
      r_min_m:cfg.rMinM,r_max_m:cfg.rMaxM,m_max:cfg.mMax,n_r:cfg.nR,n_phi:cfg.nPhi,
      projection:cfg.projection,purity_threshold:cfg.purityThreshold,standing_asymmetry_threshold:cfg.standingAsymmetryThreshold,
      radial_node_noise_rel:cfg.radialNodeNoiseRel};
    const merged: Record<string, unknown> = { ...(this.overrides.length ? {overrides:this.overrides} : {}),
      ...parameters, ...(operation === "classify_modes" && !parameters.classifier_config ? {classifier_config:classifierConfig} : {}) };
    if (Array.isArray(merged.overrides) && merged.overrides.length === 0) delete merged.overrides;
    const effective: Readonly<Record<string, unknown>> = merged;
    const support = effective.support && typeof effective.support === "object" && !Array.isArray(effective.support)
      ? effective.support as Readonly<Record<string, unknown>> : null;
    const objectId = typeof effective.object_id === "string" ? effective.object_id : null;
    const ref = effective.reference_source;
    let referenceSource: TextureJobSourceSpecV2 | null = null;
    if (ref != null) {
      if (typeof ref !== "object" || Array.isArray(ref)) throw new Error("reference_source must be a source specification.");
      const r = ref as Record<string, unknown>;
      if (r.kind === "artifact_path" && typeof r.path === "string" && r.path.trim()) {
        referenceSource = {kind:"artifact_path",path:r.path,stage_id:typeof r.stage_id === "string" ? r.stage_id : null,
          dataset_id:typeof r.dataset_id === "string" ? r.dataset_id : null};
      } else if (r.kind === "saved_run" && typeof r.run_id === "string" && r.run_id.trim()) {
        referenceSource = {kind:"saved_run",run_id:r.run_id,stage_id:typeof r.stage_id === "string" ? r.stage_id : null,
          dataset_id:typeof r.dataset_id === "string" ? r.dataset_id : null};
      } else throw new Error("Reference source must be a saved run or trajectory path.");
    }
    const key = JSON.stringify([generation,operation,source,effective]);
    if (this.jobInFlight === key) return;
    const analysis = this.beginAnalysis(parentSignal);
    const {request} = analysis;
    this.jobInFlight = key;
    this.patchState({ statusMessage: `Running ${operation} analysis.` });
    try {
      const job = await api.analysis.textures.submitJob({
        source, operation, parameters:effective, object_id:objectId, support, reference_source:referenceSource,
        analysis_device:effective.analysis_device === "gpu" ? "gpu" : effective.analysis_device === "auto" ? "auto" : "cpu",
        phasor_convention: phasor,
      }, requestOptions);
      if (analysis.signal.aborted) return;
      if (job.operation !== operation) throw new Error("Texture job identity changed.");
      let resultId = job.result_id ?? null;
      if (!resultId && (job.status === "queued" || job.status === "running")) {
        const completed = await this.jobObserver.wait(job, analysis.signal, scope);
        resultId = completed.result_id ?? null;
      }
      if (!resultId) throw new Error("Analysis returned no result.");
      let manifest = await api.analysis.textures.result(resultId, requestOptions);
      if (options?.expectedSourceProof && !sameTextureSourceProof(options.expectedSourceProof, textureSourceProof(manifest))) {
        throw new Error("The measured source or execution has changed. The saved recipe was not applied.");
      }
      if (manifest.result_id !== resultId || (options?.validateManifest && !options.validateManifest(manifest))) {
        throw new Error("The result identity or physical support differs. The result was not applied.");
      }
      if (manifest.bicoherence && operation === "bicoherence_3ms") {
        const axis = manifest.blocks.find(b=>b.kind === "frequency_axis_hz" || b.block_id === "bicoherence_f_axis_hz");
        const matrix = manifest.blocks.find(b=>b.kind === "bicoherence_sq" || b.block_id === "bicoherence_sq_matrix");
        if (!axis || !matrix) throw new Error("Bicoherence result is missing its measured binary blocks.");
        const [a, b] = await Promise.all([api.analysis.textures.block(resultId, axis.block_id, requestOptions),
          api.analysis.textures.block(resultId, matrix.block_id, requestOptions)]);
        if (a.status !== "ready" || b.status !== "ready") throw new Error("Bicoherence blocks are unavailable.");
        const axisData = a.data, matrixData = b.data;
        if (axisData.shape.length !== 1 || matrixData.shape.length !== 2 || matrixData.shape[0] !== axisData.values.length ||
            matrixData.shape[1] !== axisData.values.length || matrixData.values.length !== axisData.values.length ** 2) {
          throw new Error("Bicoherence block dimensions do not match.");
        }
        manifest = {...manifest, bicoherence:{...manifest.bicoherence,
          f_axis_hz:Array.from(axisData.values), bicoherence_sq:Array.from(matrixData.values)}};
      }
      if (operation === "lattice" && manifest.summary.lattice_blocks_schema === "lattice_arrays.v1") {
        const summary = await hydrateLatticeSummary(manifest.summary, manifest.blocks, async id => {
          const block = await api.analysis.textures.block(resultId!, id, requestOptions);
          if (block.status !== "ready") throw new Error(`Lattice block ${id} is unavailable.`);
          return block.data;
        });
        manifest = {...manifest, summary};
      }
      const recordedProfiles = operation === "classify_modes" && manifest.summary.mode_profiles
        ? await hydrateRecordedModeProfiles(manifest.summary, manifest.blocks,
            manifest.mode_classification?.modes.map(m=>m.mode_id) ?? [], async id => {
              const block = await api.analysis.textures.block(resultId!, id, requestOptions);
              if (block.status !== "ready") throw new Error(`Mode profile block ${id} is unavailable.`);
              return block.data;
            }) : null;
      const samples: TextureTrackSampleWireV2[] = [];
      let metadata: NonNullable<import("@/kernel/api/apiTypes").TextureTrackPageResourceV2["tracks"]> = [];
      const events: import("@/kernel/api/apiTypes").TextureEventWireV2[] = [];
      let cursor: string | undefined;
      do {
        const page = await api.analysis.textures.tracks(resultId, {limit: 1000, ...(cursor ? {cursor} : {})}, requestOptions);
        if (page.result_id !== resultId) throw new Error("Texture result revision changed.");
        metadata = page.tracks ?? metadata;
        samples.push(...page.items);
        cursor = page.next_cursor ?? undefined;
      } while (cursor && generation === this.generation && request === this.analysisRequest);
      do {
        const page = await api.analysis.textures.events(resultId, {limit: 1000, ...(cursor ? {cursor} : {})}, requestOptions);
        if (page.result_id !== resultId) throw new Error("Texture event revision changed.");
        events.push(...page.items);
        cursor = page.next_cursor ?? undefined;
      } while (cursor && generation === this.generation && request === this.analysisRequest);
      if (generation !== this.generation || request !== this.analysisRequest) return;
      this.resultId = resultId;
      if (operation === "track" && !Array.isArray(effective.overrides)) {
        this.baseTrackRevision = this.source?.kind === "active-study"
          ? liveTextureReviewRevision(this.source.id, manifest, samples, events, effective, phasor)
          : manifest.revision;
        this.baseSceneBinding = this.source?.kind === "active-study"
          ? bindTextureScene(manifest, samples, events, effective, phasor) : null;
        this.baseLiveReviewSource = this.source?.kind === "active-study" && this.baseTrackRevision &&
          manifest.provenance.field_revision != null && (manifest.provenance.mesh_revision != null || manifest.provenance.discretization === "fdm")
          ? {sourceId:manifest.source_id, fieldRevision:String(manifest.provenance.field_revision),
             meshRevision:manifest.provenance.mesh_revision == null ? null : String(manifest.provenance.mesh_revision)} : undefined;
        this.baseTrackPhasor = phasor;
        this.baseTrackParameters = Object.fromEntries(Object.entries(effective).filter(([key])=>key !== "overrides"));
      }
      this.lastAnalysis = {operation, parameters:effective, source, referenceSource, objectId, support, phasorConvention:phasor};
      this.reportAnalyses.set(resultId, this.lastAnalysis);
      if (scope) this.reportScopes.set(resultId, scope);
      else this.reportScopes.delete(resultId);
      this.applyManifest(manifest, samples, events, operation, metadata);
      this.patchState({reportResults:[...this.snapshot.reportResults.filter(r=>r.id !== resultId),
        {id:resultId,operation,complete:manifest.completeness?.is_complete !== false,
         resultCacheKey: manifest.cache_key, datasetRevision: manifest.dataset_revision,
         populationWindow:readPopulationWindow(manifest.summary.population_window_drift),
         modeIds:manifest.mode_classification?.modes.map(m=>m.mode_id) ?? []}],
        reportConfig:{...this.snapshot.reportConfig,resultId}});
      if (operation === "classify_modes" && !effective.branch_tracking &&
          (effective.modes != null || effective.recorded_modes != null)) {
        this.classificationParameters = effective;
        const measured = measuredModeSlices(effective);
        this.equilibrium = measured.equilibrium;
        this.modeSlicesById = measured.slices;
        const maps: Record<string, PolarUnwrappedMap> = {};
        if (measured.equilibrium && manifest.mode_classification) {
          const center = this.snapshot.invariants.centerXyM;
          for (const [id, slice] of Object.entries(measured.slices)) {
            if (!manifest.mode_classification.modes.some(m=>m.mode_id === id)) continue;
            maps[id] = unwrapPolarModeSlice(slice, measured.equilibrium, {
              centerXyM:center, rMinM:cfg.rMinM,rMaxM:cfg.rMaxM,mMax:cfg.mMax,nR:cfg.nR,nPhi:cfg.nPhi,projection:cfg.projection,
            });
          }
        }
        if (recordedProfiles) Object.assign(maps, recordedProfiles.maps);
        this.polarMapsById = maps;
        this.patchState({
          ...(recordedProfiles ? {classifiedModes:this.snapshot.classifiedModes.map(m => {
            const profile = recordedProfiles.radial[m.modeId];
            return profile ? {...m, dominantProfile:profile, profilesByM:[profile]} : m;
          })} : {}),
          polarMap:this.snapshot.selectedModeId ? maps[this.snapshot.selectedModeId] ?? null : null,
          hasSavedFieldFrames:Object.keys(measured.slices).length > 0});
      }
      if (options?.recordHistory !== false) {
        await this.saveAnalysisRecipe(api, manifest, resultId, operation, effective, phasor, generation);
      }
    } catch (error) {
      if (generation !== this.generation || request !== this.analysisRequest) return;
      this.patchState({statusMessage: error instanceof Error ? error.message : "Texture analysis failed."});
      throw error;
    } finally {
      analysis.finish();
      if (request === this.analysisRequest && this.jobInFlight === key) this.jobInFlight = null;
    }
  }

  private applyManifest(manifest: TextureResultManifestResourceV2, samples: readonly TextureTrackSampleWireV2[],
      events: readonly import("@/kernel/api/apiTypes").TextureEventWireV2[], operation: TextureAnalysisJobOperationV2,
      metadata: NonNullable<import("@/kernel/api/apiTypes").TextureTrackPageResourceV2["tracks"]>): void {
    const tracks = textureWireToTracks(samples, metadata);
    const modes = manifest.mode_classification;
    const inv = modes?.texture_invariants;
    const classifiedModes = modes?.modes.map(m => modeWireToView(m, modes.phasor_convention)) ?? [];
    const requestedTrack = typeof manifest.summary.selected_track_id === "string" ? manifest.summary.selected_track_id : null;
    const availableIds = new Set(tracks.map(t => t.trackId));
    const priorSelection = this.snapshot.selectedTrackIds.filter(id => availableIds.has(id));
    const focused = requestedTrack && availableIds.has(requestedTrack) ? requestedTrack
      : this.snapshot.focusedTrackId && availableIds.has(this.snapshot.focusedTrackId) ? this.snapshot.focusedTrackId
      : tracks[0]?.trackId ?? null;
    const priorFrame = this.snapshot.inspectedFrameIndex;
    const frame = tracks.find(t => t.trackId === focused)?.points.some(p => p.sampleIndex === priorFrame)
      ? priorFrame : tracks.find(t => t.trackId === focused)?.points[0]?.sampleIndex ?? 0;
    const cd = manifest.summary.circular_dichroism;
    const responseOnly = operation === "classify_modes" && !modes && !!cd;
    const frcOnly = operation === "bicoherence_3ms" && !!manifest.summary.driven_frc &&
      !manifest.bicoherence && !manifest.summary.hilbert && !manifest.summary.core_energy_polarity;
    const cdData = cd && typeof cd === "object" ? cd as Record<string, unknown> : {};
    const measuredNumbers = (v: unknown): number[] => Array.isArray(v)
      ? v.map(n => typeof n === "number" && Number.isFinite(n) ? n : NaN) : [];
    this.patchState({
      ...(operation === "lattice" || !tracks.length ? {} : {tracks, events,
        spatialSupport:manifest.support, spatialResultId:manifest.result_id, spatialResultRevision:manifest.revision,
        selectedTrackIds: priorSelection.length
          ? focused && !priorSelection.includes(focused) ? [...priorSelection, focused] : priorSelection
          : tracks.map(t=>t.trackId),
        focusedTrackId: focused, inspectedFrameIndex: frame, followMode: "inspect_frame" as const}),
      ...(!responseOnly && !frcOnly ? {hasSavedFieldFrames: false} : {}), provenance: manifest.provenance,
      ...(modes || (operation === "classify_modes" && !manifest.summary.branch_tracking && !responseOnly) ? {classifiedModes, selectedModeId: classifiedModes[0]?.modeId ?? null,
      doublets: modes?.doublets.map(d=>({nR:d.n_r, absM:d.abs_m, modePlusId:d.mode_plus_id,
        modeMinusId:d.mode_minus_id, frequencyPlusHz: classifiedModes.find(m=>m.modeId===d.mode_plus_id)?.frequencyHz ?? 0,
        frequencyMinusHz: classifiedModes.find(m=>m.modeId===d.mode_minus_id)?.frequencyHz ?? 0, splittingHz:d.splitting_hz})) ?? []} : {}),
      ...(inv ? {invariants:{ q: inv.q, trust: inv.trust, p: inv.p, c: inv.c, w: inv.w,
        helicityRad: inv.helicity_rad, textureClass: (["Vortex","Antivortex","Néel Skyrmion","Bloch Skyrmion","Antiskyrmion",
          "Skyrmionium","Bimeron","Multi-Core / Hybrid","Uniform / Unresolved"].includes(inv.texture_class)
          ? inv.texture_class : "Uniform / Unresolved") as MagneticTextureClass, centerXyM: inv.center_xy_m,
        coreRadiusM: inv.core_radius_m,
        // Core energy requires the aperture and source in the qualified measurement panel.
        coreLocalEnergyJ: null, multiCoreDetected: inv.multi_core_detected }} : {}),
      spectroscopy: { ...this.snapshot.spectroscopy,
        ...(operation === "thiele_fit" ? {thieleFit:manifest.thiele_fit ?? createInitialBundle().state.spectroscopy.thieleFit,
          hasThieleFit:!!manifest.thiele_fit} : {}),
        ...(operation === "bicoherence_3ms" && !manifest.summary.core_energy_polarity && !frcOnly ? {
          bicoherence:manifest.bicoherence ?? createInitialBundle().state.spectroscopy.bicoherence,
          hilbertTimeS:[], hilbertEnvelopeM:[], hilbertInstFreqHz:[],
          frcFrequenciesHz:[], frcAmplitude:[], frcStableMask:[], backboneFrequenciesHz:[], backboneAmplitude:[],
          floquetExponentsRealPerS:[], floquetGrowthResolutionPerS:NaN,
        } : {}),
        ...(operation === "classify_modes" && !manifest.summary.branch_tracking && !!cd ? {
          frequenciesHz:measuredNumbers(cdData.frequencies_hz),
          chiPlusImag:measuredNumbers(cdData.chi_plus_imag_loss),
          chiMinusImag:measuredNumbers(cdData.chi_minus_imag_loss),
          circularDichroism:measuredNumbers(cdData.d_cd),
        } : {}),
      },
      statusMessage: `${operation} result ${manifest.result_id}. ${manifest.completeness?.is_complete === false
        ? "Incomplete source; " + String(manifest.completeness.gap_count ?? "unknown") + " gaps. " : ""}${manifest.warnings.join(" ")}`,
    });
    this.applyDomainSummary(manifest, operation);
  }

  private applyDomainSummary(manifest: TextureResultManifestResourceV2, operation: TextureAnalysisJobOperationV2): void {
    const s = manifest.summary;
    // Keep source-bound measurements with their own result identity. Clear a prior
    // result for the same operation when the new result has no such measurement.
    const measurementKeys: readonly [TextureMeasurementKind, string][] = [
      ["bicoherence", "bicoherence_evidence"], ["collective", "msd_analysis"],
      ["collective", "orbit_phases"], ["collective", "collective_spectrum"],
      ["collective", "delta_m_measurement"], ["branches", "branch_tracking"],
      ["energy_polarity", "core_energy_polarity"],
    ];
    const nextMeasurements = {...this.snapshot.measurementResults};
    const relevant = operation === "collective" ? ["collective"] :
      operation === "classify_modes" && (!s.circular_dichroism && !s.rf_diagnostics || s.branch_tracking) ? ["branches"] :
      operation === "bicoherence_3ms" && !(s.driven_frc && !manifest.bicoherence && !s.hilbert && !s.core_energy_polarity)
        ? ["bicoherence", "energy_polarity"] : [];
    for (const kind of relevant) delete nextMeasurements[kind as TextureMeasurementKind];
    for (const [kind, key] of measurementKeys) {
      if (!relevant.includes(kind) || !s[key] || typeof s[key] !== "object") continue;
      const previous = nextMeasurements[kind];
      const summary = {...previous?.summary, [key]: measurementRecord(s[key])};
      const blocks = manifest.blocks.filter(b => {
        if (kind === "collective") return /^(msd_|orbit_|density_power$|longitudinal_power$|transverse_power$|radius_power$|delta_m_power$|delta_m_measured_components$|delta_m_local_power$)/.test(b.block_id);
        if (kind === "branches") return /^branch_/.test(b.block_id);
        if (kind === "energy_polarity") return /^core_(energy|polarity|q|counts)(_|$)/.test(b.block_id);
        return false;
      }).map(b => ({id:b.block_id, unit:b.unit, shape:b.shape, byteLength:b.byte_length}));
      const result: TextureMeasurementResult = {resultId:manifest.result_id, summary, blocks,
        unavailable:manifest.warnings};
      nextMeasurements[kind] = result;
    }
    this.patchState({measurementResults:nextMeasurements});
    const nums = (v: unknown): number[] => Array.isArray(v) ? v.map(n => typeof n === "number" && Number.isFinite(n) ? n : NaN) : [];
    const rows = (v: unknown): unknown[][] => Array.isArray(v) ? v.map(r => Array.isArray(r) ? r : []) : [];
    const records = (v: unknown): Record<string, unknown>[] => Array.isArray(v) ? v.filter((x): x is Record<string, unknown> => !!x && typeof x === "object" && !Array.isArray(x)) : [];
    const n = (v: unknown): number | null => typeof v === "number" && Number.isFinite(v) ? v : null;
    if (operation === "classify_modes" || operation === "bicoherence_3ms") {
      const hilbert = s.hilbert && typeof s.hilbert === "object" ? s.hilbert as Record<string, unknown> : null;
      const frc = s.driven_frc && typeof s.driven_frc === "object" ? s.driven_frc as Record<string, unknown> : null;
      const backbone = (frc?.backbone_fit ?? hilbert?.backbone_fit) as Record<string, unknown> | null | undefined;
      const frequencies = nums(frc?.frequencies_hz), power = nums(frc?.power_p);
      const overlay = s.floquet_overlay && typeof s.floquet_overlay === "object" ? s.floquet_overlay as Record<string, unknown> : {};
      const floquetPoints = records(overlay.points);
      const growth = frequencies.map(() => NaN);
      const resolutions: number[] = [];
      for (const point of floquetPoints) {
        const i = n(point.point_index), g = n(point.max_growth_per_s), r = n(point.growth_sign_resolution_per_s);
        if (i != null && Number.isInteger(i) && i >= 0 && i < growth.length && g != null && r != null && r > 0) {
          growth[i] = g;
          resolutions.push(r);
        }
      }
      if (hilbert || frc) {
        this.patchState({spectroscopy:{...this.snapshot.spectroscopy,
          ...(hilbert ? {hilbertTimeS:nums(hilbert.timestamps_s), hilbertEnvelopeM:nums(hilbert.envelope),
            hilbertInstFreqHz:nums(hilbert.f_inst_masked_hz)} : {}),
          ...(frc ? {frcFrequenciesHz:frequencies, frcAmplitude:power,
            frcStableMask:Array.isArray(frc.point_stability) ? frc.point_stability.map(x=>x === "stable" ? true : x === "unstable" ? false : null) : []} : {}),
          ...(backbone ? {slavinTiberkevichCoeffN_Hz:n(backbone.nonlinear_shift_n_hz) ?? NaN} : {}),
          backboneFrequenciesHz:backbone && n(backbone.f_0_hz) != null && n(backbone.nonlinear_shift_n_hz) != null
            ? power.map(p=>(backbone.f_0_hz as number)+(backbone.nonlinear_shift_n_hz as number)*p) : [],
          backboneAmplitude:backbone ? power : [],
          floquetExponentsRealPerS:growth, floquetGrowthResolutionPerS:resolutions.length ? Math.max(...resolutions) : NaN,
        }});
      }
    }
    if (operation === "waveguide") {
      const scattering = s.scattering && typeof s.scattering === "object" ? s.scattering as Record<string, unknown> : {};
      const complexAbs = (v: unknown): number[] => Array.isArray(v) ? v.map(z => {
        if (!z || typeof z !== "object") return NaN;
        const c = z as Record<string, unknown>;
        return typeof c.real === "number" && typeof c.imag === "number" ? Math.hypot(c.real, c.imag) : NaN;
      }) : [];
      const moving = s.moving_scattering && typeof s.moving_scattering === "object" ? s.moving_scattering as Record<string, unknown> : null;
      const control = s.control_alignment && typeof s.control_alignment === "object" ? s.control_alignment as Record<string, unknown> : {};
      const presentCases = new Set(Array.isArray(control.present_cases) ? control.present_cases.map(String) : []);
      const protocol = s.protocol_provenance && typeof s.protocol_provenance === "object"
        ? (s.protocol_provenance as Record<string, unknown>).source_case : null;
      const measuredProtocol = typeof protocol === "string" && /^W[0-5]$/.test(protocol)
        ? protocol as WaveguideControlProtocolId : null;
      const t = rows(scattering.t_amplitudes);
      const incident = n(scattering.incident_branch) ?? 0;
      const flux = scattering.power_normalized === true;
      const currentTime = this.snapshot.tracks.find(t => t.trackId === this.snapshot.focusedTrackId)
        ?.points.find(p => p.sampleIndex === this.snapshot.inspectedFrameIndex)?.timeS;
      const cursor = currentTime == null ? 0 : nearestTextureTimeIndex(nums(s.times_s), currentTime) ?? 0;
      this.patchState({waveguideCursorIndex:cursor, waveguideMapTimeS:null, waveguide:{ ...this.snapshot.waveguide,
        resultId:manifest.result_id, fieldFrameCount:manifest.frame_count > 0 ? manifest.frame_count : null,
        activeProtocol:measuredProtocol, measuredProtocol,
        timeS:nums(s.times_s),
        sCurvilinearM:nums(s.s_m), uTransverseM:nums(s.u_m), edgeClearanceM:nums(s.edge_clearance_m),
        tangentialSpeedMS:nums(s.velocity_s_m_s), glsHallAngleDeg:n(s.hall_angle_deg),
        kinematicAngleDeg:s.hall_qualified === true ? null : n(s.hall_angle_deg),
        glsQualified:s.hall_qualified === true, glsGateSummary:String(s.hall_reason_code ?? "No qualified Hall estimate."),
        fluxNormalized:flux, transmissionPowerT:flux && Array.isArray(scattering.transmission_power) ? nums(scattering.transmission_power) : null,
        reflectionPowerR:flux && Array.isArray(scattering.reflection_power) ? nums(scattering.reflection_power) : null,
        balanceResidual:flux && Array.isArray(scattering.balance_residual) ? nums(scattering.balance_residual) : null,
        frequenciesHz:nums(scattering.frequencies_hz), amplitudeRatioTransmitted:complexAbs(t.map(row => row[incident])),
        phaseShiftRad:nums(scattering.relative_phase_shift_rad),
        probeTimeS:nums(control.times_s), probeUpstreamSignal:nums(control.background_subtracted_incident), probeDownstreamSignal:[],
        netWaveDisplacementSM:nums(control.net_wave_displacement_s_m), netWaveDisplacementUM:nums(control.net_wave_displacement_u_m),
        netWaveVelocityMS:nums(control.net_wave_velocity_s_m_s),
        controlWarnings:Array.isArray(control.warnings) ? control.warnings.map(String) : [],
        movingScattering:moving ? {stationary:moving.is_stationary === true,reason:typeof moving.stationary_reason_code === "string" ? moving.stationary_reason_code : null,
          elasticPower:n(moving.elastic_power),sidebandPower:n(moving.sideband_power),sidebandRatio:n(moving.sideband_ratio),
          offsetsHz:nums(moving.dominant_sideband_offsets_hz)} : null,
        protocols:this.snapshot.waveguide.protocols.map(p => ({...p, stationaryValid:false,
          summary: presentCases.has(p.id)
            ? "Measured control case available" : "No measured control case loaded"})),
      }});
    }
    if (operation === "lattice") {
      const ids = Array.isArray(s.site_ids) ? s.site_ids.map(String) : [];
      const positions = rows(s.positions_m);
      const complexRows = (v: unknown): Record<string, unknown>[] => Array.isArray(v)
        ? v.map(x=>x && typeof x === "object" && !Array.isArray(x) ? x as Record<string, unknown> : {}) : [];
      const psi6 = complexRows(s.psi6_local), psi4 = complexRows(s.psi4_local);
      const coord = nums(s.coordination_numbers), boundary = Array.isArray(s.is_boundary) ? s.is_boundary : [];
      const polygons = Array.isArray(s.voronoi_polygons_m) ? s.voronoi_polygons_m : [];
      const rawSites = ids.flatMap((id,i) => {
        const x = n(positions[i]?.[0]), y = n(positions[i]?.[1]), z = coord[i];
        if (x == null || y == null || !Number.isFinite(z)) return [];
        const p6 = psi6[i], p4 = psi4[i];
        const re6 = n(p6?.real), im6 = n(p6?.imag), re4 = n(p4?.real), im4 = n(p4?.imag);
        const isBoundary = boundary[i] === true;
        const symmetry = s.resolved_symmetry;
        const defectRole = isBoundary ? "boundary_excluded" as const : symmetry === "chain" ? "unclassified" as const
          : symmetry === "square" ? z === 4 ? "bulk_4" as const : z === 5 ? "defect_5" as const : "defect_other" as const
          : z === 5 ? "defect_5" as const : z === 7 ? "defect_7" as const
          : z === 6 ? "bulk_6" as const : "defect_other" as const;
        return [{siteIndex:i, trackId:id, xM:x, yM:y, coordinationNumber:z, isBoundaryCell:isBoundary,
          psi6Abs:re6 == null || im6 == null ? NaN : Math.hypot(re6,im6),
          psi6ArgRad:re6 == null || im6 == null ? NaN : Math.atan2(im6,re6),
          psi4Abs:re4 == null || im4 == null ? NaN : Math.hypot(re4,im4), defectRole,
          voronoiPolygonM:rows(polygons[i]).flatMap(p => {
            const x = n(p[0]), y = n(p[1]); return x == null || y == null ? [] : [[x,y] as const];
          })}];
      });
      const sites = rawSites.map((site, siteIndex) => ({...site, siteIndex}));
      const lookup = new Map(sites.map((site,i)=>[site.trackId,i]));
      const edges = records(s.edges);
      const pairs: [number,number][] = [];
      const distances: number[] = [];
      const seen = new Set<string>();
      for (const e of edges) {
        const a = lookup.get(String(e.source_id)), b = lookup.get(String(e.target_id));
        if (a == null || b == null || a === b) continue;
        const key = [Math.min(a,b), Math.max(a,b)].join(":");
        if (seen.has(key)) continue;
        seen.add(key);
        // A periodic image bond cannot be drawn between primary coordinates without wrapping.
        if (!Array.isArray(e.image_shift) || e.image_shift.every(v => v === 0)) pairs.push([a,b]);
        if (typeof e.distance_m === "number" && Number.isFinite(e.distance_m)) distances.push(e.distance_m);
      }
      this.patchState({lattice:{...this.snapshot.lattice, sites, delaunayEdges:pairs,
        resolvedSymmetry:typeof s.resolved_symmetry === "string" ? s.resolved_symmetry : undefined,
        latticeConstantMedianM:n(s.lattice_constant_median_m) != null && Number(s.lattice_constant_median_m) > 0
          ? Number(s.lattice_constant_median_m) : undefined,
        globalPsi6Abs:n(s.global_psi6_abs) ?? NaN, meanLocalPsi6Abs:n(s.mean_psi6_abs) ?? NaN,
        globalPsi4Abs:n(s.global_psi4_abs) ?? NaN, meanLocalPsi4Abs:n(s.mean_psi4_abs) ?? NaN,
        latticeConstantMeanM:distances.length ? distances.reduce((a,b)=>a+b,0)/distances.length : NaN,
        bulkDefect5Count:sites.filter(x=>x.defectRole === "defect_5").length,
        bulkDefect7Count:sites.filter(x=>x.defectRole === "defect_7").length,
        disclination57Pairs:n(s.dislocation_57_count) ?? 0, boundaryExcludedCount:sites.filter(x=>x.isBoundaryCell).length,
        pairCorrelationR_M:nums(s.pair_r_m), pairCorrelationG:nums(s.pair_g),
        pairNormalization:typeof s.lattice_pair_normalization === "string" ? s.lattice_pair_normalization : null,
        structureFactorKxRadPerM:rows(s.k_vectors_rad_m).map(p=>n(p[0]) ?? NaN),
        structureFactorKyRadPerM:rows(s.k_vectors_rad_m).map(p=>n(p[1]) ?? NaN),
        structureFactorS:nums(s.structure_s),
        unavailableReasons:s.lattice_unavailable && typeof s.lattice_unavailable === "object"
          ? Object.values(s.lattice_unavailable as Record<string, unknown>).filter((v): v is string => typeof v === "string") : [],
      }});
    }
    if (operation === "collective") {
      const drift = rows(s.drift_m), comoving = Array.isArray(s.residual_displacements_m) ? s.residual_displacements_m : [];
      const residual = comoving.map(frame => {
        const positions = rows(frame).map(nums);
        return positions.length ? Math.sqrt(positions.reduce((a,p)=>a+(p[0] ?? NaN)**2+(p[1] ?? NaN)**2,0)/positions.length) : NaN;
      });
      this.patchState({lattice:{...this.snapshot.lattice, collectiveTimeS:nums(s.times_s),
        labDriftRmsM:drift.map(row=>Math.hypot(...nums(row))), comovingResidualRmsM:residual,
        collectiveFrequenciesHz:nums(s.frequencies_hz), collectivePower:[],
      }});
    }
  }

  async fitThiele(api?: ControlRoomApi): Promise<void> {
    if (!api) throw new Error("The analysis API is unavailable.");
    if (!this.snapshot.focusedTrackId) throw new Error("Select a measured track.");
    await this.runAnalysis(api, "thiele_fit", {
      fit_config: {window_samples:this.snapshot.dynamicsConfig.savgolWindow,
        polyorder:this.snapshot.dynamicsConfig.savgolPolyOrder,
        model:this.snapshot.dynamicsConfig.includeMassTerm ? "massive" : "massless"},
      track_id: this.snapshot.focusedTrackId,
    });
  }

  async computeBicoherence(api?: ControlRoomApi, evidence: Readonly<Record<string, unknown>> = {}): Promise<void> {
    if (!api) throw new Error("The analysis API is unavailable.");
    if (!this.snapshot.focusedTrackId) throw new Error("Select a measured track.");
    await this.runAnalysis(api, "bicoherence_3ms", {
      ...evidence, track_id: this.snapshot.focusedTrackId, segment_samples: this.snapshot.dynamicsConfig.welchSegmentLength,
      overlap_fraction: this.snapshot.dynamicsConfig.welchOverlapFraction,
    });
  }

  loadSkyrmionReportText(jsonText: string, analysisContext?: AnalysisContextStore): SkyrmionReport {
    const report = parseSkyrmionReport(jsonText);
    this.applySkyrmionReport(report, analysisContext);
    return report;
  }

  loadReferenceFeGeSkyrmionSample(analysisContext?: AnalysisContextStore): SkyrmionReport {
    const report = buildEmbeddedFeGeSkyrmionReport();
    this.applySkyrmionReport(report, analysisContext, "sample_total");
    return report;
  }

  private applySkyrmionReport(
    report: SkyrmionReport,
    analysisContext?: AnalysisContextStore,
    energyScope: "sample_total" | "unspecified" = "unspecified",
  ): void {
    const converted = convertSkyrmionReportToTrackSeries(report, energyScope);
    const firstValidQ = report.samples.find((s) => s.q !== null)?.q ?? null;
    const firstValidPos = report.samples.find((s) => s.x_m !== null && s.y_m !== null);

    this.source = null;
    this.resetToDefault();
    this.patchState({
      activeDomain: "core", ownerSourceId:null,
      hasSavedFieldFrames: false,
      sourceDatasetLabel: converted.sourceLabel,
      tracks: converted.tracks,
      events: converted.events,
      eventLinkOverrides: {},
      selectedTrackIds: converted.tracks.map((t) => t.trackId),
      focusedTrackId: converted.tracks[0]?.trackId ?? null,
      inspectedFrameIndex: 0,
      followMode: "inspect_frame",
      invariants: {
        q: firstValidQ,
        trust: firstValidQ !== null ? "diagnostic" : "unavailable",
        trustReason: "Portable scalar report without full 2D/3D equilibrium vector slice",
        p: null, c: null, w: null,
        helicityRad: null,
        textureClass: "Uniform / Unresolved",
        centerXyM:
          firstValidPos && firstValidPos.x_m !== null && firstValidPos.y_m !== null
            ? [firstValidPos.x_m, firstValidPos.y_m]
            : null,
        coreRadiusM: null,
        coreLocalEnergyJ: null,
        multiCoreDetected: false,
      },
      statusMessage: `Loaded ${report.schema} "${converted.sourceLabel}" (${report.samples.length} samples; scalar report only — magnetization field frames unavailable).`,
    });

    if (analysisContext) {
      analysisContext.setActiveResultFieldRef(null);
      analysisContext.setSecondaryResultFieldRef(null);
      this.publishSpatialContext(analysisContext);
    }
  }

  /** Submits an ECMA-376 `.pptx` export request via `ControlRoomApi` (command `magnetic-textures.export-pptx`). */
  getReportDownloadScope(currentScope: string | null): string | null {
    const owner = this.snapshot.reportConfig.lastReceiptScopeKey;
    return owner && currentScope === owner ? owner : null;
  }

  async exportPptxReport(
    api?: ControlRoomApi,
    uiCaptures?: readonly PptxUiCaptureAttachmentV2[],
    comparisonResultIds?: readonly string[],
    sessionScopeKey?: string | null,
  ): Promise<TopologicalPptxExportReceiptV2> {
    const cfg = this.snapshot.reportConfig;
    this.patchReportConfig({ exporting: true, exportError: null });
    const eligible = this.snapshot.sweepRows.some(row => row.resultId === cfg.resultId && row.comparisonEligible)
      ? new Set(this.snapshot.sweepRows
          .filter(row => row.comparisonEligible && row.resultId !== cfg.resultId)
          .flatMap(row => row.resultId ? [row.resultId] : []))
      : new Set<string>();
    const compared = comparisonResultIds === undefined ? [...eligible] : [...comparisonResultIds];

    try {
      if (new Set(compared).size !== compared.length || compared.some(id => !eligible.has(id))) {
        throw new Error("Select distinct, comparable results from the current series.");
      }
      if (!cfg.resultId) throw new Error("Run a source-bound analysis before exporting a report.");
      if (!sessionScopeKey || this.reportScopes.get(cfg.resultId) !== sessionScopeKey ||
          compared.some(id => this.reportScopes.get(id) !== sessionScopeKey)) {
        throw new Error("The report result does not belong to the confirmed session scope.");
      }
      if (this.snapshot.reportResults.find(r=>r.id === cfg.resultId)?.complete === false)
        throw new Error("An incomplete result cannot be exported as a completed measurement.");
      if (cfg.attachUiCapture && (!uiCaptures?.length || uiCaptures !== this.getUiCaptures()))
        throw new Error("Capture the selected result and mode before exporting.");
    } catch (error) {
      this.patchReportConfig({exporting:false, exportError:error instanceof Error ? error.message : "Export unavailable."});
      throw error;
    }
    const selected = this.snapshot.reportResults.find(result => result.id === cfg.resultId);
    const request: TopologicalPptxExportRequestV2 = {
      expected_result_cache_key: selected?.resultCacheKey,
      expected_dataset_revision: selected?.datasetRevision,
      result_id:cfg.resultId,
      output_filename: cfg.outputFilename,
      theme: cfg.theme,
      overwrite: cfg.overwrite,
      include_sections: cfg.includeSections,
      comparison_result_ids: compared,
      selected_mode_ids: this.snapshot.selectedModeId &&
        selected?.modeIds.includes(this.snapshot.selectedModeId)
        ? [this.snapshot.selectedModeId] : [],
      ui_capture_attachments: cfg.attachUiCapture && uiCaptures ? uiCaptures : [],
    };

    const generation = this.generation;
    try {
      if (api) {
        const receipt = await api.analysis.reports.exportPptx(request, {sessionScopeKey:sessionScopeKey!});
        if (generation !== this.generation) throw new Error("The report session changed during export.");
        const bound = receipt.provenance_binding;
        if ((bound && bound.result_id !== cfg.resultId) ||
            (selected?.resultCacheKey != null && bound?.result_cache_key !== selected.resultCacheKey) ||
            (selected?.datasetRevision != null && bound?.dataset_revision !== selected.datasetRevision)) {
          throw new Error("The report receipt does not match the selected result and dataset revision.");
        }
        this.patchReportConfig({
          exporting: false,
          lastReceipt: receipt,
          lastReceiptScopeKey: sessionScopeKey ?? null,
          exportError: null,
        });
        this.patchState({
          statusMessage: `Exported verified PPTX "${receipt.output_path}" (${receipt.slide_count} slides, SHA-256 ${receipt.sha256.slice(0, 12)}…).`,
        });
        return receipt;
      }

      throw new Error("The report API is unavailable. No file was exported.");
    } catch (err) {
      const msg = err instanceof Error ? err.message : "PPTX report export failed.";
      if (generation === this.generation) this.patchReportConfig({
        exporting: false,
        exportError: msg,
      });
      throw err;
    }
  }

  publishModeFieldToContext(modeId: string, analysisContext: AnalysisContextStore): void {
    if (!this.modeSlicesById[modeId]) return;
    const sourceId = analysisContext.getSnapshot().activeSource?.id ?? "magtex-reference";
    const fieldRef = this.buildFieldRefForMode(modeId, sourceId);
    if (fieldRef) {
      analysisContext.setActiveResultFieldRef(fieldRef);
    }
  }

  private spatialInteractionKey(): string | null {
    if (this.liveScopeKey && this.liveMonitorId && this.liveSubscriptionId) {
      return liveTextureInteractionKey(this.liveScopeKey, this.liveMonitorId, this.liveSubscriptionId);
    }
    const {ownerSourceId, spatialResultId, spatialResultRevision} = this.snapshot;
    return ownerSourceId && spatialResultId && spatialResultRevision
      ? analysisTextureInteractionKey(ownerSourceId, spatialResultId, spatialResultRevision) : null;
  }

  restoreLiveSpatialSelection(): void {
    if (!this.liveSubscriptionId) return;
    const selection = liveTextureTracksStore.getSnapshot();
    if (!selection.pendingInteraction || !selection.ownerKey || selection.ownerKey !== this.spatialInteractionKey() ||
        selection.inspectionTimeS == null) return;
    const validIds = new Set(this.snapshot.tracks.map(t => t.trackId));
    const selected = selection.selectedTrackIds.filter(id => validIds.has(id));
    const focused = selection.focusedTrackId && selected.includes(selection.focusedTrackId) ? selection.focusedTrackId : selected[0] ?? null;
    const points = focused ? this.snapshot.tracks.find(t => t.trackId === focused)?.points :
      this.snapshot.tracks.flatMap(t => t.points);
    const sample = points?.find(p =>
      Math.abs(p.timeS - selection.inspectionTimeS!) <= Math.max(1e-18, Math.abs(selection.inspectionTimeS!) * 1e-12));
    if (!sample) return;
    liveTextureTracksStore.acknowledgeOwnedSelection(selection.ownerKey);
    this.patchState({selectedTrackIds:selected, focusedTrackId:focused, inspectedFrameIndex:sample.sampleIndex, followMode:"inspect_frame"});
  }

  acceptSpatialInteraction(interaction: TextureInteraction, analysisContext: AnalysisContextStore): void {
    if (interaction.ownerKey !== this.spatialInteractionKey() ||
        analysisContext.getSnapshot().activeSource?.id !== this.snapshot.ownerSourceId) return;
    const track = this.snapshot.tracks.find(t => t.trackId === interaction.trackId);
    const point = track?.points.find(p => Math.abs(p.timeS - interaction.timeS) <= Math.max(1e-18, Math.abs(interaction.timeS)*1e-12));
    if (!point) return;
    liveTextureTracksStore.acknowledgeOwnedSelection(interaction.ownerKey);
    const current = this.snapshot.selectedTrackIds;
    const selected = interaction.additive ? (current.includes(track!.trackId)
      ? current.filter(id => id !== track!.trackId) : [...current, track!.trackId]) : [track!.trackId];
    const focused = selected.includes(track!.trackId) ? track!.trackId : selected[0] ?? null;
    this.patchState({selectedTrackIds:selected, focusedTrackId:focused,
      inspectedFrameIndex:point.sampleIndex, followMode:"inspect_frame",
      ...(this.snapshot.waveguide.resultId && this.snapshot.waveguide.activeProtocol === this.snapshot.waveguide.measuredProtocol
        ? {waveguideMapTimeS:null, waveguideCursorIndex:this.waveguideIndexForFrame(focused, point.sampleIndex) ?? this.snapshot.waveguideCursorIndex} : {})});
    this.queueTrackReviewSave();
    this.publishSpatialContext(analysisContext);
  }

  publishSpatialContext(analysisContext: AnalysisContextStore): void {
    const ctx = analysisContext.getSnapshot();
    const sourceId = ctx.activeSource?.id ?? null;
    const support = textureSupportToOverlay(this.snapshot.spatialSupport);
    const key = this.spatialInteractionKey();
    if (!sourceId || sourceId !== this.snapshot.ownerSourceId || !support || !key) {
      if (ctx.spatialOverlay?.overlayId.startsWith("magtex:")) {
        analysisContext.setSpatialOverlay(null);
        analysisContext.setTextureSelection(null);
      }
      return;
    }
    const selectedMode = this.snapshot.classifiedModes.find(m => m.modeId === this.snapshot.selectedModeId) ?? null;
    const focused = this.snapshot.tracks.find(t => t.trackId === this.snapshot.focusedTrackId);
    const activeSample = focused?.points.find(p => p.sampleIndex === this.snapshot.inspectedFrameIndex) ??
      this.snapshot.tracks.flatMap(t => t.points).find(p => p.sampleIndex === this.snapshot.inspectedFrameIndex) ?? null;
    const timeS = activeSample?.timeS ?? null;
    const overlaySpec = buildSpatialOverlaySpecFromState({
      sourceId, support, interactionKey:key,
      expectedRevision:ctx.activeResultFieldRef?.fieldRevision ?? ctx.activeResultFieldRef?.datasetRevision ?? null,
      tracks:this.snapshot.tracks, selectedTrackIds:this.snapshot.selectedTrackIds,
      focusedTrackId:this.snapshot.focusedTrackId, inspectedFrameIndex:this.snapshot.inspectedFrameIndex,
      invariants:this.snapshot.invariants, overlayConfig:this.snapshot.overlayConfig, selectedMode,
      equilibrium:this.equilibrium,
    });
    analysisContext.setSpatialOverlay({...overlaySpec, activeTimeS:timeS});
    analysisContext.setTextureSelection({ownerKey:sourceId, resultId:this.snapshot.spatialResultId,
      resultRevision:this.snapshot.spatialResultRevision, plane:support.plane,
      sliceCoordinateM:texturePlaneCoordinate(support), frameIndex:this.snapshot.inspectedFrameIndex,
      timeS, selectedTrackIds:this.snapshot.selectedTrackIds, focusedTrackId:this.snapshot.focusedTrackId,
      followMode:this.snapshot.followMode});
    if (this.liveScopeKey && this.liveMonitorId && this.liveSubscriptionId) {
      liveTextureTracksStore.setOwnedSelection(key, this.snapshot.selectedTrackIds, this.snapshot.focusedTrackId,
        this.snapshot.followMode === "inspect_frame" ? timeS : null);
    }
  }

  private buildFieldRefForMode(modeId: string, sourceId: string): ActiveResultFieldRef | null {
    const slice = this.modeSlicesById[modeId];
    const mode = this.snapshot.classifiedModes.find((m) => m.modeId === modeId);
    if (!slice || !mode) return null;
    const modeSlice2D = buildTrajectoryModeSliceFromComplex(slice, mode.frequencyHz);
    const familyName =
      mode.classificationStatus !== "classified"
        ? "Hybrid"
        : mode.m === 0
          ? `Breathing (n_r=${mode.nR}, m=0)`
          : isGyrotropicCandidate(mode)
            ? `Gyrotropic candidate ${mode.rotarySense.toUpperCase()} (n_r=${mode.nR}, m=${mode.m})`
            : `Azimuthal ${mode.rotarySense.toUpperCase()} (n_r=${mode.nR}, m=${mode.m})`;
    return {
      id: `${sourceId}:magtex-mode:${modeId}`,
      sourceId,
      sourceKind: "trajectory-mode-slice",
      discretization: "trajectory",
      label: `${familyName} (${(mode.frequencyHz * 1e-9).toFixed(2)} GHz)`,
      modeId,
      frequencyHz: mode.frequencyHz,
      modeSlice2D,
      representation: this.snapshot.polarRepresentation,
      component: "z",
      showNodes: true,
      showArrows: false,
      plane: "xy",
      sliceFraction: 0.5,
      phasorConvention: mode.phasorConvention,
    };
  }

  private emit(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

export const magneticTexturesStore = new MagneticTexturesModuleStore();

export function useMagneticTexturesSelector<T>(
  selector: (state: MagneticTexturesModuleState) => T,
): T {
  return useSyncExternalStore(
    magneticTexturesStore.subscribe,
    () => selector(magneticTexturesStore.getSnapshot()),
    () => selector(magneticTexturesStore.getSnapshot()),
  );
}
