const themeToggle = document.querySelector(".theme-toggle");
let currentColorScheme;
function syncColorScheme() {
  currentColorScheme = siteTheme.scheme;
  const target = currentColorScheme === "dark" ? "light" : "dark";
  themeToggle.querySelector(".sr-only").textContent =
    "Switch to " + target + " theme";
  themeToggle.title = "Switch to " + target + " theme";
  themeToggle.querySelectorAll("[data-theme-icon]").forEach((icon) => {
    icon.toggleAttribute("hidden", icon.dataset.themeIcon !== target);
  });
}
themeToggle.addEventListener("click", () => siteTheme.toggle());
document.addEventListener("fullmag-themechange", syncColorScheme);
syncColorScheme();
themeToggle.hidden = false;

for (const button of document.querySelectorAll("[data-copy]")) {
  const original = button.textContent;
  let reset;
  button.addEventListener("click", async () => {
    const source = document.getElementById(button.dataset.copy);
    clearTimeout(reset);
    try {
      await navigator.clipboard.writeText(source.textContent);
      button.textContent = "Copied!";
    } catch {
      const details = source.closest("details");
      if (details) details.open = true;
      const selection = window.getSelection();
      if (selection) {
        const range = document.createRange();
        range.selectNodeContents(source);
        selection.removeAllRanges();
        selection.addRange(range);
      }
      button.textContent = "Text selected";
    }
    reset = setTimeout(() => {
      button.textContent = original;
    }, 1800);
  });
}
