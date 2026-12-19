import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import worker, { documentationRedirect, docsSections, docsRootFiles } from "../worker.mjs";

const main = "https://fullmag.mzelent.pl";
const docs = "https://docs.fullmag.mzelent.pl";

test("documentation routes preserve path and query during the cutover", () => {
  for (const path of [
    "/index.html",
    "/python-api/studies/eigensolve.html",
    "/physics/exchange.html",
    "/version-changes/index.html",
    "/search.html?q=demag%20field",
    "/searchindex.js",
    "/_static/fullmag-docs.css",
    "/_images/field.png",
    "/_sources/index.md.txt",
    "/tutorials",
    "/validation/",
  ]) {
    assert.equal(documentationRedirect(main + path), docs + path);
  }
});

test("website routes and unknown paths are served by static assets", () => {
  for (const path of [
    "/",
    "/assets/workspace.png",
    "/styles.css",
    "/main.js",
    "/sitemap.xml",
    "/python-api-lookalike",
    "/unknown",
  ]) {
    assert.equal(documentationRedirect(main + path), null);
  }
});

test("redirect target cannot be changed by input", () => {
  const url = documentationRedirect(
    main + "/physics//other.example?q=https://other.example",
  );
  assert.equal(new URL(url).origin, docs);
});

test("worker returns temporary redirects by default and supports permanent migration", async () => {
  const env = { ASSETS: { fetch: () => new Response("asset") } };
  const request = new Request(main + "/search.html?q=skyrmion");
  const temporary = await worker.fetch(request, env);
  assert.equal(temporary.status, 302);
  assert.equal(
    temporary.headers.get("Location"),
    docs + "/search.html?q=skyrmion",
  );
  const permanent = await worker.fetch(request, {
    ...env,
    DOCS_REDIRECT_STATUS: "301",
  });
  assert.equal(permanent.status, 301);
  assert.equal(
    await (await worker.fetch(new Request(main + "/"), env)).text(),
    "asset",
  );
});


test("only historical documentation routes invoke the redirect Worker", () => {
  const config = JSON.parse(readFileSync(new URL("../wrangler.jsonc", import.meta.url), "utf8"));
  const expected = [...docsSections].flatMap(section => [`/${section}`, `/${section}/*`]);
  expected.push(...docsRootFiles);
  assert.deepEqual(config.assets.run_worker_first, expected);
});
