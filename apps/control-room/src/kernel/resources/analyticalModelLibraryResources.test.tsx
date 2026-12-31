import { act, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { installSimulationPreparationTestDom } from "../layout/simulationPreparationTestDom.test-support";
import {
  ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
  useAnalyticalModelExecution,
  useAnalyticalModelLibraryMutations,
  useAnalyticalModelLibraryResource,
} from "./analyticalModelLibraryResources";

const mocks = vi.hoisted(() => {
  const list = vi.fn();
  const create = vi.fn();
  const update = vi.fn();
  const remove = vi.fn();
  const evaluate = vi.fn();
  const fit = vi.fn();
  const validate = vi.fn();
  const invalidate = vi.fn();
  return {
    list,
    create,
    update,
    remove,
    evaluate,
    fit,
    validate,
    invalidate,
    api: {
      workspace: {
        analyticalModels: { list, create, update, remove },
      },
      analysis: {
        analyticalModels: { evaluate, fit, validate },
      },
    },
    resources: { invalidate },
    refetch: vi.fn(),
    options: null as Record<string, unknown> | null,
    data: null as {
      revision: number;
      implementation_version: string;
      models: unknown[];
      user_models: unknown[];
    } | null,
  };
});

vi.mock("../KernelContext", () => ({
  useKernel: () => ({ api: mocks.api, resources: mocks.resources }),
}));

vi.mock("./useResource", () => ({
  useResource: (options: Record<string, unknown>) => {
    mocks.options = options;
    return {
      data: mocks.data,
      status: mocks.data ? "ready" : "loading",
      error: null,
      refetch: mocks.refetch,
      revision: mocks.data?.revision ?? null,
    };
  },
}));

beforeEach(() => {
  mocks.data = null;
  mocks.options = null;
  mocks.list.mockReset();
  mocks.create.mockReset();
  mocks.update.mockReset();
  mocks.remove.mockReset();
  mocks.evaluate.mockReset();
  mocks.fit.mockReset();
  mocks.validate.mockReset();
  mocks.invalidate.mockReset();
  mocks.refetch.mockReset();
});

let latestMutations: ReturnType<typeof useAnalyticalModelLibraryMutations> | null =
  null;
let latestExecution: ReturnType<typeof useAnalyticalModelExecution> | null =
  null;

function Probe({ enabled }: { readonly enabled: boolean }) {
  useAnalyticalModelLibraryResource({ enabled });
  const mutations = useAnalyticalModelLibraryMutations();
  const execution = useAnalyticalModelExecution();
  useEffect(() => {
    latestMutations = mutations;
    latestExecution = execution;
  }, [execution, mutations]);
  return null;
}

async function mount(enabled = true) {
  const dom = installSimulationPreparationTestDom();
  const container = dom.document.createElement("div");
  dom.document.body.appendChild(container);
  const root = createRoot(container as unknown as Element);
  const render = async (value: boolean) => {
    await act(async () => root.render(<Probe enabled={value} />));
  };
  await render(enabled);
  return {
    render,
    dispose: async () => {
      await act(async () => root.unmount());
      dom.restore();
    },
  };
}

describe("analyticalModelLibraryResources", () => {
  it("loads the Analytical Model Library catalog without requiring a live session", async () => {
    const mounted = await mount();
    try {
      expect(ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY).toBe(
        "/v2/workspace/analytical-models",
      );
      expect(mocks.options).toMatchObject({
        enabled: true,
        resourceKey: ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
      });
      const signal = new AbortController().signal;
      await (
        mocks.options!.load as (ctx: { signal: AbortSignal }) => Promise<unknown>
      )({ signal });
      expect(mocks.list).toHaveBeenCalledWith({ signal });
      expect(mocks.refetch).not.toHaveBeenCalled();
    } finally {
      await mounted.dispose();
    }
  });

  it("refreshes a cached catalog on reopen and invalidates on My Models CRUD", async () => {
    mocks.data = {
      revision: 3,
      implementation_version: "fullmag-analytical-models/0.1.0",
      models: [],
      user_models: [],
    };
    mocks.create.mockResolvedValue({
      catalog_revision: 4,
      revision: 1,
      id: "user:yig-kittel",
      name: "YIG Kittel",
    });
    mocks.update.mockResolvedValue({
      catalog_revision: 5,
      revision: 2,
      id: "user:yig-kittel",
      name: "YIG Kittel v2",
    });
    mocks.remove.mockResolvedValue({ revision: 6 });

    const mounted = await mount(false);
    try {
      expect(mocks.refetch).not.toHaveBeenCalled();
      await mounted.render(true);
      expect(mocks.refetch).toHaveBeenCalledTimes(1);

      const created = await latestMutations!.create({
        id: "user:yig-kittel",
        name: "YIG Kittel",
        model_id: "fmr.kittel",
        model_version: "1.0.0",
        formulation_id: "uniform_saturated",
        enabled_effects: ["demagnetization_shape"],
        parameters_si: { Ms: 140000 },
        tags: ["FMR"],
      });
      expect(created.id).toBe("user:yig-kittel");
      expect(mocks.invalidate).toHaveBeenCalledWith(
        ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
        4,
      );

      await latestMutations!.update("user:yig-kittel", {
        base_revision: 1,
        name: "YIG Kittel v2",
        model_id: "fmr.kittel",
        model_version: "1.0.0",
        formulation_id: "uniform_saturated",
        enabled_effects: ["demagnetization_shape"],
        parameters_si: { Ms: 140000 },
        tags: ["FMR"],
      });
      expect(mocks.invalidate).toHaveBeenCalledWith(
        ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
        5,
      );

      const rev = await latestMutations!.remove("user:yig-kittel", {
        base_revision: 2,
      });
      expect(rev).toBe(6);
      expect(mocks.invalidate).toHaveBeenCalledWith(
        ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
        6,
      );
    } finally {
      await mounted.dispose();
    }
  });

  it("delegates stateless evaluate, fit, and validate calls for Kittel and Kalinikos-Slavin with Carbon #2 identities", async () => {
    mocks.evaluate.mockResolvedValue({ quantity: "f_of_k" });
    mocks.fit.mockResolvedValue({ converged: true, branch_id: "primary" });
    mocks.validate.mockResolvedValue({ rmse_si: 0.0, within_tolerance: true });

    const mounted = await mount();
    try {
      const controller = new AbortController();
      await latestExecution!.evaluate(
        "dispersion.kalinikos_slavin",
        {
          formulation_id: "diagonal_unpinned",
          enabled_effects: ["dipole_exchange"],
          parameters_si: { Ms: 800000, Aex: 13e-12, B_ext: 0.1, thickness_m: 50e-9 },
          quantity: "f_of_k",
          sampling: { axis_x: { min: 0, max: 10e6, samples: 11 } },
        },
        controller.signal,
      );
      expect(mocks.evaluate).toHaveBeenCalledWith(
        "dispersion.kalinikos_slavin",
        expect.objectContaining({ quantity: "f_of_k" }),
        { signal: controller.signal },
      );

      await latestExecution!.fit("fmr.kittel", {
        formulation_id: "uniform_saturated",
        enabled_effects: ["demagnetization_shape"],
        quantity: "f_of_H",
        parameters: { Ms: { mode: "fit", initial_si: 140000 } },
        x_si: [0.05, 0.1],
        y_si: [2.8e9, 4.9e9],
        branch_id: "kittel_f0",
        sample_ids: ["s0", "s1"],
      });
      expect(mocks.fit).toHaveBeenCalledWith(
        "fmr.kittel",
        expect.objectContaining({
          quantity: "f_of_H",
          branch_id: "kittel_f0",
          sample_ids: ["s0", "s1"],
        }),
        { signal: undefined },
      );

      await latestExecution!.validate("fmr.kittel", {
        formulation_id: "uniform_saturated",
        enabled_effects: ["demagnetization_shape"],
        parameters_si: { Ms: 140000 },
        quantity: "f_of_H",
        x_si: [0.1],
        y_si: [4.9e9],
        sample_ids: ["s0"],
      });
      expect(mocks.validate).toHaveBeenCalledWith(
        "fmr.kittel",
        expect.objectContaining({ quantity: "f_of_H", sample_ids: ["s0"] }),
        { signal: undefined },
      );
    } finally {
      await mounted.dispose();
    }
  });
});
