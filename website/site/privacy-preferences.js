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

  // Remove the obsolete permanent flag. The daily preference is a cookie.
  try { localStorage.removeItem("fullmag-intro-seen"); } catch { /* Storage is optional. */ }

  function init() {
    const panel = document.getElementById("cookie-notice");
    if (!panel) return;
    const settings = document.querySelectorAll("[data-cookie-settings]");
    const status = panel.querySelector("[data-cookie-status]");
    const fullMotion = panel.querySelector("[data-full-motion-choice]");
    let opener = null;

    function updateStatus() {
      const current = choice();
      status.textContent = allowsDailyIntro() ? "Current choice: daily intro enabled."
        : current === "essential-only" ? "Current choice: essential only." : "Choose whether to remember the daily intro.";
      fullMotion.checked = current === "daily-full";
      panel.querySelectorAll("[data-cookie-choice]").forEach((button) => {
        const selected = button.dataset.cookieChoice === "daily-intro" ? allowsDailyIntro() : current === "essential-only";
        button.setAttribute("aria-pressed", String(selected));
      });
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
        setChoice(value === "daily-intro" && fullMotion.checked ? "daily-full" : value);
        close();
      });
    });
    panel.querySelector("[data-cookie-close]").addEventListener("click", close);
    panel.addEventListener("keydown", (event) => {
      if (event.key === "Escape") close();
    });
    if (location.hash === "#cookie-settings" || choice() === null) open();
  }

  document.addEventListener("DOMContentLoaded", init, { once: true });
  return { choice, hasDailyIntro, recordIntroPresentation };
})();
