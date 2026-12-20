const schemeMeta = document.querySelector('meta[name="color-scheme"]');
const systemScheme = window.matchMedia("(prefers-color-scheme: dark)");
const themeToggle = document.querySelector(".theme-toggle");
const themeStorageKey = "fullmag-color-scheme";
let currentColorScheme;
function syncColorScheme() {
  const scheme = schemeMeta.content;
  currentColorScheme =
    scheme === "light dark"
      ? systemScheme.matches
        ? "dark"
        : "light"
      : scheme;
  const target = currentColorScheme === "dark" ? "light" : "dark";
  themeToggle.querySelector(".sr-only").textContent =
    "Switch to " + target + " theme";
  themeToggle.title = "Switch to " + target + " theme";
  themeToggle.querySelectorAll("[data-theme-icon]").forEach((icon) => {
    icon.toggleAttribute("hidden", icon.dataset.themeIcon !== target);
  });
  document.dispatchEvent(new Event("fullmag-themechange"));
}
themeToggle.addEventListener("click", () => {
  const target = currentColorScheme === "dark" ? "light" : "dark";
  const system = systemScheme.matches ? "dark" : "light";
  const preference = target === system ? null : target;
  schemeMeta.content = preference ?? "light dark";
  try {
    if (preference) localStorage.setItem(themeStorageKey, preference);
    else localStorage.removeItem(themeStorageKey);
  } catch {
    // The change still applies to this page.
  }
  syncColorScheme();
});
systemScheme.addEventListener("change", syncColorScheme);
window.addEventListener("storage", (event) => {
  if (event.key !== themeStorageKey && event.key !== null) return;
  schemeMeta.content =
    event.newValue === "light" || event.newValue === "dark"
      ? event.newValue
      : "light dark";
  syncColorScheme();
});
syncColorScheme();
themeToggle.hidden = false;

const menu = document.querySelector(".menu-toggle");
const navigation = document.querySelector("#navigation");
function closeMenu() {
  navigation.removeAttribute("data-open");
  menu.setAttribute("aria-expanded", "false");
}
menu.addEventListener("click", () => {
  if (navigation.hasAttribute("data-open")) closeMenu();
  else {
    navigation.setAttribute("data-open", "");
    menu.setAttribute("aria-expanded", "true");
  }
});
navigation
  .querySelectorAll("a")
  .forEach((link) => link.addEventListener("click", closeMenu));
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && navigation.hasAttribute("data-open")) {
    closeMenu();
    menu.focus();
  }
});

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
