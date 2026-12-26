// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";

import type { Catalog } from "./microLabActivity";
import {
  availableRunnerPartitions,
  defaultRunnerPreferences,
  readRunnerPreferences,
  runnerPreset,
  writeRunnerPreferences,
} from "./microLabRunnerPreferences";

const catalog = {
  partitions: ["proxima", "standard", "proxima-cpu"],
  projects: [{ id: 17, name: "Magnetics" }],
} as unknown as Catalog;

afterEach(() => {
  window.localStorage.removeItem("fullmag.microlab.runner.v1.21");
});

describe("shared runner preferences", () => {
  it("uses a catalogued CPU partition by default and never guesses a queue", () => {
    expect(availableRunnerPartitions(catalog)).toEqual(["proxima", "standard", "proxima-cpu"]);
    expect(defaultRunnerPreferences(catalog)).toMatchObject({
      project: 17, partition: "standard", cpus: 10, memoryGb: 24,
    });
    expect(availableRunnerPartitions({ ...catalog, partitions: undefined } as unknown as Catalog)).toEqual([]);
  });

  it("previews a 72 hour GPU reservation without changing the saved project or submitting", () => {
    const link = "#shared-runner?partition=proxima&cpus=24&memory=128&hours=72";
    expect(runnerPreset(link, catalog)).toEqual({
      partition: "proxima", cpus: 24, memoryGb: 128, timeLimit: "72:00:00",
    });
    expect(readRunnerPreferences(21, catalog)).toEqual(defaultRunnerPreferences(catalog));
  });

  it("rejects shared-runner presets below the Fullmag PCSS resource minimum", () => {
    expect(runnerPreset("#shared-runner?partition=standard&cpus=9&memory=24&hours=4", catalog)).toBeNull();
    expect(runnerPreset("#shared-runner?partition=standard&cpus=10&memory=23&hours=4", catalog)).toBeNull();
  });

  it("never substitutes a partition, accepts hidden settings, or exceeds allocation limits", () => {
    const link = "#shared-runner?partition=proxima&cpus=24&memory=128&hours=72";
    expect(runnerPreset(link, { ...catalog, partitions: ["standard"] })).toBeNull();
    for (const invalid of ["&project=3", "&hours=24", "&idle=0", "&submit=true"]) {
      expect(runnerPreset(link + invalid, catalog)).toBeNull();
    }
    for (const invalid of ["", "NaN", "1.5", "169", "-1"]) {
      expect(runnerPreset(link.replace("72", invalid), catalog)).toBeNull();
    }
  });

  it("remembers valid settings for this account and project", () => {
    const saved = { ...defaultRunnerPreferences(catalog), partition: "proxima", cpus: 12, memoryGb: 64 } as const;
    expect(writeRunnerPreferences(21, saved)).toBe(true);
    expect(readRunnerPreferences(21, catalog)).toEqual(saved);
    expect(readRunnerPreferences(22, catalog).partition).toBe("standard");
  });

  it("drops a saved project and partition that are no longer in the live catalog", () => {
    writeRunnerPreferences(21, {
      ...defaultRunnerPreferences(catalog), project: 99, partition: "standard",
    });
    const currentCatalog = { ...catalog, projects: [{ id: 18, name: "New project" }], partitions: ["proxima"] } as unknown as Catalog;
    expect(readRunnerPreferences(21, currentCatalog)).toMatchObject({ project: null, partition: "proxima" });
  });

  it("restores an incomplete draft so field validation can explain it after reload", () => {
    window.localStorage.setItem("fullmag.microlab.runner.v1.21", JSON.stringify({
      ...defaultRunnerPreferences(catalog), cpus: 1,
    }));
    expect(readRunnerPreferences(21, catalog)).toMatchObject({ cpus: 1, partition: "standard" });
  });
});
