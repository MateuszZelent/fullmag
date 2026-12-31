import { describe, expect, it } from "vitest";

import type { AnalysisSource } from "../analysisContextTypes";
import { ANALYZE_MODULE_REGISTRY } from "../analyzeModuleRegistry";
import {
  ANALYZE_STARTER_TEMPLATES,
  findStarterTemplate,
  planTemplateInstantiation,
  type AnalyzeStarterTemplate,
} from "./analyzeTemplates";
import { createAnalyzeWorkspaceStore } from "./analyzeWorkspaceStore";

const SOURCE: AnalysisSource = {
  kind: "saved-run",
  id: "saved-run:sw-1",
  runId: "sw-1",
  folderPath: "/runs/sw-1",
  label: "Spin Wave Run",
  discretization: "fdm",
};

describe("ANALYZE_STARTER_TEMPLATES & planTemplateInstantiation (Stage 1C)", () => {
  it("exposes all 5 Spec 36 §3 starter templates with registered modules and valid non-cyclic plans", () => {
    expect(ANALYZE_STARTER_TEMPLATES.map((t) => t.templateId)).toEqual([
      "template.fmr-study",
      "template.spin-wave-study",
      "template.skyrmion-dynamics",
      "template.eigenmode-study",
      "template.hysteresis-study",
    ]);

    for (const template of ANALYZE_STARTER_TEMPLATES) {
      expect(findStarterTemplate(template.templateId)).toBe(template);
      const plan = planTemplateInstantiation({
        template,
        source: SOURCE,
        sourceRevision: "rev-10",
        isModuleRegistered: (id) => Boolean(ANALYZE_MODULE_REGISTRY.getDefinition(id)),
      });
      expect(plan.ok, `Template ${template.templateId} should plan cleanly`).toBe(true);
      if (plan.ok) {
        expect(plan.instances.length).toBe(template.steps.length);
        // Zero auto-compute & zero fabricated revisions for uncomputed parent outputs
        for (const inst of plan.instances) {
          expect(inst.status).toBe("draft");
          expect(inst.computeRevision).toBe(0);
          expect(inst.resultRevision).toBe(0);
          expect(inst.inputBindings.every((b) => b.kind !== "instance_output")).toBe(true);
        }
      }
    }
  });

  it("creates independent folder & instance copies on repeated instantiation", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(SOURCE, { revision: "rev-1" });
    const swTemplate = findStarterTemplate("template.spin-wave-study")!;

    const first = store.instantiateTemplate(swTemplate, {
      source: SOURCE,
      sourceRevision: "rev-1",
    });
    const second = store.instantiateTemplate(swTemplate, {
      source: SOURCE,
      sourceRevision: "rev-1",
    });

    expect(first.ok).toBe(true);
    expect(second.ok).toBe(true);
    if (first.ok && second.ok) {
      expect(first.folder.folderId).not.toBe(second.folder.folderId);
      const ids1 = new Set(first.instances.map((i) => i.instanceId));
      const ids2 = second.instances.map((i) => i.instanceId);
      expect(ids2.some((id) => ids1.has(id))).toBe(false);
      expect(store.get().folders).toHaveLength(2);
      expect(store.get().instances).toHaveLength(4);
    }
  });

  it("rolls back atomically on empty steps, missing parent step, cyclic template, or unregistered module", () => {
    const store = createAnalyzeWorkspaceStore();
    store.registerSource(SOURCE, { revision: "rev-1" });
    const baselineSnapshot = store.get();

    const invalidTemplates: readonly AnalyzeStarterTemplate[] = [
      {
        templateId: "bad.empty",
        title: "Empty",
        description: "",
        category: "Test",
        steps: [],
      },
      {
        templateId: "bad.missing-parent",
        title: "Missing Parent",
        description: "",
        category: "Test",
        steps: [
          {
            stepKey: "child",
            moduleId: "analysis.dispersion",
            label: "Dispersion",
            defaultViewKind: "dispersion",
            defaultViewLabel: "Dispersion",
            parentStepKey: "ghost",
          },
        ],
      },
      {
        templateId: "bad.cycle",
        title: "Cycle",
        description: "",
        category: "Test",
        steps: [
          {
            stepKey: "a",
            moduleId: "analysis.fft-spectrum",
            label: "A",
            defaultViewKind: "spectrum",
            defaultViewLabel: "A",
            parentStepKey: "b",
          },
          {
            stepKey: "b",
            moduleId: "analysis.dispersion",
            label: "B",
            defaultViewKind: "dispersion",
            defaultViewLabel: "B",
            parentStepKey: "a",
          },
        ],
      },
      {
        templateId: "bad.unregistered",
        title: "Unregistered",
        description: "",
        category: "Test",
        steps: [
          {
            stepKey: "x",
            moduleId: "analysis.nonexistent-module",
            label: "Missing Module",
            defaultViewKind: "primary",
            defaultViewLabel: "Primary",
          },
        ],
      },
    ];

    for (const bad of invalidTemplates) {
      const outcome = store.instantiateTemplate(bad, {
        source: SOURCE,
        sourceRevision: "rev-1",
        isModuleRegistered: (id) => Boolean(ANALYZE_MODULE_REGISTRY.getDefinition(id)),
      });
      expect(outcome.ok, `Template ${bad.templateId} must fail atomically`).toBe(false);
    }

    // Store state remained 100% untouched (zero partial folders or instances)
    expect(store.get().folders).toEqual(baselineSnapshot.folders);
    expect(store.get().instances).toEqual(baselineSnapshot.instances);
  });
});
