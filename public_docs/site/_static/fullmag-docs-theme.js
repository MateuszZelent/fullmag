(() => {
  // Control Room owns the theme of embedded documentation via fullmag-embed.js.
  if (window.parent !== window) return;

  const root = document.documentElement;
  function applyTheme(scheme) {
    root.dataset.theme = scheme;
    root.style.colorScheme = scheme;

    if (typeof window.updatePygmentsTheme === "function") {
      window.updatePygmentsTheme(scheme);
    }

    const button = document.querySelector("[data-fullmag-theme-toggle]");
    if (button) {
      const target = scheme === "dark" ? "light" : "dark";
      const label = "Switch to " + target + " theme";
      button.setAttribute("aria-label", label);
      button.title = label;
      button.querySelectorAll("[data-theme-icon]").forEach((icon) => {
        icon.toggleAttribute("hidden", icon.dataset.themeIcon !== target);
      });
      button.hidden = false;
    }
  }

  // This executes in the head, before the theme stylesheets.
  const theme = FullMagThemePreference.connect("theme", applyTheme);
  window.toggleMode = () => theme.toggle();

  // The head script runs before the Pygments link and theme button exist.
  document.addEventListener(
    "DOMContentLoaded",
    () => applyTheme(theme.scheme),
    {
      once: true,
    },
  );
})();
