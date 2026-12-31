import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";

import { ScientificEquation } from "./ScientificEquation";

async function renderLatexText(latex: string, inline = false): Promise<{
  readonly text: string;
  readonly html: string;
}> {
  const dom = installSimulationPreparationTestDom();
  const container = dom.document.createElement("div");
  dom.document.body.appendChild(container);
  const root = createRoot(container as unknown as Element);
  try {
    await act(async () => {
      root.render(<ScientificEquation inline={inline} latex={latex} />);
    });
    return {
      text: container.textContent ?? "",
      html: container.innerHTML,
    };
  } finally {
    await act(async () => root.unmount());
    dom.restore();
  }
}

describe("ScientificEquation (MathML renderer — zero raw LaTeX leakage)", () => {
  it("renders \\boldsymbol{\\Sigma}, \\!, and \\begin{pmatrix} from Kalinikos-Slavin Matrix cleanly", async () => {
    const { text, html } = await renderLatexText(
      String.raw`\omega\,\mathbf{u} = \boldsymbol{\Sigma}\,\mathbf{H}_{2N}(\mathbf{k})\,\mathbf{u}, \qquad \boldsymbol{\Sigma} = \begin{pmatrix} 0 & +\mathrm{i}\mathbf{I}_N \\ -\mathrm{i}\mathbf{I}_N & 0 \end{pmatrix}`,
    );
    expect(text).toContain("Σ");
    expect(text).toContain("ω");
    expect(text).not.toContain("\\Sigma");
    expect(text).not.toContain("\\");
    expect(html.toLowerCase()).toContain("<mtable");
    expect(html.toLowerCase()).toContain("<mtr");
    expect(html.toLowerCase()).toContain("<mtd");
  });

  it("strips \\! negative thin spaces and renders \\hat{\\mathbf{k}}, \\cdot, \\Gamma, \\arcsin, \\sqrt cleanly", async () => {
    const ksDip = await renderLatexText(
      String.raw`\Delta H^{\mathrm{dip}}_{(a,n),(b,m)} = f_M P_{nm}\!\left[(\mathbf{e}_a\!\cdot\!\hat{\mathbf{k}})(\mathbf{e}_b\!\cdot\!\hat{\mathbf{k}}) - (\mathbf{e}_a\!\cdot\!\hat{\mathbf{z}})(\mathbf{e}_b\!\cdot\!\hat{\mathbf{z}})\right]`,
    );
    expect(ksDip.text).toContain("Δ");
    expect(ksDip.text).toContain("·");
    expect(ksDip.text).not.toContain("!");
    expect(ksDip.text).not.toContain("\\");
    expect(ksDip.html.toLowerCase()).toContain("<mover");

    const tms = await renderLatexText(
      String.raw`\Delta f(f) = \Delta f_0 + 2\alpha E_\nu f + \Gamma_{\mathrm{TMS}}\arcsin\!\sqrt{\frac{\sqrt{f_{\mathrm{eff}}^2 + (f_M/2)^2} - f_M/2}{\sqrt{f_{\mathrm{eff}}^2 + (f_M/2)^2} + f_M/2}}`,
    );
    expect(tms.text).toContain("Γ");
    expect(tms.text).toContain("ν");
    expect(tms.text).toContain("arcsin");
    expect(tms.text).not.toContain("!");
    expect(tms.text).not.toContain("\\");
    expect(tms.html.toLowerCase()).toContain("<msqrt");
    expect(tms.html.toLowerCase()).toContain("<mfrac");
  });

  it("renders SAF bilayer arrows, Kittel / Smit-Beljers, and Thiele dot/ddot equations cleanly", async () => {
    const saf = await renderLatexText(
      String.raw`\omega\,\mathbf{u} = \mathbf{J}_2\,\mathbf{H}_{4\times 4}\!\left(J_1, J_2, P_1, P_2, G_{12}\right)\mathbf{u} \;\longrightarrow\; \left(f_{\mathrm{ac}}(\mathbf{k}),\; f_{\mathrm{op}}(\mathbf{k})\right)`,
    );
    expect(saf.text).toContain("⟶");
    expect(saf.text).toContain("×");
    expect(saf.text).not.toContain("\\");
    expect(saf.text).not.toContain("!");

    const kittel = await renderLatexText(
      String.raw`f = \frac{\gamma}{2\pi M_s \sin\theta_0}\sqrt{E_{\theta\theta} E_{\phi\phi} - E_{\theta\phi}^2}`,
    );
    expect(kittel.text).toContain("γ");
    expect(kittel.text).toContain("π");
    expect(kittel.text).toContain("θ");
    expect(kittel.text).not.toContain("\\");

    const thiele = await renderLatexText(
      String.raw`M\ddot{\mathbf{X}} + \mathbf{G}\times\dot{\mathbf{X}} + D\dot{\mathbf{X}} + \kappa\mathbf{X} = 0`,
      true,
    );
    expect(thiele.text).toContain("κ");
    expect(thiele.text).toContain("×");
    expect(thiele.text).not.toContain("\\");
    expect(thiele.html.toLowerCase()).toContain("<mover");
  });
});
