/* Resolve the same CSS color tokens used by scientific figures into canvas
 * colors once per active theme. Canvas does not resolve CSS custom properties. */
(() => {
  "use strict";

  let cachedKey = "";
  let cachedPalette;

  window.fullmagFigurePalette = () => {
    const root = document.documentElement;
    const scheme = root.dataset.theme ||
      (window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
    const embedded = root.hasAttribute("data-fullmag-embedded");
    const key = scheme + ":" + embedded;
    if (key === cachedKey && cachedPalette) return cachedPalette;

    // A real element resolves light-dark(), color-mix(), and nested variables
    // using the active page color-scheme before Canvas receives the CSS colors.
    const probe = document.createElement("span");
    probe.style.cssText = "position:absolute;visibility:hidden;pointer-events:none";
    document.body.appendChild(probe);
    const color = (token) => {
      probe.style.color = "var(--fm-plot-" + token + ")";
      return getComputedStyle(probe).color;
    };

    const palette = {
      dark: scheme === "dark",
      bg: color("bg"),
      waveNeutral: color("wave-neutral"),
      panelBg: color("panel"),
      cardBg: color("card"),
      border: color("border"),
      grid: color("grid"),
      text: color("text"),
      textSec: color("secondary"),
      muted: color("muted"),
      mauve: color("violet"),
      teal: color("teal"),
      sky: color("sky"),
      peach: color("warm"),
      red: color("red"),
      blue: color("blue"),
      green: color("green"),
      halo: color("halo"),
      holeFill: color("hole"),
      holeStroke: color("hole-stroke"),
      femEigDark: color("violet-muted"),
      warmSoft: color("warm-soft"),
      redSoft: color("red-soft"),
      tealSoft: color("teal-soft"),
      blueSoft: color("blue-soft"),
      mutedSoft: color("muted-soft"),
      font: embedded ? "system-ui, -apple-system, 'Segoe UI', sans-serif" :
        getComputedStyle(root).fontFamily,
      mono: "ui-monospace, 'SFMono-Regular', Consolas, monospace",
      serif: "Georgia, 'Times New Roman', serif",
    };
    probe.remove();
    // The series names preserve the semantic color mapping across all tabs.
    palette.fdm = palette.blue;
    palette.femTd = palette.teal;
    palette.femEig = palette.mauve;
    palette.kittel = palette.peach;
    palette.accent = palette.blue;
    palette.pos = palette.green;
    palette.neg = palette.red;
    cachedKey = key;
    cachedPalette = Object.freeze(palette);
    return cachedPalette;
  };
})();
