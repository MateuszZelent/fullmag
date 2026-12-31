# FullMag Community Forum (Self-Hosted Discourse + ORCID-Only OIDC)

This directory contains the versioned deployment configuration, ORCID verification plugin, FullMag visual theme, provisioning script, and contract tests for `https://forum.fullmag.mzelent.pl`.

The public homepage (`https://fullmag.mzelent.pl`) stays static-only on Cloudflare Workers Static Assets, and the public documentation (`https://docs.fullmag.mzelent.pl`) stays on GitHub Pages. Discourse runs in Docker on a dedicated Linux VM/VPS and shares the light/dark `__Secure-fullmag-theme` cookie across `.fullmag.mzelent.pl`.

## Architecture & Policies

- **Engine:** Official [Discourse](https://www.discourse.org/) (`discourse_docker`) with `discourse-math` (KaTeX, zero external math CDN), `discourse-solved`, and local plugin `discourse-fullmag-orcid`.
- **Authentication:** Exclusively **ORCID OpenID Connect** via Discourse's built-in core OIDC authenticator (`https://orcid.org/.well-known/openid-configuration`, `scope: openid`). Local password logins, email magic-link logins, and third-party social logins are disabled.
  - Because ORCID Public API does not expose private researcher emails by default, first-time sign-in prompts the researcher once for a notification email address, while binding the account permanently to their verified ORCID iD (`sub`).
  - `openid_connect_match_by_email` and `openid_connect_allow_association_change` are forced to `false` so accounts cannot be hijacked by email or detached from ORCID.
  - `discourse-fullmag-orcid` validates the ORCID iD format and ISO 7064 (Mod 11-2) check digit, stores it in a read-only `ORCID iD` user field, and displays a clickable `https://orcid.org/0000-...` badge on posts, user cards, and profiles.
- **Access & Moderation:** Public to read (search-engine indexable and linkable from papers/docs); ORCID sign-in required to post, reply, or vote. At launch, all ORCID-authenticated researchers can publish in *Tutorials & Workflows*, *Questions & Problems*, *Ideas & Roadmap*, and *Showcase & Publications*, with standard Discourse moderation tools and a one-flag toggle (`REQUIRE_TUTORIAL_APPROVAL=true`) to switch *Tutorials & Workflows* to pre-publication moderator approval later. Optional AI moderation (`discourse-ai`) can be enabled at container build time via `--enable-ai-plugin`.

## Prerequisites

1. **Linux VM / VPS:** 64-bit Ubuntu 22.04/24.04 LTS or Debian 12, 2–4 GB RAM (4 GB recommended), 2+ vCPU, 25+ GB SSD, Docker Engine installed.
2. **Transactional SMTP relay:** Required by Discourse for one-time email verification and reply notifications (e.g., university SMTP relay, Brevo, Amazon SES, or Mailgun) with SPF/DKIM/DMARC configured for `forum.fullmag.mzelent.pl`.
3. **ORCID Public API client (free):**
   - Sign in to your ORCID account and open [ORCID Developer Tools](https://orcid.org/developer-tools) (or [ORCID Sandbox](https://sandbox.orcid.org/developer-tools) for staging).
   - Register a Public API application:
     - **Application name:** `FullMag Community Forum`
     - **Website URL:** `https://forum.fullmag.mzelent.pl`
     - **Redirect URI:** `https://forum.fullmag.mzelent.pl/auth/oidc/callback`
   - Record the generated `Client ID` (`APP-...`) and `Client Secret`.
4. **Cloudflare DNS & TLS:**
   - Add an `A` / `AAAA` record for `forum.fullmag.mzelent.pl` pointing to the VM (Proxied / orange cloud).
   - Set Cloudflare **SSL/TLS encryption mode** for `forum.fullmag.mzelent.pl` to **Full (strict)**.
   - Disable **Rocket Loader** (it breaks Discourse's Ember/Glimmer bundle) and keep **WebSockets** enabled.
   - Generate a **Cloudflare Origin CA Certificate** (15-year validity) covering `forum.fullmag.mzelent.pl`, and save it on the VM:
     - Standalone mode: `/var/discourse/shared/standalone/ssl/ssl.crt` and `/var/discourse/shared/standalone/ssl/ssl.key` (`chmod 600 ssl.key`).
     - Reverse-proxy mode: `/etc/ssl/fullmag-forum/ssl.crt` and `/etc/ssl/fullmag-forum/ssl.key`.

## Deployment Runbook

### 1. Clone `discourse_docker` and sync FullMag forum assets

On the target Linux VM:

```bash
sudo mkdir -p /var/discourse
sudo git clone https://github.com/discourse/discourse_docker.git /var/discourse
sudo chmod 700 /var/discourse

# Sync versioned plugin, manifest, theme, and provisioning script from this checkout
sudo bash forum/scripts/sync_forum_assets.sh /var/discourse/shared/standalone/fullmag
```

### 2. Prepare `.env` and render `containers/app.yml`

```bash
cp forum/.env.example forum/.env
chmod 600 forum/.env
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

To include optional AI moderation (`discourse-ai`), pass `--enable-ai-plugin` to `render_app_yml.py`.

### 3. Bootstrap and start Discourse

```bash
cd /var/discourse
sudo ./launcher bootstrap app
sudo ./launcher start app
```

Verify container health before configuring ORCID:

```bash
curl --fail --silent https://forum.fullmag.mzelent.pl/srv/status
# Expected output: ok
```

### 4. Bootstrap initial admin account, then apply ORCID-only provisioning

Create the initial maintainer admin account before disabling local logins (or sign in first with ORCID using the email listed in `DISCOURSE_DEVELOPER_EMAILS`):

```bash
# Option 1 (recommended): Run provisioning first, then sign in with ORCID as the maintainer
set -a && source forum/.env && set +a
sudo docker exec \
  -e ORCID_ENV="${ORCID_ENV}" \
  -e ORCID_CLIENT_ID="${ORCID_CLIENT_ID}" \
  -e ORCID_CLIENT_SECRET="${ORCID_CLIENT_SECRET}" \
  -e REQUIRE_TUTORIAL_APPROVAL="${REQUIRE_TUTORIAL_APPROVAL:-false}" \
  -e ENABLE_DOCS_EMBED="${ENABLE_DOCS_EMBED:-false}" \
  app su discourse -c 'bundle exec rails runner /shared/fullmag/scripts/provision.rb'
```

After the maintainer signs in once via ORCID, promote them to admin if Discourse did not auto-grant admin from `DISCOURSE_DEVELOPER_EMAILS`:

```bash
cd /var/discourse
sudo ./launcher enter app
rake admin:create
```

### 5. Install the FullMag Discourse Theme

1. Package or import `forum/theme/fullmag-discourse-theme/` in **Admin → Customize → Themes → Install → From your device** (or zip the directory: `zip -r fullmag-discourse-theme.zip .` inside `forum/theme/fullmag-discourse-theme/`).
2. Set **FullMag Research Theme** as the default theme.
3. Configure **FullMag Light** as the default color scheme and **FullMag Dark** as the dark mode color scheme (`default_dark_mode_color_scheme_id`).

### 6. End-to-End Verification Checklist (Required Before Website Cutover)

1. Confirm `curl -fsS https://forum.fullmag.mzelent.pl/srv/status` returns `ok`.
2. Open an incognito window:
   - Verify public browsing of categories and posts works without logging in.
   - Click **Log In**: confirm **only** `Sign in with ORCID` is offered (no username/password form).
   - Sign in with a real ORCID account; verify the one-time email verification completes, the read-only `ORCID iD` field is populated, and the clickable ORCID badge (`https://orcid.org/0000-...`) appears on posts and user cards.
   - Create a test post with inline/block LaTeX (`$M_s$`, `$$\partial_t \mathbf{m}$$`) and a Python fenced code block; verify both render cleanly without external CDN errors.
   - Verify toggling dark/light theme on `fullmag.mzelent.pl` sets `__Secure-fullmag-theme` and is respected across subdomains.

### 7. Public Website & Documentation Cutover

Once Step 6 passes:

1. **Main website (`fullmag.mzelent.pl`):** Run the GitHub Actions **Public website** workflow on `master` with `deploy=true` and `enable_forum=true`. The workflow verifies `https://forum.fullmag.mzelent.pl/srv/status` before publishing the live `Forum` links, `#community` homepage section, and updated `#forum` GDPR disclosures in `privacy.html`.
2. **Sphinx documentation (`docs.fullmag.mzelent.pl`):** Set the GitHub repository variable `FULLMAG_FORUM_URL` to `https://forum.fullmag.mzelent.pl` and re-run **Public documentation** to enable the shared header `Forum` link, footer link, and static tutorial "Discuss on Forum" callouts.

## Operations: Moderation, Backups, and Emergency Recovery

- **Require moderator approval for new Tutorials later:** Set `REQUIRE_TUTORIAL_APPROVAL=true` and re-run `provision.rb` (or toggle `Require moderator approval of all new topics` in Category Settings → Security for *Tutorials & Workflows*).
- **Enable Discourse Embed under docs tutorials later:** Set `ENABLE_DOCS_EMBED=true` and re-run `provision.rb`.
- **Upgrades:** Re-sync `forum/scripts/sync_forum_assets.sh`, then run `cd /var/discourse && git pull && sudo ./launcher rebuild app`.
- **Backups:** Enable automatic daily backups in Discourse Admin → Backups (local or S3/Cloudflare R2) and test restores periodically.
- **Emergency admin recovery (if ORCID is temporarily unreachable):**
  ```bash
  cd /var/discourse
  sudo ./launcher enter app
  rails c -e production
  # Temporarily allow local login for recovery, or generate a one-time login link:
  # SiteSetting.enable_local_logins = true
  ```
  Re-run `provision.rb` immediately afterward to restore `enable_local_logins = false`.

## Offline Validation Tests

```bash
python3 -B -m unittest discover -s forum/tests -p 'test_*.py' -v
ruby -c forum/plugins/discourse-fullmag-orcid/plugin.rb
ruby -c forum/scripts/provision.rb
ruby forum/tests/test_orcid_plugin.rb
```
