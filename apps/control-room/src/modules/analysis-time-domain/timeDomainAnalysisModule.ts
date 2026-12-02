/**
 * @deprecated Superseded by `modules/analysis-postprocess` (`id: "analysis.postprocess"`,
 * Spec §4.1 Call B superseding ADR 0054). Kept as a zero-circular-import compatibility
 * wrapper forwarding metadata/constants so legacy callers of `analysis.time-domain`
 * continue to resolve cleanly.
 */
import type { AnalysisFeatureModule } from "@/kernel/analysis-modules/analysisModuleContract";
import {
  LEGACY_TIME_DOMAIN_MODULE_ID,
  POSTPROCESS_MODULE_ID,
  POSTPROCESS_MODULE_LABEL,
  POSTPROCESS_MODULE_METADATA,
  POSTPROCESS_OPERATIONS,
  POSTPROCESS_RIGHT_TOOL_IDS,
  POSTPROCESS_SPATIAL_CAPABILITIES,
} from "@/shared/domain/analysis/postprocessMetadata";

export const DEPRECATED_TIME_DOMAIN_MODULE_ID = LEGACY_TIME_DOMAIN_MODULE_ID;
export const REPLACEMENT_POSTPROCESS_MODULE_ID = POSTPROCESS_MODULE_ID;
export {
  POSTPROCESS_MODULE_ID,
  POSTPROCESS_MODULE_LABEL,
  POSTPROCESS_MODULE_METADATA,
  POSTPROCESS_OPERATIONS,
  POSTPROCESS_RIGHT_TOOL_IDS,
  POSTPROCESS_SPATIAL_CAPABILITIES,
};

export interface DeprecatedTimeDomainAnalysisModule extends AnalysisFeatureModule {
  readonly id: typeof LEGACY_TIME_DOMAIN_MODULE_ID;
  readonly deprecated: true;
  readonly supersededBy: typeof POSTPROCESS_MODULE_ID;
  readonly replacementMetadata: typeof POSTPROCESS_MODULE_METADATA;
}

const timeDomainAnalysisModule: DeprecatedTimeDomainAnalysisModule = {
  id: LEGACY_TIME_DOMAIN_MODULE_ID,
  deprecated: true,
  supersededBy: POSTPROCESS_MODULE_ID,
  replacementMetadata: POSTPROCESS_MODULE_METADATA,
};

export default timeDomainAnalysisModule;
