import type { TextureMeasurementResults } from "./textureDomainMeasurements";
import type {
  PptxReportSectionIdV2,
  PptxReportThemeV2,
  TextureEventWireV2,
  TextureSupportWireV2,
  TextureExecutionProvenanceV2,
  ThieleTrajectoryFitResourceV2,
  ThreeMagnonBicoherenceResourceV2,
  TopologicalPptxExportReceiptV2,
} from "@/kernel/api/apiTypes";
import type { ModeScalarRepresentation } from "@/shared/domain/analysis/modeDiagnostics";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import type {
  ClassifiedTopologicalMode,
  PolarUnwrappedMap,
  TopologicalGyroscopicDoublet,
  TopologicalTangentProjection,
  TopologicalTextureInvariants,
} from "@/shared/domain/analysis/topologicalModes";

export type MagneticTexturesDomainId =
  | "core"
  | "lattice"
  | "waveguide"
  | "modes"
  | "report";

export type CoreSubViewId =
  | "overview"
  | "topology"
  | "tracking"
  | "morphology"
  | "dynamics";

export type CoreDynamicsSeriesId =
  | "position"
  | "trajectory"
  | "velocity"
  | "charge"
  | "radius"
  | "energy";

export type ModesRegimeTabId = "eigensolve" | "driven" | "nonlinear";

export type DrivenAntennaFilterId = "all" | "h_plus" | "h_minus" | "h_z" | "h_x" | "h_y";

export type WaveguideControlProtocolId = "W0" | "W1" | "W2" | "W3" | "W4" | "W5";

export interface MagneticTextureTrackPoint {
  readonly sequence?: number | null;
  readonly sampleIndex: number;
  readonly frameId: string;
  readonly trackId: string;
  readonly segmentId: string;
  readonly timeS: number;
  readonly xM: number | null;
  readonly yM: number | null;
  readonly unwrappedXM: number | null;
  readonly unwrappedYM: number | null;
  readonly imageShift: readonly [number, number];
  readonly vxMS: number | null;
  readonly vyMS: number | null;
  readonly qLocal: number | null;
  readonly polarity: -1 | 0 | 1 | null;
  readonly circulation: -1 | 0 | 1 | null;
  readonly helicityRad: number | null;
  readonly radiusM: number | null;
  readonly semiAxesM: readonly [number, number] | null;
  readonly orientationRad: number | null;
  readonly circularity: number | null;
  readonly wallWidthM: number | null;
  readonly energyJ: number | null;
  readonly qualityCode: string;
}

export interface MagneticTextureTrackSeries {
  readonly trackId: string;
  readonly label: string;
  readonly objectId: string;
  readonly textureClass: string;
  /** Scope declared by the importer. An unlabelled scalar report has no local-energy definition. */
  readonly energyScope?: "sample_total" | "unspecified";
  readonly energySource?: string;
  readonly points: readonly MagneticTextureTrackPoint[];
}

export interface LatticeSiteRecord {
  readonly siteIndex: number;
  readonly trackId: string;
  readonly xM: number;
  readonly yM: number;
  /** Optional geometric disk center for vortex-array displacement separation. */
  readonly diskCenterXM?: number | null;
  readonly diskCenterYM?: number | null;
  readonly coordinationNumber: number;
  readonly isBoundaryCell: boolean;
  readonly psi6Abs: number;
  readonly psi6ArgRad: number;
  readonly psi4Abs: number;
  readonly defectRole: "bulk_4" | "bulk_6" | "defect_5" | "defect_7" | "defect_other" | "boundary_excluded" | "vacancy_neighbor" | "unclassified";
  readonly voronoiPolygonM: readonly (readonly [number, number])[];
}

export interface MagneticLatticeSnapshot {
  readonly resolvedSymmetry?: string;
  readonly latticeConstantMedianM?: number;
  readonly unavailableReasons?: readonly string[];
  readonly pairNormalization?: string | null;
  readonly sites: readonly LatticeSiteRecord[];
  readonly delaunayEdges: readonly (readonly [number, number])[];
  /** Magnitude of complex population mean |<psi_6>| (global orientational order). */
  readonly globalPsi6Abs: number;
  /** Population mean of local magnitudes <|psi_6|> (local hexatic quality). */
  readonly meanLocalPsi6Abs: number;
  readonly globalPsi4Abs: number;
  readonly meanLocalPsi4Abs: number;
  readonly latticeConstantMeanM: number;
  readonly bulkDefect5Count: number;
  readonly bulkDefect7Count: number;
  readonly disclination57Pairs: number;
  readonly boundaryExcludedCount: number;
  readonly pairCorrelationR_M: readonly number[];
  readonly pairCorrelationG: readonly number[];
  readonly structureFactorKxRadPerM: readonly number[];
  readonly structureFactorKyRadPerM: readonly number[];
  readonly structureFactorS: readonly number[];
  readonly collectiveTimeS: readonly number[];
  readonly labDriftRmsM: readonly number[];
  readonly comovingResidualRmsM: readonly number[];
  readonly collectiveFrequenciesHz: readonly number[];
  readonly collectivePower: readonly number[];
}

export interface WaveguideScatteringSnapshot {
  readonly resultId: string | null;
  readonly fieldFrameCount: number | null;
  readonly activeProtocol: WaveguideControlProtocolId | null;
  readonly measuredProtocol: WaveguideControlProtocolId | null;
  readonly probeTimeS: readonly number[];
  readonly netWaveDisplacementSM: readonly number[];
  readonly netWaveDisplacementUM: readonly number[];
  readonly netWaveVelocityMS: readonly number[];
  readonly controlWarnings: readonly string[];
  readonly movingScattering: {readonly stationary:boolean; readonly reason:string | null;
    readonly elasticPower:number | null; readonly sidebandPower:number | null;
    readonly sidebandRatio:number | null; readonly offsetsHz:readonly number[]} | null;
  readonly protocols: readonly {
    readonly id: WaveguideControlProtocolId;
    readonly title: string;
    readonly summary: string;
    readonly meanVelocityMS: number | null;
    readonly stationaryValid: boolean;
  }[];
  readonly timeS: readonly number[];
  readonly sCurvilinearM: readonly number[];
  readonly uTransverseM: readonly number[];
  readonly edgeClearanceM: readonly number[];
  readonly tangentialSpeedMS: readonly number[];
  readonly probeUpstreamSignal: readonly number[];
  readonly probeDownstreamSignal: readonly number[];
  readonly frequenciesHz: readonly number[];
  /** Null when energy-flux normalization is unavailable (amplitude-only mode). */
  readonly transmissionPowerT: readonly number[] | null;
  readonly reflectionPowerR: readonly number[] | null;
  readonly balanceResidual: readonly number[] | null;
  readonly amplitudeRatioTransmitted: readonly number[];
  readonly phaseShiftRad: readonly number[];
  readonly fluxNormalized: boolean;
  readonly kinematicAngleDeg: number | null;
  readonly glsHallAngleDeg: number | null;
  readonly glsHallAngleStdDeg: number | null;
  readonly glsQualified: boolean;
  readonly glsGateSummary: string;
}

export interface DrivenAndNonlinearSpectroscopySnapshot {
  readonly frequenciesHz: readonly number[];
  readonly chiPlusImag: readonly number[];
  readonly chiMinusImag: readonly number[];
  readonly circularDichroism: readonly number[];
  readonly frcFrequenciesHz: readonly number[];
  readonly frcAmplitude: readonly number[];
  readonly frcStableMask: readonly (boolean | null)[];
  readonly backboneFrequenciesHz: readonly number[];
  readonly backboneAmplitude: readonly number[];
  readonly slavinTiberkevichCoeffN_Hz: number;
  readonly hilbertTimeS: readonly number[];
  readonly hilbertEnvelopeM: readonly number[];
  readonly hilbertInstFreqHz: readonly number[];
  readonly coreEnergyJ: readonly number[];
  readonly dynamicChargeQ: readonly number[];
  readonly floquetExponentsRealPerS: readonly number[];
  readonly floquetGrowthResolutionPerS: number;
  readonly hasThieleFit: boolean;
  readonly thieleFit: ThieleTrajectoryFitResourceV2;
  readonly bicoherence: ThreeMagnonBicoherenceResourceV2;
}

export interface TexturePopulationWindow {
  readonly startS: number;
  readonly endS: number;
  readonly sampleCount: number;
  readonly timeGridHash: string;
  readonly objectCounts: readonly {readonly objectId:string; readonly textureClass:string; readonly count:number}[];
  readonly speedMS: number;
}

export interface MultiRunSweepComparisonRow {
  readonly runId: string;
  readonly label: string;
  readonly parameterName: string;
  readonly parameterValue: number | null;
  readonly parameterUnit: string;
  readonly resultId?: string | null;
  readonly comparisonEligible?: boolean;
  readonly error?: string | null;
  readonly coreCount: number | null;
  readonly meanSpeedMS: number | null;
  readonly hallAngleDeg: number | null;
  readonly gyrotropicFreqGHz: number | null;
  readonly doubletSplittingMHz: number | null;
  readonly status: "ok" | "partial" | "failed";
}

export interface MagneticTexturesClassifierConfig {
  readonly centerMode: "auto_core" | "manual";
  readonly manualCenterXyM: readonly [number, number];
  readonly rMinM: number;
  readonly rMaxM: number;
  readonly mMax: number;
  readonly nR: number;
  readonly nPhi: number;
  readonly projection: TopologicalTangentProjection;
  readonly purityThreshold: number;
  readonly standingAsymmetryThreshold: number;
  readonly radialNodeNoiseRel: number;
  readonly phasorConvention: PhasorConvention;
  readonly showAnalyticBesselOverlay: boolean;
}

export interface MagneticTexturesDynamicsConfig {
  readonly savgolWindow: number;
  readonly savgolPolyOrder: number;
  readonly includeMassTerm: boolean;
  readonly calibratedForceScaleN: number | null;
  readonly hilbertAmplitudeFloorRel: number;
  readonly welchSegmentLength: number;
  readonly welchOverlapFraction: number;
  readonly floquetSectorM: number;
}

export interface MagneticTexturesSpatialOverlayConfig {
  readonly showCoreOrbit: boolean;
  readonly showDynamicMzZeroContour: boolean;
  readonly showReferenceRings: boolean;
  readonly showVelocityVectors: boolean;
  readonly showUncertainty: boolean;
  readonly maxTrailSamples: number;
  readonly enforceNanodisk1To1: boolean;
}

export interface MagneticTexturesReportConfig {
  readonly dialogOpen: boolean;
  readonly resultId: string | null;
  readonly outputFilename: string;
  readonly theme: PptxReportThemeV2;
  readonly overwrite: boolean;
  readonly includeSections: readonly PptxReportSectionIdV2[];
  readonly attachUiCapture: boolean;
  readonly exporting: boolean;
  readonly lastReceipt: TopologicalPptxExportReceiptV2 | null;
  readonly lastReceiptScopeKey: string | null;
  readonly exportError: string | null;
}

export interface MagneticTexturesModuleState {
  readonly ownerSourceId: string | null;
  readonly spatialSupport: TextureSupportWireV2 | null;
  readonly spatialResultId: string | null;
  readonly spatialResultRevision: string | null;
  readonly reportResults: readonly {readonly id:string; readonly operation:string; readonly complete:boolean;
    readonly resultCacheKey?:string | null; readonly datasetRevision?:string | null;
    readonly modeIds:readonly string[]; readonly populationWindow?:TexturePopulationWindow | null}[];
  readonly activeDomain: MagneticTexturesDomainId;
  readonly coreSubView: CoreSubViewId;
  readonly coreSeriesView: CoreDynamicsSeriesId;
  readonly modesRegimeTab: ModesRegimeTabId;
  readonly polarRepresentation: ModeScalarRepresentation;
  readonly antennaFilter: DrivenAntennaFilterId;
  readonly followMode: "follow_live" | "inspect_frame";
  readonly inspectedFrameIndex: number;
  readonly waveguideCursorIndex: number;
  readonly waveguideMapTimeS: number | null;
  readonly trackFilterQuery: string;
  readonly filterNr: number | null;
  readonly filterM: number | null;
  readonly filterNz: number | null;
  readonly selectedTrackIds: readonly string[];
  readonly focusedTrackId: string | null;
  readonly selectedModeId: string | null;
  readonly compareSecondaryModeId: string | null;
  readonly hasSavedFieldFrames: boolean;
  readonly sourceDatasetLabel: string;
  readonly invariants: TopologicalTextureInvariants;
  readonly tracks: readonly MagneticTextureTrackSeries[];
  readonly events: readonly TextureEventWireV2[];
  readonly eventLinkOverrides: Readonly<Record<string, string>>;
  readonly hasSavedTrackReview: boolean;
  readonly lattice: MagneticLatticeSnapshot;
  readonly waveguide: WaveguideScatteringSnapshot;
  readonly polarMap: PolarUnwrappedMap | null;
  readonly classifiedModes: readonly ClassifiedTopologicalMode[];
  readonly doublets: readonly TopologicalGyroscopicDoublet[];
  readonly spectroscopy: DrivenAndNonlinearSpectroscopySnapshot;
  readonly measurementResults: TextureMeasurementResults;
  readonly sweepRows: readonly MultiRunSweepComparisonRow[];
  readonly provenance: TextureExecutionProvenanceV2;
  readonly classifierConfig: MagneticTexturesClassifierConfig;
  readonly dynamicsConfig: MagneticTexturesDynamicsConfig;
  readonly overlayConfig: MagneticTexturesSpatialOverlayConfig;
  readonly reportConfig: MagneticTexturesReportConfig;
  readonly statusMessage: string | null;
}
