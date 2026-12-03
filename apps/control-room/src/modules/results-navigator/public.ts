/**
 * @deprecated Legacy `results-navigator` browser UI is superseded by
 * `@/modules/analysis-runs` (`id: "analysis.runs"` in `ANALYZE_MODULE_REGISTRY`).
 *
 * This public barrel retains only the minimal backward-compatible helper and
 * type re-exports still consumed by legacy inspector specs and tests.
 */
export const RESULTS_NAVIGATOR_SUPERSEDED_BY = "analysis.runs" as const;

export {
  formatFieldSweepSampleLabel,
  navigatorBranchesFromResource,
  navigatorFieldSweepFromResource,
  navigatorFmrFromResource,
  navigatorResponseFromResource,
  navigatorSpectrumFromResource,
} from "./resultsNavigatorTypes";

export {
  buildModalNodeId,
  buildResponsePointNodeId,
  inspectorSelectionKindForResultsNodeKind,
  kernelSelectionForResultsNavigatorNode,
  modalSelectionRef,
  responseSelectionRef,
  resultsSelectionRefEquals,
  toKernelFrequencyDomainNodeSelectionRef,
  toKernelFrequencyDomainSelectionRef,
} from "./resultsNavigatorSelection";

export type {
  ModalSelectionRef,
  ResponseSelectionRef,
  ResultsSelectionRef,
} from "./resultsNavigatorSelection";

export type * from "./resultsNavigatorTypes";
