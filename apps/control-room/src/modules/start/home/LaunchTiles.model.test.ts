import { describe, expect, it } from "vitest";

import { LAUNCH_TILES } from "./LaunchTiles.model";

describe("remote launch tile", () => {
  it("uses neutral Direct-compatible copy without exposing MicroLab", () => {
    const remote = LAUNCH_TILES.find((tile) => tile.id === "remote");
    expect(remote).toMatchObject({
      description: expect.stringMatching(/Fullmag backend over HTTP or HTTPS/i),
      foot: expect.stringMatching(/Direct/i),
      name: "Remote backend",
    });
    expect(JSON.stringify(remote)).not.toMatch(/microlab|container_admin2/i);
  });
});
