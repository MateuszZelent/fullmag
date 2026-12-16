// Browser fixtures must not pick up a developer's saved MicroLab account.
const devicePath = "/v2/platform/microlab/device";
export const NO_MICROLAB_ACCOUNT = Object.freeze({
  available: false,
  host_token_saved: false,
  can_resume: false,
});

export function isMicroLabDeviceRead(path, method) {
  return path === devicePath && method === "GET";
}

export async function installMicroLabDeviceFixture(page) {
  await page.route("**" + devicePath, (route) =>
    route.request().method() === "GET"
      ? route.fulfill({
          headers: {
            "access-control-allow-origin": "*",
            "access-control-expose-headers": "x-api-contract-version",
            "x-api-contract-version": "1.0.0",
          },
          json: NO_MICROLAB_ACCOUNT,
        })
      : route.fallback(),
  );
}
