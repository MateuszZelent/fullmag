import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { AboutInspector } from "../inspector/AboutInspector";
import { FULLMAG_BIBTEX, FULLMAG_CITATION } from "../model/aboutFullmag";

import { AboutSection } from "./AboutSection";

describe("FullMag attribution in About", () => {
  it("links the original software and its terms from both About views", () => {
    const section = renderToStaticMarkup(
      <AboutSection compute={null} index={{ kind: "unavailable" }} />,
    );
    const inspector = renderToStaticMarkup(<AboutInspector compute={null} />);
    const doi = "10.5281/zenodo.24697660";
    for (const html of [section, inspector]) {
      expect(html).toContain(`href="https://doi.org/${doi}"`);
      expect(html).toContain('href="https://github.com/MateuszZelent/fullmag/blob/master/NOTICE"');
    }
    expect(section).toContain('href="https://github.com/MateuszZelent/fullmag/blob/master/LICENSE"');
    expect(section).toContain("Gołębiewski");
    expect(section).toContain("section 7(b) and (c)");
    expect(FULLMAG_CITATION).toContain(`https://doi.org/${doi}`);
    expect(FULLMAG_BIBTEX).toContain(`{${doi}}`);
  });
});
