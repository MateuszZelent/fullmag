// Standalone SVG and PNG plots keep their palette when opened outside Control Room.
export const texturePlotColors = {
  publication_light: {
    bg: "#ffffff",
    fg: "#19212b",
    grid: "#dce2e9",
    colors: ["#1764aa", "#b54a16", "#16805c", "#7938a5", "#946300"],
  },
  presentation_dark: {
    bg: "#171b24",
    fg: "#f3f5fa",
    grid: "#384253",
    colors: ["#75bbff", "#ffad73", "#70d9aa", "#e3a8ff", "#ffe082"],
  },
} as const;
