import { apiInitializer } from "discourse/lib/api";

function wireNavigation() {
  const menu = document.querySelector(".fm-product-header .menu-toggle");
  const nav = document.getElementById("fm-forum-navigation");
  if (!menu || !nav || menu.dataset.fmWired) return;
  menu.dataset.fmWired = "1";
  function show(open) {
    nav.toggleAttribute("data-open", open);
    menu.setAttribute("aria-expanded", String(open));
  }
  menu.addEventListener("click", () => show(!nav.hasAttribute("data-open")));
  nav.addEventListener("click", (event) => {
    if (event.target.closest("a")) show(false);
  });
}

export default apiInitializer((api) => {
  wireNavigation();
  api.onPageChange(wireNavigation);
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    const nav = document.querySelector("#fm-forum-navigation[data-open]");
    const menu = document.querySelector(".fm-product-header .menu-toggle");
    if (nav && menu) {
      nav.removeAttribute("data-open");
      menu.setAttribute("aria-expanded", "false");
      menu.focus();
    }
  });

  const share = window.top === window && location.origin === "https://forum.fullmag.mzelent.pl";
  const colors = api.container.lookup("service:interface-color");
  if (!colors?.selectorAvailable) return;

  const name = "__Secure-fullmag-theme=";
  const allowed = ["system", "light", "dark"];
  const preference = () => colors.colorMode === "auto" ? "system" : colors.colorMode;

  const media = window.matchMedia("(prefers-color-scheme: dark)");
  const system = () => media.matches ? "dark" : "light";

  function apply(value) {
    if (value === "system") colors.useAutoMode();
    if (value === "dark") colors.forceDarkMode();
    if (value === "light") colors.forceLightMode();
  }

  function showToggle() {
    const button = document.querySelector("[data-fullmag-forum-theme-toggle]");
    if (!button) return;
    const current = colors.colorMode === "auto" ? system() : colors.colorMode;
    const target = current === "dark" ? "light" : "dark";
    const label = "Switch to " + target + " theme";
    button.title = label;
    button.querySelector(".sr-only").textContent = label;
    button.querySelectorAll("[data-theme-icon]").forEach((icon) => {
      icon.toggleAttribute("hidden", icon.dataset.themeIcon !== target);
    });
    button.onclick = () => apply(target === system() ? "system" : target);
    button.hidden = false;
  }

  function read() {
    if (!share) return;
    try {
      const field = document.cookie.split(";").map((s) => s.trim()).find((s) => s.startsWith(name));
      return field?.slice(name.length);
    } catch {
      return undefined;
    }
  }

  function refresh() {
    const shared = read();
    if (shared !== preference()) apply(shared);
    showToggle();
  }

  api.onAppEvent("interface-color:changed", () => {
    // Auto mode can announce both palettes when it resets the stylesheets.
    const value = preference();
    showToggle();
    if (!share || !allowed.includes(value) || read() === value) return;
    try {
      document.cookie = name + value +
        "; Domain=fullmag.mzelent.pl; Path=/; Max-Age=31536000; SameSite=Lax; Secure";
    } catch {
      // The forum selector remains usable when cookies are disabled.
    }
  });
  refresh();
  api.onPageChange(showToggle);
  media.addEventListener("change", showToggle);
  window.addEventListener("pageshow", refresh);
  window.addEventListener("focus", refresh);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  });
});
