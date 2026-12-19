// A dedicated host keeps historical Sphinx paths reachable after the domain cutover.
const docsHost = "https://docs.fullmag.mzelent.pl";
export const docsSections = new Set([
  "acknowledgements",
  "architecture",
  "backend",
  "changelog",
  "examples",
  "frontend",
  "getting-started",
  "numerical-methods",
  "physics",
  "python-api",
  "tutorials",
  "validation",
  "version-changes",
  "_downloads",
  "_images",
  "_sources",
  "_static",
  "_modules",
]);
export const docsRootFiles = new Set([
  "/index.html",
  "/genindex.html",
  "/search.html",
  "/searchindex.js",
  "/objects.inv",
  "/CNAME",
  "/.buildinfo",
  "/py-modindex.html",
]);

export function documentationRedirect(requestUrl) {
  const url = new URL(requestUrl);
  const section = url.pathname.split("/")[1];
  if (!docsSections.has(section) && !docsRootFiles.has(url.pathname))
    return null;
  const target = new URL(docsHost);
  target.pathname = url.pathname;
  target.search = url.search;
  return target.href;
}

export default {
  async fetch(request, env) {
    if (request.method === "GET" || request.method === "HEAD") {
      const target = documentationRedirect(request.url);
      if (target) {
        return Response.redirect(
          target,
          env.DOCS_REDIRECT_STATUS === "301" ? 301 : 302,
        );
      }
    }
    return env.ASSETS.fetch(request);
  },
};
