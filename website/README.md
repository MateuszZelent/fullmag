# FullMag public website

The public site is a small standalone static website. It uses the project’s existing brand, screenshots, documentation links and licensed Inter font. The hero illustrates the VPW34-TJ8562 magnetic tunnel junction from [the vortex tutorial](../public_docs/site/tutorials/vortex-mtj-inl-vpw34.md). The layer spacing and playback time are schematic. The analytic magnetization field in `field-model.js` drives the arrows and colours in `device.js`. The top surface changes while the device and camera stay fixed during playback. A user can still drag to inspect the field, select another texture or pause the animation.

The product tour uses three Control Room captures from [one periodic film study](../public_docs/site/tutorials/control-room-magnonic-crystal-fmr.md). The mesh and pulse response belong to the FEM GPU calculation. The bulk mode is from the FEM CPU eigensolve. The two boundary diagrams are schematic sections. Check the [published switching times](../public_docs/site/validation/mumag-sp4-fem-fdm-study.md) before editing the comparison with OOMMF.

The homepage and Authors page share `header.html`, `footer.html` and `site/navigation.js`. Public Sphinx pages render the same `header.html` and use `site/theme.css`, `site/product-chrome.css`, `site/product-navigation.js`, and the same Inter font and project icon. Documentation-specific layouts and styles live in `public_docs/site/_templates` and `public_docs/site/_static/fullmag-public.css`; the Control Room iframe retains its application palette. The adapted Clarity templates use the [MIT community license](../public_docs/site/_static/LICENSE-Clarity-MIT.txt) and retain the theme attribution. The author order and affiliations follow [the Zenodo record](../.zenodo.json), and roles follow the [acknowledgements](../public_docs/site/acknowledgements/index.md). The citation and download both use [CITATION.bib](../CITATION.bib). Keep the project DOI for all versions separate from the DOI of a specific release.

The website uses a light and dark palette in `site/theme.css`. Public subdomains share the same [theme preference script](../public_docs/site/_static/fullmag-theme-preference.js). On HTTPS at `fullmag.mzelent.pl`, `docs.fullmag.mzelent.pl`, and `forum.fullmag.mzelent.pl`, an explicit light/dark choice or a return to the system preference is shared via a first-party Secure, SameSite=Lax cookie scoped to `fullmag.mzelent.pl`. Existing local choices migrate on the first visit if there is no shared preference yet. Previews and offline documentation continue to use local storage. Embedded documentation follows Control Room. The canvas redraws its layer labels and shadows when the theme changes.

## Preview and verification

From the repository root:

```sh
python -B website/build.py --output /tmp/fullmag-website-preview
# Or preview with live Discourse forum links, homepage community section, and ORCID privacy notice:
python -B website/build.py --output /tmp/fullmag-website-preview-live --forum-state live
python -m http.server 4180 --bind 127.0.0.1 --directory /tmp/fullmag-website-preview
```

Open `http://127.0.0.1:4180`. Choose an empty output directory for each packaging run. The preview links to the currently published documentation. GitHub Actions packages a downloadable preview on relevant pushes and pull requests.

```sh
python -B -m unittest discover -s website/tests -p 'test_*.py' -v
node --check website/site/main.js
node --check website/site/navigation.js
node --check website/site/device.js
node --test website/tests/*.test.mjs
# With the preview server running, use the browser smoke checks.
npm ci --prefix website
npm exec --prefix website -- playwright install chromium --only-shell
FULLMAG_WEBSITE_PREVIEW_DIR=/tmp/fullmag-website-preview npm run --prefix website test:browser
```

The cross-origin smoke check serves the packaged site and exercises the documentation theme adapter in an offline browser fixture. Set `FULLMAG_DOCS_PREVIEW_DIR` to a rendered Sphinx HTML directory to exercise the actual documentation pages as well, including the shared header, responsive sidebars, search, and active navigation.

## Production deployment and documentation cutover

The website is deployed independently from the existing Sphinx pipeline. Cloudflare serves the static assets and applies the `_redirects` rules to historical documentation URLs. The static-only deployment preserves legacy paths, queries and Sphinx assets without executing a Worker script. The site's public homepage owns `/`; `/index.html` remains a compatibility URL for existing FullMag applications and documentation bundles.

The cutover must be coordinated with the DNS zone and GitHub Pages settings because the current GitHub Pages host is also the future website hostname.

1. Review the website preview artifact and verify the current Sphinx publication. Record the current GitHub Pages custom domain and DNS record so it can be restored.
2. Prepare `docs.fullmag.mzelent.pl` in GitHub Pages settings and add its DNS-only CNAME to `mateuszzelent.github.io` in Cloudflare. Verify domain ownership and HTTPS on the new hostname. Allow for DNS caching if changing the old record.
3. Set Sphinx's canonical URL to `https://docs.fullmag.mzelent.pl/` in `public_docs/site/conf.py`, update repository and Sphinx `CNAME` files, and update the deployment checks in `.github/workflows/documentation.yml` and the matching expectations in `scripts/test_documentation_changelog_tabs.py`. Publish the Sphinx artifact and check its search, HTML and version-changes index on the new host.
4. Update docs links in `readme.md` and `packages/fullmag-py/README.md`, documentation URL in `packages/fullmag-py/pyproject.toml`, and the default documentation URL and tests in `apps/control-room/next.config.ts`, `apps/control-room/scripts/bundle-docs.mjs`, `apps/control-room/src/modules/start/model/{docs,aboutFullmag}.ts`, and `apps/control-room/src/modules/start/sections/DocsSection.test.tsx`. Keep the citation and homepage links on the website. Update the in-app documentation guide. Search tracked sources for remaining old documentation URLs; preserve references to the separate FullMagValid host and historical records. Verify offline bundling, the proxy and old application versions.
5. Set GitHub Actions environment secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` for `public-website`. Run the Public website workflow on `master` with `deploy=true`. It checks that Sphinx responds on the new domain before deploying the static site. For a pre-cutover preview, deploy a temporary local configuration with the custom domain omitted and `workers_dev` enabled. The committed production configuration preserves the custom domain on each subsequent deploy.
6. Replace only the old `fullmag` CNAME with the Cloudflare website custom domain `fullmag.mzelent.pl` in Cloudflare. Verify TLS, the homepage, an old docs page path, `search.html?q=demag`, `searchindex.js`, `/index.html` and a Sphinx static asset. Verify the destination preserves the query and browser fragment. Check the `valid.fullmag.mzelent.pl` hostname separately; it belongs to another service.
7. After validation, change the compatibility rules to status `301` in `site/_redirects` and deploy again. Keep the compatibility routes indefinitely.

If a cutover fails before permanent redirects, restore the previous GitHub Pages domain and DNS record, and revert only the deployment-specific URL changes. The website preview and its code remain independently deployable. Neither the workflow nor the static build changes DNS records.

## Community forum cutover (`forum.fullmag.mzelent.pl`)

By default, `website/build.py` builds with `--forum-state hidden` so production deploys never expose broken links to `https://forum.fullmag.mzelent.pl/` before the self-hosted Discourse instance is online.

1. Deploy and verify Discourse with ORCID-only OpenID Connect using [the forum deployment runbook](../forum/README.md). Confirm `https://forum.fullmag.mzelent.pl/srv/status` returns `ok`.
2. Set the GitHub repository variable `FULLMAG_FORUM_URL` to `https://forum.fullmag.mzelent.pl`.
3. Run the **Public website** workflow on `master` with `deploy=true` and `forum_state=auto` (or `live`). The workflow verifies `https://forum.fullmag.mzelent.pl/srv/status`, packages the site with `--forum-state live`, and deploys the static assets to Cloudflare Workers.
4. Trigger **Public documentation** to publish the matching header, footer, and tutorial callout links on `docs.fullmag.mzelent.pl`.
