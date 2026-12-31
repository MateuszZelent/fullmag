// The public site, Sphinx portal, and community forum share only the theme preference.
// Standalone previews keep their existing origin-local setting.
window.FullMagThemePreference = (() => {
  const parentDomain = "fullmag.mzelent.pl";
  const cookieName = "__Secure-fullmag-theme";
  const persistentValues = ["light", "dark", "system"];
  const valid = (value) => persistentValues.includes(value);

  function connect(storageKey, apply) {
    const share =
      window.top === window &&
      location.protocol === "https:" &&
      [parentDomain, "docs." + parentDomain, "forum." + parentDomain].includes(
        location.hostname,
      );
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    let preference = "system";
    let scheme;
    let appliedPreference;

    function readCookie() {
      if (!share) return null;
      try {
        const entry = document.cookie
          .split(";")
          .map((part) => part.trim())
          .find((part) => part.startsWith(cookieName + "="));
        const value = entry?.slice(cookieName.length + 1);
        return valid(value) ? value : null;
      } catch {
        return null;
      }
    }

    function writeCookie(value) {
      if (!share) return;
      try {
        document.cookie =
          cookieName +
          "=" +
          value +
          "; Domain=" +
          parentDomain +
          "; Path=/; Max-Age=31536000; SameSite=Lax; Secure";
      } catch {
        // A blocked cookie leaves the origin-local preference available.
      }
    }

    function readLocal() {
      try {
        const value = localStorage.getItem(storageKey);
        return valid(value) ? value : "system";
      } catch {
        return undefined;
      }
    }

    function writeLocal(value) {
      try {
        if (value === "system") localStorage.removeItem(storageKey);
        else localStorage.setItem(storageKey, value);
      } catch {
        // The current selection still applies when storage is disabled.
      }
    }

    function systemScheme() {
      return media.matches ? "dark" : "light";
    }

    function update() {
      const resolved = preference === "system" ? systemScheme() : preference;
      if (resolved === scheme && preference === appliedPreference) return;
      scheme = resolved;
      appliedPreference = preference;
      apply(scheme, preference);
    }

    function refresh() {
      const sharedValue = readCookie();
      if (sharedValue !== null) {
        preference = sharedValue;
        // A shared system choice removes any old local override.
        writeLocal(preference);
      } else {
        preference = readLocal() ?? preference;
      }
      update();
    }

    const initialShared = readCookie();
    if (initialShared !== null) {
      preference = initialShared;
      writeLocal(preference);
    } else {
      preference = readLocal() ?? "system";
      // Migrate an existing explicit choice when the shared cookie is absent.
      if (preference !== "system") writeCookie(preference);
    }
    update();

    media.addEventListener("change", refresh);
    window.addEventListener("storage", (event) => {
      if (event.key === storageKey || event.key === null) refresh();
    });
    // Cookies are visible across the two origins. Re-read them when an
    // existing tab is revisited, including browser back/forward cache restores.
    window.addEventListener("pageshow", refresh);
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) refresh();
    });

    return {
      get scheme() {
        return scheme;
      },
      toggle() {
        const target = scheme === "dark" ? "light" : "dark";
        preference = target === systemScheme() ? "system" : target;
        // Persist "system" in the cookie so a stale override on the other
        // origin cannot be resurrected after the user returns to OS mode.
        writeCookie(preference);
        writeLocal(preference);
        update();
      },
    };
  }

  return { connect };
})();
