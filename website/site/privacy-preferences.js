// Browser-local preferences for the public website. No visitor identifier is used.
window.FullMagPrivacy = (() => {
  const CHOICE_COOKIE = "fullmag-cookie-choice-v1";
  const INTRO_COOKIE = "fullmag-intro-day";
  const CHOICE_MAX_AGE = 180 * 24 * 60 * 60;
  const INTRO_MAX_AGE = 24 * 60 * 60;
  let unsavedChoice;
  let presentedAt = null;

  function readCookie(name) {
    try {
      const entry = document.cookie.split(";").map((part) => part.trim())
        .find((part) => part.startsWith(name + "="));
      return entry?.slice(name.length + 1) ?? null;
    } catch {
      return null;
    }
  }

  function writeCookie(name, value, maxAge) {
    try {
      const secure = location.protocol === "https:" ? "; Secure" : "";
      document.cookie = `${name}=${value}; Path=/; Max-Age=${maxAge}; SameSite=Lax${secure}`;
    } catch {
      // A browser may disable cookies. The choice still applies on this page.
    }
  }

  function choice() {
    const value = unsavedChoice ?? readCookie(CHOICE_COOKIE);
    return ["daily-intro", "daily-full", "essential-only"].includes(value) ? value : null;
  }

  function allowsDailyIntro() {
    return ["daily-intro", "daily-full"].includes(choice());
  }

  function hasDailyIntro() {
    return allowsDailyIntro() && readCookie(INTRO_COOKIE) === "1";
  }

  function rememberPresentation() {
    if (!allowsDailyIntro() || presentedAt === null || hasDailyIntro()) return;
    const remaining = INTRO_MAX_AGE - Math.floor((Date.now() - presentedAt) / 1000);
    if (remaining > 0) writeCookie(INTRO_COOKIE, "1", remaining);
  }

  function recordIntroPresentation() {
    if (hasDailyIntro()) return;
    const now = Date.now();
    if (presentedAt === null || now - presentedAt >= INTRO_MAX_AGE * 1000) presentedAt = now;
    rememberPresentation();
  }

  function setChoice(value) {
    if (!["daily-intro", "daily-full", "essential-only"].includes(value)) return;
    writeCookie(CHOICE_COOKIE, value, CHOICE_MAX_AGE);
    unsavedChoice = readCookie(CHOICE_COOKIE) === value ? undefined : value;
    if (value === "essential-only") writeCookie(INTRO_COOKIE, "", 0);
    else rememberPresentation();
  }

  // Discard any remaining optional marker if the saved consent is absent or expired.
  if (!allowsDailyIntro()) writeCookie(INTRO_COOKIE, "", 0);

  // Remove the obsolete permanent flag. The daily preference is a cookie.
  try { localStorage.removeItem("fullmag-intro-seen"); } catch { /* Storage is optional. */ }

  function init() {
    const panel = document.getElementById("cookie-notice");
    if (!panel) return;
    const settings = document.querySelectorAll("[data-cookie-settings]");
    const heading = panel.querySelector("#cookie-notice-title");
    const status = panel.querySelector("[data-cookie-status]");
    const closeButton = panel.querySelector("[data-cookie-close]");
    const fullMotion = document.querySelector("[data-full-motion-choice]");
    let opener = null;

    function updateAnimationPreference() {
      if (!fullMotion) return;
      fullMotion.disabled = !allowsDailyIntro();
      fullMotion.checked = choice() === "daily-full";
    }

    function updateStatus() {
      const current = choice();
      heading.textContent = current === null ? "We use cookies" : "Cookie settings";
      status.hidden = current === null;
      closeButton.hidden = current === null;
      status.textContent = allowsDailyIntro() ? "Current choice: all cookies accepted."
        : current === "essential-only" ? "Current choice: optional cookies rejected." : "";
    }

    function open(control = null) {
      opener = control;
      updateStatus();
      panel.hidden = false;
      if (control) panel.querySelector("[data-cookie-choice]").focus();
    }

    function close() {
      panel.hidden = true;
      opener?.focus();
      opener = null;
    }

    for (const control of settings) {
      control.hidden = false;
      control.addEventListener("click", () => open(control));
    }
    panel.querySelectorAll("[data-cookie-choice]").forEach((button) => {
      button.addEventListener("click", () => {
        const value = button.dataset.cookieChoice;
        setChoice(value === "daily-intro" && choice() === "daily-full" ? "daily-full" : value);
        updateAnimationPreference();
        close();
      });
    });
    closeButton.addEventListener("click", close);
    panel.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && choice() !== null) close();
    });
    fullMotion?.addEventListener("change", () => {
      if (!allowsDailyIntro()) return;
      setChoice(fullMotion.checked ? "daily-full" : "daily-intro");
    });
    updateAnimationPreference();
    if (location.hash === "#cookie-settings" || choice() === null) open();
  }

  document.addEventListener("DOMContentLoaded", init, { once: true });
  return { choice, hasDailyIntro, recordIntroPresentation };
})();
