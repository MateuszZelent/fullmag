import { readFileSync } from "node:fs";

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { FullmagMark } from "./FullmagLogo";
import { FullmagLogoVector } from "./FullmagLogoVector";

const componentSource = readFileSync(
  new URL("./FullmagLogoVector.tsx", import.meta.url),
  "utf8",
);
const assetSource = readFileSync(
  new URL("../../../public/brand/fullmag-logo-vector.svg", import.meta.url),
  "utf8",
);

describe("FullmagLogoVector", () => {
  it("keeps the TSX wrapper lightweight and serves traced paths as a static asset", () => {
    const html = renderToStaticMarkup(
      <FullmagLogoVector aria-label="Fullmag logo" className="fm-test-logo" />,
    );

    expect(componentSource.length).toBeLessThan(4_096);
    expect(componentSource).toContain("/brand/fullmag-logo-vector.svg");
    expect(componentSource).not.toContain("<path d=");
    expect(html).toContain('href="/brand/fullmag-logo-vector.svg"');
    expect(html).toContain('class="fm-test-logo"');
  });

  it("keeps the static SVG valid outside React", () => {
    expect(assetSource).toContain("<svg ");
    expect(assetSource).toContain("</svg>");
    expect(assetSource).toContain("<path d=");
    expect(assetSource).not.toContain("{...props}");
  });

  it("supports dedicated Light Quartz, App Icon, and 20px compact mark variants", () => {
    const lightMark = renderToStaticMarkup(
      <FullmagLogoVector theme="light" variant="mark" />,
    );
    const darkIcon = renderToStaticMarkup(
      <FullmagLogoVector theme="dark" variant="icon" />,
    );
    const lightCompact = renderToStaticMarkup(
      <FullmagLogoVector theme="light" variant="compact" />,
    );

    expect(lightMark).toContain('href="/brand/fullmag-logo-mark-light.svg"');
    expect(darkIcon).toContain('href="/brand/fullmag-logo-dark.svg"');
    expect(lightCompact).toContain('href="/brand/fullmag-mark-compact-light.svg"');
    expect(lightCompact).toContain('viewBox="0 0 64 40"');
  });

  it("renders FullmagMark with a static trigger and native light-dismissable showcase dialog", () => {
    const html = renderToStaticMarkup(<FullmagMark size={24} className="fm-header__logo" />);

    expect(html).toContain('class="fm-brand-mark fm-header__logo"');
    expect(html).toContain('aria-label="Open Fullmag 3D vector logo preview"');
    expect(html).toContain("<dialog");
    expect(html).toContain('closedby="any"');
    expect(html).toContain("FullMag — Hybrid FDM &amp; Delaunay FEM Vector Identity");
  });
});
