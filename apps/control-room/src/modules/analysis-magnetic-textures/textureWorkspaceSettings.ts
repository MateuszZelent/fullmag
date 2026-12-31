import type { AnalysisSource, SavedAnalysisRecord } from "@/kernel/analysis";
import type { MagneticTexturesModuleState } from "./magneticTexturesTypes";

const ID = "magnetic-textures-workspace-settings-v1";
const SCHEMA = "analysis.magnetic-textures.workspace-settings.v1";
type State = MagneticTexturesModuleState;

export function textureWorkspaceSettings(s: State) {
  const {outputFilename, theme, overwrite, includeSections, attachUiCapture} = s.reportConfig;
  return {activeDomain:s.activeDomain, coreSubView:s.coreSubView, coreSeriesView:s.coreSeriesView,
    modesRegimeTab:s.modesRegimeTab, polarRepresentation:s.polarRepresentation, antennaFilter:s.antennaFilter,
    trackFilterQuery:s.trackFilterQuery, filterNr:s.filterNr, filterM:s.filterM, filterNz:s.filterNz,
    waveguideProtocol:s.waveguide.activeProtocol, classifierConfig:s.classifierConfig,
    dynamicsConfig:s.dynamicsConfig, overlayConfig:s.overlayConfig,
    reportConfig:{outputFilename, theme, overwrite, includeSections, attachUiCapture}};
}

export function textureWorkspaceSettingsRecord(_source: AnalysisSource, s: State): SavedAnalysisRecord {
  const values = [s.reportConfig.outputFilename, s.trackFilterQuery];
  if (values.some(v=>v.length > 256 || /[\\/]/.test(v) || /(?:token|password|secret|credential)\s*[:=]/i.test(v))) {
    throw new Error("Workspace settings contain a path or sensitive value and cannot be saved in the study.");
  }
  return {recordId:ID, sourceId:"magnetic-textures-scene", moduleId:"analysis.magnetic-textures", kind:"postprocess-recipe",
    label:"Magnetic Textures workspace settings", schemaVersion:SCHEMA,
    payload:{settings:textureWorkspaceSettings(s)}, updatedAtIso:new Date().toISOString()};
}

function object(v: unknown): v is Record<string, unknown> {
  return Boolean(v && typeof v === "object" && !Array.isArray(v));
}

/** Read only known settings. Runtime results, IDs and export receipts are never restored. */
export function readTextureWorkspaceSettings(records: readonly SavedAnalysisRecord[], s: State): Partial<State> | null {
  const record = records.find(r => r.recordId === ID && r.moduleId === "analysis.magnetic-textures" &&
    r.kind === "postprocess-recipe" && r.schemaVersion === SCHEMA);
  const v = record?.payload.settings;
  if (!object(v)) return null;
  const oneOf = (value: unknown, choices: readonly string[]) => typeof value === "string" && choices.includes(value);
  const finite = (n: unknown) => typeof n === "number" && Number.isFinite(n);
  const numericFilter = (n: unknown) => n === null || (typeof n === "number" && Number.isSafeInteger(n));
  const c = v.classifierConfig, d = v.dynamicsConfig, o = v.overlayConfig, r = v.reportConfig;
  if (!object(c) || !object(d) || !object(o) || !object(r) ||
      !oneOf(v.activeDomain, ["core","lattice","waveguide","modes","report"]) ||
      !oneOf(v.coreSubView, ["overview","topology","tracking","morphology","dynamics"]) ||
      !oneOf(v.coreSeriesView, ["position","trajectory","velocity","charge","radius","energy"]) ||
      !oneOf(v.modesRegimeTab, ["eigensolve","driven","nonlinear"]) ||
      !oneOf(v.polarRepresentation, ["amplitude","phase","phasor","chirality"]) ||
      !oneOf(v.antennaFilter, ["all","h_plus","h_minus","h_z","h_x","h_y"]) ||
      !(v.waveguideProtocol === null || oneOf(v.waveguideProtocol, ["W0","W1","W2","W3","W4","W5"])) ||
      typeof v.trackFilterQuery !== "string" || !numericFilter(v.filterNr) || !numericFilter(v.filterM) || !numericFilter(v.filterNz)) return null;
  if (!oneOf(c.centerMode, ["auto_core","manual"]) || !oneOf(c.projection, ["tangent_psi","mz"]) ||
      !oneOf(c.phasorConvention, ["exp_plus_i_omega_t","exp_minus_i_omega_t"]) ||
      !Array.isArray(c.manualCenterXyM) || c.manualCenterXyM.length !== 2 || !c.manualCenterXyM.every(finite) ||
      !["rMinM","rMaxM","mMax","nR","nPhi","purityThreshold","standingAsymmetryThreshold","radialNodeNoiseRel"].every(k => finite(c[k])) ||
      typeof c.showAnalyticBesselOverlay !== "boolean" ||
      !["savgolWindow","savgolPolyOrder","hilbertAmplitudeFloorRel","welchSegmentLength","welchOverlapFraction","floquetSectorM"].every(k => finite(d[k])) ||
      typeof d.includeMassTerm !== "boolean" || !(d.calibratedForceScaleN === null || finite(d.calibratedForceScaleN)) ||
      !["showCoreOrbit","showDynamicMzZeroContour","showReferenceRings","showVelocityVectors","showUncertainty","enforceNanodisk1To1"].every(k => typeof o[k] === "boolean") ||
      !finite(o.maxTrailSamples) || typeof r.outputFilename !== "string" ||
      !oneOf(r.theme, ["publication_light","presentation_dark"]) || typeof r.overwrite !== "boolean" ||
      typeof r.attachUiCapture !== "boolean" || !Array.isArray(r.includeSections) ||
      !r.includeSections.every(x => typeof x === "string" && (s.reportConfig.includeSections as readonly string[]).includes(x))) return null;
  // Copy only fields known to the current version, including nested settings.
  const pick = <T extends object>(template: T, value: Record<string, unknown>): T =>
    Object.fromEntries(Object.keys(template).map(k => [k, value[k]])) as T;
  const report = {outputFilename:s.reportConfig.outputFilename, theme:s.reportConfig.theme,
    overwrite:s.reportConfig.overwrite, includeSections:s.reportConfig.includeSections, attachUiCapture:s.reportConfig.attachUiCapture};
  return {activeDomain:v.activeDomain as State["activeDomain"], coreSubView:v.coreSubView as State["coreSubView"],
    coreSeriesView:v.coreSeriesView as State["coreSeriesView"], modesRegimeTab:v.modesRegimeTab as State["modesRegimeTab"],
    polarRepresentation:v.polarRepresentation as State["polarRepresentation"], antennaFilter:v.antennaFilter as State["antennaFilter"],
    trackFilterQuery:v.trackFilterQuery, filterNr:v.filterNr as number | null, filterM:v.filterM as number | null,
    filterNz:v.filterNz as number | null, classifierConfig:pick(s.classifierConfig, c), dynamicsConfig:pick(s.dynamicsConfig, d),
    overlayConfig:pick(s.overlayConfig, o), reportConfig:{...s.reportConfig, ...pick(report, r)},
    waveguide:{...s.waveguide, activeProtocol:v.waveguideProtocol as State["waveguide"]["activeProtocol"]}};
}
