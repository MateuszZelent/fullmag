/**
 * Opens a top-level application menu (File, Tools, ...) in either header
 * layout: the full menubar on wide screens, or the "Main menu" button that
 * folds the same menus into submenus on narrower ones.
 */
async function resolveAppMenuTrigger(page, name, timeout) {
  const menubar = page.getByRole("menubar", { name: "Application menu" });
  const bar = menubar
    .getByRole("menuitem", { name, exact: true })
    .or(menubar.getByRole("button", { name, exact: true }));
  const compact = page.getByRole("button", { name: "Main menu", exact: true });
  const deadline = Date.now() + timeout;
  for (;;) {
    if (await bar.first().isVisible().catch(() => false)) return { bar: bar.first() };
    if (await compact.first().isVisible().catch(() => false)) return { compact: compact.first() };
    if (Date.now() > deadline) {
      throw new Error(`Neither the "${name}" menubar button nor the "Main menu" button became visible.`);
    }
    await page.waitForTimeout(100);
  }
}

/** Waits until the header can open the named menu in its current layout. */
export async function waitForAppMenu(page, name, { timeout = 30_000 } = {}) {
  await resolveAppMenuTrigger(page, name, timeout);
}

/** Opens the named menu so its command menuitems are visible. */
export async function openAppMenu(page, name, { timeout = 30_000 } = {}) {
  const trigger = await resolveAppMenuTrigger(page, name, timeout);
  if (trigger.bar) {
    await trigger.bar.click();
    return;
  }
  await trigger.compact.click();
  const submenu = page.getByRole("menuitem", { name, exact: true });
  await submenu.waitFor({ state: "visible", timeout });
  await submenu.click();
}

/** Opens the same accessible theme submenu in the full and compact headers. */
export async function openColorThemeMenu(page, { timeout = 30_000 } = {}) {
  await openAppMenu(page, "View", { timeout });
  await page.getByRole("menuitem", { name: "Color Theme", exact: true })
    .click({ timeout });
}

/** Change and verify the preference through the actual application menu. */
export async function switchThemeThroughUi(page, preference, timeout = 30_000) {
  const name = { dark: "Dark", light: "Light", system: "System" }[preference];
  if (!name) throw new Error(`Unsupported theme preference: ${preference}`);
  const root = page.locator("html");
  if (await root.getAttribute("data-theme-preference") !== preference) {
    await openColorThemeMenu(page, { timeout });
    await page.getByRole("menuitemcheckbox", { name, exact: true }).click({ timeout });
  }
  await page.waitForFunction(
    (theme) => document.documentElement.dataset.themePreference === theme &&
      document.documentElement.dataset.theme === (theme === "system"
        ? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light") : theme),
    preference,
    { timeout },
  );
}
