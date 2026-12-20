(() => {
  // Control Room owns the theme of embedded documentation via fullmag-embed.js.
  const root = document.documentElement;
  if (window.parent !== window) {
    root.dataset.fullmagEmbedded = "";
    return;
  }
  function applyTheme(scheme, preference) {
    if (preference) {
      document.querySelector('meta[name="color-scheme"]').content =
        preference === "system" ? "light dark" : preference;
    }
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
    () => {
      applyTheme(theme.scheme);
      const backToTop = document.getElementById("scroll-to-top");
      if (backToTop) {
        backToTop.classList.toggle(
          "hidden",
          root.scrollTop <= root.clientHeight,
        );
      }
      const button = document.querySelector("[data-fullmag-theme-toggle]");
      if (button && !button.hasAttribute("onclick")) {
        button.addEventListener("click", () => theme.toggle());
      }
    },
    {
      once: true,
    },
  );
})();
