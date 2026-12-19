import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const main = "https://fullmag.mzelent.pl";
const docs = "https://docs.fullmag.mzelent.pl";
const rules = readFileSync(new URL("../site/_redirects", import.meta.url), "utf8")
  .trim()
  .split("\n")
  .map(line => line.split(/\s+/));

function redirectFor(path) {
  const request = new URL(path, main);
  for (const [source, destination, status] of rules) {
    const splat = source.endsWith("/*") ? source.slice(0, -1) : null;
    if (splat ? request.pathname.startsWith(splat) : request.pathname === source) {
      const target = new URL(destination.replace(":splat", splat ? request.pathname.slice(splat.length) : ""));
      target.search = request.search;
      return { location: target.href, status: Number(status) };
    }
  }
  return null;
}

test("legacy Sphinx paths and search parameters retain their destination", () => {
  for (const path of [
    "/index.html", "/python-api/studies/eigensolve.html", "/physics/exchange.html",
    "/version-changes/index.html", "/search.html?q=demag%20field", "/searchindex.js",
    "/_static/fullmag-docs.css", "/_images/field.png", "/_sources/index.md.txt",
    "/tutorials", "/validation/",
  ]) {
    assert.deepEqual(redirectFor(path), { location: docs + path, status: 302 });
  }
});

test("website assets and unrelated paths are not redirected", () => {
  for (const path of ["/", "/assets/workspace.png", "/styles.css", "/main.js", "/sitemap.xml", "/python-api-lookalike", "/unknown"]) {
    assert.equal(redirectFor(path), null);
  }
});

test("all redirect rules target only the public documentation host", () => {
  for (const [source, destination, status] of rules) {
    assert.ok(source.startsWith("/"));
    assert.equal(new URL(destination).origin, docs);
    assert.equal(status, "302");
  }
  assert.equal(new URL(redirectFor("/physics//other.example?q=https://other.example").location).origin, docs);
});

test("Cloudflare is configured for static assets only, without Worker execution", () => {
  const config = JSON.parse(readFileSync(new URL("../wrangler.jsonc", import.meta.url), "utf8"));
  assert.deepEqual(config.assets, { directory: "./dist", not_found_handling: "404-page" });
  assert.equal(config.main, undefined);
  assert.equal(config.vars, undefined);
  assert.equal(config.workers_dev, false);
  assert.deepEqual(config.routes, [{ pattern: "fullmag.mzelent.pl", custom_domain: true }]);
});
