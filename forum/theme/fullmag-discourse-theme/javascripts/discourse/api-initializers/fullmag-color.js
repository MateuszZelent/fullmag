import { apiInitializer } from "discourse/lib/api";

export default apiInitializer((api) => {
  if (
    window.top !== window ||
    location.origin !== "https://forum.fullmag.mzelent.pl"
  ) {
    return;
  }
  const colors = api.container.lookup("service:interface-color");
  if (!colors?.selectorAvailable) return;

  const name = "__Secure-fullmag-theme=";
  const allowed = ["system", "light", "dark"];
  const preference = () => colors.colorMode === "auto" ? "system" : colors.colorMode;

  function read() {
    try {
      const field = document.cookie.split(";").map((s) => s.trim()).find((s) => s.startsWith(name));
      return field?.slice(name.length);
    } catch {
      return undefined;
    }
  }

  function refresh() {
    const shared = read();
    if (shared === preference()) return;
    if (shared === "system") colors.useAutoMode();
    if (shared === "dark") colors.forceDarkMode();
    if (shared === "light") colors.forceLightMode();
  }

  api.onAppEvent("interface-color:changed", () => {
    // Auto mode can announce both palettes when it resets the stylesheets.
    const value = preference();
    if (!allowed.includes(value) || read() === value) return;
    try {
      document.cookie = name + value +
        "; Domain=fullmag.mzelent.pl; Path=/; Max-Age=31536000; SameSite=Lax; Secure";
    } catch {
      // The forum selector remains usable when cookies are disabled.
    }
  });
  refresh();
  window.addEventListener("pageshow", refresh);
  window.addEventListener("focus", refresh);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  });
});
