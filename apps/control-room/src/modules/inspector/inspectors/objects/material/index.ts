export {
  MaterialLibraryPickerDialog,
  type MaterialLibraryPickerDialogProps,
} from "./MaterialLibraryPickerDialog";
export {
  computePendingPhysicsActivations,
  type MaterialPhysicsSyncParams,
  type MaterialPhysicsSyncResult,
  type PendingPhysicsActivation,
  type PhysicsActivationError,
  syncMaterialPhysicsAutoActivation,
} from "./materialPhysicsAutoActivation";
export {
  buildBaselineMaterialDraft,
  buildCanonicalElasticityModuleIR,
  buildCanonicalMagnetoelasticModuleIR,
  buildCanonicalPiezoelectricModuleIR,
  buildConstitutiveMergePatch,
  buildUniaxialInteractionPayload,
  type BuiltInReferenceMaterial,
  classifyUniaxialAnisotropyRegime,
  computeAnisotropyFieldTesla,
  computeExchangeLengthMeters,
  formatAnisotropyFieldReadout,
  orthogonalizeAxisGramSchmidt,
  REFERENCE_MATERIALS_CATALOG,
  resolveMaterialPropertiesFromDraft,
  type UnifiedObjectMaterialDraft,
  validateBornCubicStability,
  validateDraftFiniteStrainCompatibility,
  validateDraftPiezoelectricModule,
} from "./materialShared";
export {
  buildMaterialHeaderFacts,
  buildSessionMaterialOptions,
  isMaterialClassCompatibleWithObjectRole,
} from "./ObjectMaterialHeaderFacts";
export { ObjectMaterialInspectorPanel } from "./ObjectMaterialSpec";
