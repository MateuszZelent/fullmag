// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { ThemeProvider } from "@/design/theme/ThemeProvider";
import { HOME_PAGES } from "@/kernel/layout/homePages";
import { homeView } from "@/kernel/layout/homeView";

import type { RecentIndexController } from "../model/useRecentIndex";

import { SettingsSection } from "./SettingsSection";
import { homeAppearance } from "./SettingsSection.preferences";

vi.mock("./ExecutionProfilesSettings", () => ({ ExecutionProfilesSettings: () => null }));

const recent: RecentIndexController = {
  state: { kind: "error", message: "Failed to read /private/projects" },
  rebuilding: false,
  announcement: "",
  refresh: vi.fn(),
  rebuild: vi.fn(),
  pin: vi.fn(),
  forget: vi.fn(),
};

let root: Root;
let host: HTMLDivElement;

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  homeView.setSection("settings");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(
    <ThemeProvider>
      <SettingsSection
        authorName="Desktop author"
        compute={{ preferredBackend: "cpu", cpuThreads: 4, gpus: [], warnings: ["Driver path /private/driver"] }}
        recent={recent}
      />
    </ThemeProvider>,
  ));
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  localStorage.clear();
  homeAppearance.resetForTests();
  homeView.resetForTests();
  vi.unstubAllGlobals();
});

async function navigate(label: string) {
  const button = Array.from(host.querySelectorAll<HTMLButtonElement>("nav button"))
    .find((entry) => entry.textContent?.startsWith(label));
  if (!button) throw new Error(`Missing settings section ${label}`);
  await act(async () => button.click());
  expect(button.getAttribute("aria-current")).toBe("page");
}

async function editName(value: string) {
  const input = host.querySelector<HTMLInputElement>('input[name="name"]')!;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  return input;
}

it("updates the active settings panel from the shared route and records explicit first-page clicks", async () => {
  const picker = host.querySelector<HTMLSelectElement>('select[aria-label="Settings section"]')!;
  expect(Array.from(picker.options, (option) => option.value)).toEqual(HOME_PAGES.settings);
  expect(picker.value).toBe("appearance");
  expect(homeView.getSnapshot().page).toBeNull();
  await navigate("Appearance");
  expect(homeView.getSnapshot().page).toBe("appearance");
  await act(async () => homeView.setPage("diagnostics"));
  expect(picker.value).toBe("diagnostics");
  expect(host.querySelector('pre[aria-label="Diagnostics preview"]')).not.toBeNull();
  await act(async () => homeView.setPage(null));
  expect(picker.value).toBe("appearance");
});

it("keeps local author edits across narrow and wide navigation and only saves on submission", async () => {
  await navigate("Author profile");
  const author = host.querySelector<HTMLFormElement>('form[aria-label="Author profile"]')!;
  const input = await editName("Local author");
  expect(host.querySelector("nav")?.textContent).toContain("Unsaved changes");
  await navigate("Appearance");
  expect(homeAppearance.getSnapshot().author.name).toBe("");
  const picker = host.querySelector<HTMLSelectElement>('select[aria-label="Settings section"]')!;
  await act(async () => {
    picker.value = "author";
    picker.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(homeView.getSnapshot().page).toBe("author");
  expect(input.value).toBe("Local author");
  await act(async () => author.requestSubmit());
  expect(homeAppearance.getSnapshot().author.name).toBe("Local author");
  expect(host.querySelector("nav")?.textContent).not.toContain("Unsaved changes");
  await editName("Another author");
  const revert = Array.from(author.querySelectorAll("button")).find((button) => button.textContent === "Revert")!;
  await act(async () => revert.click());
  expect(input.value).toBe("Local author");
});

const authorKey = "fullmag.home.author.v1";
const savedAuthor = { name: "Original", email: "private@example.org", affiliation: "Lab", orcid: "0000-0001-2345-6789" };

it.each(["before", "after"])("protects a cleared profile when Save happens %s the storage event", async (order) => {
  await act(async () => { homeAppearance.update({ author: savedAuthor }); });
  await navigate("Author profile");
  const form = host.querySelector<HTMLFormElement>('form[aria-label="Author profile"]')!;
  const save = form.querySelector<HTMLButtonElement>('button[type="submit"]')!;
  const name = await editName("My edit");
  localStorage.removeItem(authorKey);
  if (order === "after") {
    await act(async () => { window.dispatchEvent(new StorageEvent("storage", { key: authorKey, storageArea: localStorage })); });
    expect(save.disabled).toBe(true);
  }
  await act(async () => form.requestSubmit());
  expect(form.querySelector('[role="alert"]')?.textContent).toContain("another tab");
  expect(save.disabled).toBe(true);
  expect(name.value).toBe("My edit");
  for (const field of ["email", "affiliation", "orcid"]) {
    expect(form.querySelector<HTMLInputElement>(`[name="${field}"]`)!.value).toBe("");
  }
  expect(localStorage.getItem(authorKey)).toBeNull();
  const keep = Array.from(form.querySelectorAll("button")).find((button) => button.textContent === "Keep my edits")!;
  await act(async () => keep.click());
  expect(save.disabled).toBe(false);
  expect(localStorage.getItem(authorKey)).toBeNull();
  await act(async () => form.requestSubmit());
  expect(JSON.parse(localStorage.getItem(authorKey)!)).toEqual({ name: "My edit", email: "", affiliation: "", orcid: "" });
});

it("can discard an older author draft and only accepts a fresh decision after another change", async () => {
  await act(async () => { homeAppearance.update({ author: savedAuthor }); });
  await navigate("Author profile");
  const form = host.querySelector<HTMLFormElement>('form[aria-label="Author profile"]')!;
  const name = await editName("My edit");
  const latest = { ...savedAuthor, name: "New author", email: "new@example.org" };
  localStorage.setItem(authorKey, JSON.stringify(latest));
  await act(async () => form.requestSubmit());
  expect(form.querySelector<HTMLInputElement>('[name="email"]')!.value).toBe(latest.email);
  const keep = Array.from(form.querySelectorAll("button")).find((button) => button.textContent === "Keep my edits")!;
  await act(async () => keep.click());
  localStorage.removeItem(authorKey);
  await act(async () => form.requestSubmit());
  expect(localStorage.getItem(authorKey)).toBeNull();
  const discard = Array.from(form.querySelectorAll("button")).find((button) => button.textContent === "Use latest profile")!;
  await act(async () => discard.click());
  expect(name.value).toBe("Desktop author");
  expect(form.querySelector('[role="alert"]')).toBeNull();
  expect(host.querySelector("nav")?.textContent).not.toContain("Unsaved changes");
  expect(localStorage.getItem(authorKey)).toBeNull();
});

it("keeps a different profile saved while the clear confirmation is open", async () => {
  await act(async () => { homeAppearance.update({ author: savedAuthor }); });
  await navigate("Author profile");
  const form = host.querySelector<HTMLFormElement>('form[aria-label="Author profile"]')!;
  const clear = Array.from(form.querySelectorAll("button")).find((button) => button.textContent === "Clear local profile")!;
  await act(async () => clear.click());
  const latest = { ...savedAuthor, name: "Latest author" };
  localStorage.setItem(authorKey, JSON.stringify(latest));
  const confirm = document.querySelector<HTMLButtonElement>('[data-slot="alert-dialog-action"]')!;
  await act(async () => confirm.click());
  expect(JSON.parse(localStorage.getItem(authorKey)!)).toEqual(latest);
  expect(form.querySelector('[role="status"]')?.textContent).toContain("another tab");
});

it("previews the same diagnostic text as the download without copying private paths", async () => {
  await navigate("Diagnostics");
  const preview = host.querySelector('pre[aria-label="Diagnostics preview"]')?.textContent;
  expect(preview).toContain("4 CPU threads");
  expect(preview).not.toContain("/private/");
  const download = host.querySelector<HTMLAnchorElement>('a[download="FullMag-diagnostics.txt"]')!;
  expect(decodeURIComponent(download.href.split(",").slice(1).join(","))).toBe(preview);
});

it("requires confirmation before restoring appearance and keeps the local author", async () => {
  const author = { name: "Local author", email: "", affiliation: "", orcid: "" };
  await act(async () => { homeAppearance.update({ author, density: "compact", motion: false }); });
  const button = host.querySelector<HTMLButtonElement>('[title="Reset Home appearance and recent work"]')!;
  await act(async () => button.click());
  expect(homeAppearance.getSnapshot().motion).toBe(false);
  const confirm = document.querySelector<HTMLButtonElement>('[data-slot="alert-dialog-action"]')!;
  await act(async () => confirm.click());
  expect(homeAppearance.getSnapshot()).toMatchObject({ author, density: "comfortable", motion: true, motionMode: "system" });
});

it("lets the user select System, Always on, or Off motion policy and warns when OS reduced motion is active", async () => {
  const originalMatchMedia = window.matchMedia;
  window.matchMedia = vi.fn().mockImplementation((query: string) => ({
    matches: query === "(prefers-reduced-motion: reduce)",
    media: query,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
  try {
    await act(async () => root.render(
      <ThemeProvider>
        <SettingsSection
          authorName="Desktop author"
          compute={{ preferredBackend: "cpu", cpuThreads: 4, gpus: [], warnings: [] }}
          recent={recent}
        />
      </ThemeProvider>,
    ));
    expect(host.textContent).toContain("System reduced motion is active");
    const motionGroup = host.querySelector<HTMLElement>('[role="radiogroup"][aria-label="Motion"]')!;
    const alwaysOn = Array.from(motionGroup.querySelectorAll<HTMLButtonElement>("button"))
      .find((button) => button.textContent === "Always on")!;
    await act(async () => alwaysOn.click());
    expect(homeAppearance.getSnapshot()).toMatchObject({ motion: true, motionMode: "always" });
    expect(host.textContent).not.toContain("System reduced motion is active");
    const off = Array.from(motionGroup.querySelectorAll<HTMLButtonElement>("button"))
      .find((button) => button.textContent === "Off")!;
    await act(async () => off.click());
    expect(homeAppearance.getSnapshot()).toMatchObject({ motion: false, motionMode: "off" });
  } finally {
    window.matchMedia = originalMatchMedia;
  }
});
