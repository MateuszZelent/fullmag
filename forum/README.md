# FullMag Community Forum (Self-Hosted Discourse + ORCID-Only OIDC)

This directory contains the versioned deployment configuration, ORCID verification plugin, FullMag visual theme, provisioning script, and contract tests for `https://forum.fullmag.mzelent.pl`.

The public homepage (`https://fullmag.mzelent.pl`) stays static-only on Cloudflare Workers Static Assets, and the public documentation (`https://docs.fullmag.mzelent.pl`) stays on GitHub Pages. Discourse runs in Docker on a dedicated Linux VM/VPS and shares the light/dark `__Secure-fullmag-theme` cookie across `.fullmag.mzelent.pl`.

## Architecture & Policies

- **Engine:** Official [Discourse](https://www.discourse.org/) (`discourse_docker`) 3.5+ with bundled `discourse-openid-connect`, `discourse-math` (KaTeX, zero external math CDN), `discourse-solved`, and local plugin `discourse-fullmag-orcid`.
- **Authentication:** Exclusively **ORCID OpenID Connect** via Discourse's bundled OpenID Connect plugin (`https://orcid.org/.well-known/openid-configuration`, `scope: openid`). Local password logins, email magic-link logins, and third-party social logins are disabled.
  - Because ORCID Public API does not expose private researcher emails by default, first-time sign-in prompts the researcher once for a notification email address, while binding the account permanently to their verified ORCID iD (`sub`).
  - `openid_connect_match_by_email` and `openid_connect_allow_association_change` are forced to `false` so accounts cannot be hijacked by email or detached from ORCID.
  - `discourse-fullmag-orcid` validates the ORCID iD format and ISO 7064 (Mod 11-2) check digit, stores it in a read-only `ORCID iD` user field, and displays a clickable `https://orcid.org/0000-...` badge on posts, user cards, and profiles.
- **Access & Moderation:** Public to read (search-engine indexable and linkable from papers/docs); ORCID sign-in required to post, reply, or vote. At launch, all ORCID-authenticated researchers can publish in *Tutorials & Workflows*, *Questions & Problems*, *Ideas & Roadmap*, and *Showcase & Publications*, with standard Discourse moderation tools and a one-flag toggle (`REQUIRE_TUTORIAL_APPROVAL=true`) to switch *Tutorials & Workflows* to pre-publication moderator approval later. Optional bundled AI moderation can be enabled with `ENABLE_AI_MODERATION=true` after reviewing the provider and data it would receive.

## Prerequisites

1. **Linux VM / VPS:** 64-bit Ubuntu 22.04/24.04 LTS or Debian 12, 2–4 GB RAM (4 GB recommended), 2+ vCPU, 25+ GB SSD, Docker Engine installed.
2. **Origin firewall:** Restrict inbound ports 80/443 to the [Cloudflare IP ranges](https://www.cloudflare.com/ips/).
3. **Transactional SMTP relay:** Required by Discourse for one-time email verification and reply notifications (e.g., university SMTP relay, Brevo, Amazon SES, or Mailgun) with SPF/DKIM/DMARC configured for `forum.fullmag.mzelent.pl`.
4. **ORCID Public API client (free):**
   - Sign in to your ORCID account and open [ORCID Developer Tools](https://orcid.org/developer-tools) (or [ORCID Sandbox](https://sandbox.orcid.org/developer-tools) for staging).
   - Register a Public API application:
     - **Application name:** `FullMag Community Forum`
     - **Website URL:** `https://forum.fullmag.mzelent.pl`
     - **Redirect URI:** `https://forum.fullmag.mzelent.pl/auth/oidc/callback`
   - Record the generated `Client ID` (`APP-...`) and `Client Secret`.
5. **Cloudflare DNS & TLS:**
   - Add an `A` / `AAAA` record for `forum.fullmag.mzelent.pl` pointing to the VM (Proxied / orange cloud).
   - Set Cloudflare **SSL/TLS encryption mode** for `forum.fullmag.mzelent.pl` to **Full (strict)**.
   - Disable **Rocket Loader** (it breaks Discourse's Ember/Glimmer bundle) and keep **WebSockets** enabled.
   - Generate a **Cloudflare Origin CA Certificate** (15-year validity) covering `forum.fullmag.mzelent.pl`, and save it on the VM:
     - Standalone mode: `/var/discourse/shared/standalone/ssl/ssl.crt` and `/var/discourse/shared/standalone/ssl/ssl.key` (`chmod 600 ssl.key`).
     - Reverse-proxy mode: `/etc/ssl/fullmag-forum/ssl.crt` and `/etc/ssl/fullmag-forum/ssl.key`.

## Deployment Runbook

### 1. Clone `discourse_docker` and sync FullMag forum assets

Run commands from the root of a trusted FullMag checkout on the target Linux VM. Keep public access restricted until ORCID-only sign-in and administrator access have both been tested. Use a separate deployment and database for ORCID Sandbox.

```bash
sudo mkdir -p /var/discourse
sudo git clone https://github.com/discourse/discourse_docker.git /var/discourse
# Keep containers/app.yml private and allow the proxy to traverse the socket path.

# Sync versioned plugin, manifest, theme, and provisioning script from this checkout
sudo bash forum/scripts/sync_forum_assets.sh /var/discourse/shared/standalone/fullmag
```

### 2. Prepare `.env` and render `containers/app.yml`

```bash
install -m 600 forum/.env.example forum/.env  # first setup only
# Edit forum/.env with real SMTP and ORCID credentials (never commit forum/.env)

# Mode A: Dedicated VM owning ports 80/443 directly behind Cloudflare Full (strict)
sudo python3 forum/scripts/render_app_yml.py \
  --env-file forum/.env \
  --mode standalone \
  --output /var/discourse/containers/app.yml

# Mode B: Shared VM behind existing host Nginx or Caddy reverse proxy
# sudo python3 forum/scripts/render_app_yml.py \
#   --env-file forum/.env \
#   --mode reverse-proxy \
#   --output /var/discourse/containers/app.yml
# (Then install forum/config/nginx-reverse-proxy.conf.tmpl or forum/config/Caddyfile.tmpl)
```

Keep `FULLMAG_FORUM_HOST_DIR` equal to the absolute path passed to the sync script. Use a dedicated directory outside the checkout without spaces, colons or symlinks. The container reads the synced assets at `/shared/fullmag`. A failed sync reports its staging directory. Inspect it before retrying.

[Discourse bundles](https://meta.discourse.org/t/bundling-more-popular-plugins-with-discourse-core/373574) OpenID Connect, Math, Solved and AI. The launcher installs the local ORCID plugin. Configure optional AI moderation separately in Discourse only after reviewing the provider and data it would receive.

### 3. Bootstrap and start Discourse

```bash
sudo sh -ec 'cd /var/discourse && ./launcher bootstrap app && ./launcher start app'
```

For a host proxy, allow the proxy service to traverse the parent directories and connect to the Unix socket. Install the Nginx template in the `http` context and keep only one `connection_upgrade` map. If merging the Caddy template into an existing configuration, retain the Cloudflare peer matching and header overrides. Keep secrets such as `containers/app.yml` and TLS private keys private. Verify the Cloudflare network ranges against [the current list](https://www.cloudflare.com/ips/), validate the chosen proxy configuration, and test the connection before making the site public.

### 4. Configure ORCID sign-in

Keep an operator shell with access to the launcher until the checks below pass. Set `DISCOURSE_DEVELOPER_EMAILS` to an address controlled by the maintainer. From the same checkout, run

```bash
sudo python3 -B forum/scripts/run_provision.py --env-file forum/.env
```

The helper reads the same literal file format as the renderer and passes six named variables to [Docker exec](https://docs.docker.com/reference/cli/docker/container/exec/). Keep the file private and out of Git. Avoid sourcing it into a shell or putting secrets in command arguments. Rerun this command when you change moderation settings.

Sign in with the maintainer's ORCID and confirm the email address. Check the linked ORCID before granting administrator access. If promotion is needed, select the existing account in the administration task.

```bash
sudo sh -ec 'cd /var/discourse && ./launcher enter app'
# Inside the container
rake admin:create
```

### 5. Install the FullMag Discourse Theme

1. Upload the synced `/var/discourse/shared/standalone/fullmag/theme/fullmag-discourse-theme.zip` in **Admin → Customize → Themes → Install → From your device**. Alternatively, create the archive from the checkout with `python3 -B forum/scripts/package_theme.py --output-zip /tmp/fullmag-discourse-theme.zip`.
2. Set **FullMag Research Theme** as the default theme.
3. Set **FullMag Light** and **FullMag Dark** on the [theme settings page](https://meta.discourse.org/t/improved-dark-and-light-mode-handling/376662). Enable the interface color selector in the header or sidebar.
4. The theme initializer `javascripts/discourse/api-initializers/fullmag-color.js` synchronizes the shared cookie with Discourse's color service.

### 6. End-to-End Verification Checklist (Required Before Website Cutover)

1. Confirm `curl -fsS https://forum.fullmag.mzelent.pl/srv/status` returns `ok`.
2. Open an incognito window:
   - Verify public browsing of categories and posts works without logging in.
   - Click **Log In**: confirm **only** `Sign in with ORCID` is offered (no username/password form).
   - Sign in with a real ORCID account; verify the one-time email verification completes, the read-only `ORCID iD` field is populated, and the clickable ORCID badge (`https://orcid.org/0000-...`) appears on posts and user cards.
   - Create a test post with inline/block LaTeX (`$M_s$`, `$$\partial_t \mathbf{m}$$`) and a Python fenced code block; verify both render cleanly without external CDN errors.
   - Toggle light/dark mode on the forum, website and docs. Verify that `__Secure-fullmag-theme` is respected across subdomains and that the forum toggle uses Discourse’s color service.

### 7. Public Website & Documentation Cutover

Once Step 6 passes:

1. Set the GitHub repository variable `FULLMAG_FORUM_URL` to `https://forum.fullmag.mzelent.pl`.
2. Run **Public website** on `master` with `deploy=true` and `forum_state=auto` (or `live`). The workflow checks the forum status before publishing live links.
3. Re-run **Public documentation** to publish the shared header and footer links and tutorial callouts.

## Operations: Moderation, Backups, and Emergency Recovery

- **Require moderator approval for new Tutorials later:** Set `REQUIRE_TUTORIAL_APPROVAL=true` and re-run `sudo python3 -B forum/scripts/run_provision.py --env-file forum/.env` (or toggle `Require moderator approval of all new topics` in Category Settings → Security for *Tutorials & Workflows*).
- **Enable Discourse Embed under docs tutorials later:** Set `ENABLE_DOCS_EMBED=true` and re-run `sudo python3 -B forum/scripts/run_provision.py --env-file forum/.env`.
- **Enable bundled AI moderation:** Set `ENABLE_AI_MODERATION=true`, rerun the provisioning helper and configure the provider in Discourse Admin.
- **Disable AI or docs embed:** Set the corresponding flag to `false` and rerun the helper.
- **Upgrades:** Re-sync `forum/scripts/sync_forum_assets.sh`, review the launcher update, then run `sudo sh -ec 'cd /var/discourse && git pull --ff-only && ./launcher rebuild app'`.
- **Backups:** Enable automatic daily backups in Discourse Admin → Backups (local or S3/Cloudflare R2) and test restores periodically.
- **Emergency admin recovery (if ORCID is temporarily unreachable):**
  ```bash
  sudo sh -ec 'cd /var/discourse && ./launcher enter app'
  rails c -e production
  # Temporarily allow local login for recovery, or generate a one-time login link:
  # SiteSetting.enable_local_logins = true
  ```
  Re-run the provisioning helper immediately afterward to restore `enable_local_logins = false`.

## Offline Validation Tests

```bash
python3 -B -m unittest discover -s forum/tests -p 'test_*.py' -v
ruby -c forum/plugins/discourse-fullmag-orcid/plugin.rb
ruby -c forum/scripts/provision.rb
ruby -c forum/plugins/discourse-fullmag-orcid/lib/fullmag_orcid/identifier.rb
bash -n forum/scripts/sync_forum_assets.sh
for test in forum/tests/test_*.rb; do ruby "$test"; done
```
