/**
 * @deprecated Superseded by `@/modules/analysis-postprocess/public`.
 * Re-exports legacy default module identity plus forwarded postprocess metadata
 * constants with zero circular dependency.
 */
export {
  default,
  DEPRECATED_TIME_DOMAIN_MODULE_ID,
  POSTPROCESS_MODULE_ID,
  POSTPROCESS_MODULE_LABEL,
  POSTPROCESS_MODULE_METADATA,
  POSTPROCESS_OPERATIONS,
  POSTPROCESS_RIGHT_TOOL_IDS,
  POSTPROCESS_SPATIAL_CAPABILITIES,
  REPLACEMENT_POSTPROCESS_MODULE_ID,
  type DeprecatedTimeDomainAnalysisModule,
} from "./timeDomainAnalysisModule";
