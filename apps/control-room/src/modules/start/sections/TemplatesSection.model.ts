import { templateVariant, type StudyTemplate } from "../model/templates";
import type { SolverKind } from "../model/types";

const featuredStudies: Readonly<Record<string, string>> = {
  "vortex-gyration": "Pulsed excitation in a Permalloy disc",
  "umag-sp4": "Field-driven switching in a Py strip",
  "spin-wave-dispersion": "Wave propagation through a YIG guide",
  "skyrmion-phase-diagram": "Stability under a field sweep",
  "umag-sp1": "Hysteresis in a Permalloy rectangle",
  "magnonic-crystal-bands": "Bloch modes in a periodic lattice",
  "domain-wall-motion": "Current-driven motion in a nanostrip",
  "broadband-fmr": "Field-stepped frequency response",
};

export function studyCaption(study: StudyTemplate) {
  return featuredStudies[study.id] ?? study.description;
}

const featuredIds = Object.keys(featuredStudies);
const rank = (study: StudyTemplate) => {
  const index = featuredIds.indexOf(study.id);
  return index < 0 ? featuredIds.length : index;
};

export function matchStudy(study: StudyTemplate, query: string) {
  return [
    study.id, study.name, ...study.supportedSolvers, study.description, study.reference, studyCaption(study),
    study.variants.FDM.note, study.variants.FEM.note,
    ...study.variants.FDM.model.map(({ label, value }) => `${label} ${value}`),
    ...study.variants.FEM.model.map(({ label, value }) => `${label} ${value}`),
  ].join(" ").toLowerCase().includes(query.trim().toLowerCase());
}

export function orderStudies(a: StudyTemplate, b: StudyTemplate, sort: string, solver?: SolverKind | null) {
  if (sort === "name") return a.name.localeCompare(b.name, "en-US");
  if (sort === "time") {
    return (
      templateVariant(a, solver ?? a.solver).estimate.gpuMinutes -
      templateVariant(b, solver ?? b.solver).estimate.gpuMinutes
    );
  }
  return rank(a) - rank(b);
}
