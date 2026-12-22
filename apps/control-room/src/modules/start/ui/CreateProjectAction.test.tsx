// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { PROJECT_CREATE_UNAVAILABLE, buildTemplateProjectSource } from "../model/scriptProject";
import { STUDY_TEMPLATES } from "../model/templates";

import { CreateProjectAction } from "./CreateProjectAction";

const sp4Template = STUDY_TEMPLATES.find((template) => template.id === "umag-sp4")!;
const source = buildTemplateProjectSource(sp4Template);

const button = (html: string) => /<button[^>]*>Create project…<\/button>/.exec(html)?.[0] ?? "";

describe("CreateProjectAction", () => {
  it("is enabled with a creator and a script, and does not run anything on render", () => {
    const creator = vi.fn();
    const html = renderToStaticMarkup(<CreateProjectAction creator={creator} source={source} />);
    expect(button(html)).not.toContain(' disabled=""');
    expect(creator).not.toHaveBeenCalled();
    // The configuration dialog is closed until the click.
    expect(html).not.toContain("Configure project from script");
  });

  it("is disabled with the real reason when there is no creator", () => {
    const html = renderToStaticMarkup(<CreateProjectAction creator={null} source={source} />);
    expect(button(html)).toContain(' disabled=""');
    expect(button(html)).toContain(`title="${PROJECT_CREATE_UNAVAILABLE}"`);
  });

  it("is disabled without a script", () => {
    const html = renderToStaticMarkup(<CreateProjectAction creator={vi.fn()} source={null} />);
    expect(button(html)).toContain(' disabled=""');
  });

  describe("interactive template configuration dialog", () => {
    let container: HTMLDivElement;
    let root: Root;

    beforeEach(() => {
      container = document.createElement("div");
      document.body.appendChild(container);
      root = createRoot(container);
    });

    afterEach(async () => {
      await act(async () => root.unmount());
      container.remove();
      vi.restoreAllMocks();
    });

    function setInput(input: HTMLInputElement, value: string) {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }

    it("lets the user switch FDM/FEM and configure project name, results directory, and project folder", async () => {
      const creator = vi.fn().mockResolvedValue({
        kind: "created",
        projectName: "SP4 FEM Study",
        fidelity: { round_trip: "verified", scene_exported: true, notes: [] },
      });

      await act(async () => {
        root.render(
          <CreateProjectAction
            creator={creator}
            initialSolver="FDM"
            label="Use template"
            source={source}
            template={sp4Template}
          />,
        );
      });

      const trigger = container.querySelector("button")!;
      await act(async () => trigger.click());

      expect(document.body.textContent).toContain("Configure µMAG Standard Problem #4");
      expect(document.body.textContent).toContain("umag-sp4.py");

      // Switch discretization to FEM inside the dialog.
      const solverControl = document.body.querySelector('[aria-label="Template discretization"]')!;
      const femOption = [...solverControl.querySelectorAll("button")].find((el) => el.textContent?.includes("FEM"))!;
      await act(async () => femOption.click());
      expect(document.body.textContent).toContain("umag-sp4-fem.py");

      // Edit project name, results directory, and project folder.
      const nameInput = document.getElementById("fm-template-config-name") as HTMLInputElement;
      const outputInput = document.getElementById("fm-template-config-output") as HTMLInputElement;
      const folderInput = document.getElementById("fm-template-config-folder") as HTMLInputElement;
      await act(async () => {
        setInput(nameInput, "SP4 FEM Study");
        setInput(outputInput, "/tmp/fullmag-runs");
        setInput(folderInput, "sp4_fem_custom");
      });

      expect(document.body.textContent).toContain("/tmp/fullmag-runs/sp4_fem_custom/results.zarr");

      const submit = [...document.body.querySelectorAll("button")].find(
        (el) => el.textContent === "Run script and create project",
      )!;
      expect(submit.disabled).toBe(false);
      await act(async () => submit.click());

      expect(creator).toHaveBeenCalledTimes(1);
      const [submittedSource, submittedOptions] = creator.mock.calls[0]!;
      expect(submittedSource.fileName).toBe("umag-sp4-fem.py");
      expect(submittedSource.text).toContain('study.engine("fem")');
      expect(submittedOptions).toMatchObject({
        projectName: "SP4 FEM Study",
        requestedDevice: "auto",
        requestedPrecision: "double",
        outputStorage: {
          output_dir: "/tmp/fullmag-runs/sp4_fem_custom/results.zarr",
          temp_dir: "/tmp/fullmag-runs/.fullmag-tmp",
          data_format: "zarr",
        },
      });
    });
  });
});
