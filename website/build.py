#!/usr/bin/env python3
"""Package the public website from versioned FullMag sources."""

from __future__ import annotations

import argparse
from html import escape
import json
import os
import re
import shutil
from pathlib import Path


WEBSITE = Path(__file__).resolve().parent
ROOT = WEBSITE.parent
LEGACY_DOCS = "https://fullmag.mzelent.pl"
CURRENT_DOCS = "https://docs.fullmag.mzelent.pl"
CURRENT_FORUM = "https://forum.fullmag.mzelent.pl"
FORUM_STATES = ("hidden", "live")
FORUM_MANIFEST = ROOT / "forum/config/forum-manifest.json"
DOCS = ROOT / "public_docs/site"
UI = DOCS / "_static/images/ui"
FONTS = ROOT / "apps/control-room/public/fonts"
TUTORIALS = DOCS / "_static/images/tutorials"
CRYSTAL = TUTORIALS / "control-room-magnonic-crystal-fmr"
ASSETS = {
    "fullmag-theme-preference.js": DOCS / "_static/fullmag-theme-preference.js",
    "CITATION.bib": ROOT / "CITATION.bib",
    "logo.png": ROOT / "apps/desktop/src-tauri/icons/icon.png",
    "logo.svg": ROOT / "apps/control-room/public/brand/fullmag-favicon.svg",
    "logo-mark.svg": ROOT / "apps/control-room/public/brand/fullmag-logo-vector.svg",
    "favicon.svg": ROOT / "apps/control-room/public/brand/fullmag-favicon.svg",
    "favicon.ico": ROOT / "apps/control-room/public/favicon.ico",
    "inter.woff2": FONTS / "InterVariable-v4.1.woff2",
    "LICENSE-Inter-OFL.txt": FONTS / "LICENSE-Inter-OFL.txt",
    "workspace.png": CRYSTAL / "c06-fem-eigen-mode-3d.png",
    "mesh.png": CRYSTAL / "b04-fem-shared-domain-mesh.png",
    "spectrum.png": CRYSTAL / "b08-fem-analyze-fmr-spectrum.png",
    "eigenmode.png": UI / "viewport-3d-eigenmode-spatial-profile.png",
    "dispersion.png": TUTORIALS / "control-room-spin-wave-dispersion/13-dispersion-skf-2d.png",
    "hysteresis.png": UI / "charts-hysteresis-loop-playback.png",
    "antidot-data.json": DOCS / "_static/data/mc-fmr-tutorial-data.json",
    "fege-trajectory.png": DOCS / "_static/tutorials/skyrmion-fege/trajectory.png",
    "fdm-benchmark.csv": ROOT / "benchmarks/mumax3-fdm-fem/benchmark_summary.csv",
}


def _render_forum_nav(forum_url: str) -> str:
    return (
        f'\n          <a href="{forum_url}/"\n'
        '            >Forum\n'
        '            <svg class="icon up" aria-hidden="true">\n'
        '              <use href="#icon-up"></use></svg\n'
        '          ></a>'
    )


def _render_forum_home_section(forum_url: str) -> str:
    manifest = json.loads(FORUM_MANIFEST.read_text(encoding="utf-8"))
    featured_slugs = ("tutorials", "questions", "ideas", "showcase")
    by_slug = {entry["slug"]: entry for entry in manifest["categories"]}
    cards: list[str] = []
    for slug in featured_slugs:
        entry = by_slug[slug]
        name = escape(entry["name"])
        description = escape(entry["description"])
        cards.append(
            f'            <a class="community-card" href="{forum_url}/c/{slug}">\n'
            f'              <span class="community-card__title">\n'
            f'                <span>{name}</span>\n'
            '                <svg class="icon up" aria-hidden="true">\n'
            '                  <use href="#icon-up"></use></svg\n'
            '                >\n'
            '              </span>\n'
            f'              <p>{description}</p>\n'
            '            </a>'
        )
    cards_html = "\n".join(cards)
    return (
        '\n      <section class="community-section" id="community" aria-labelledby="community-title">\n'
        '        <div class="shell section">\n'
        '          <div class="community-head">\n'
        '            <div>\n'
        '              <div class="eyebrow">Community forum</div>\n'
        '              <h2 id="community-title">Discuss tutorials, physics models and solver workflows</h2>\n'
        '              <p>\n'
        '                Browse tutorials, troubleshooting threads and roadmap discussions\n'
        '                without an account. Sign in with ORCID to publish tutorials,\n'
        '                comment and collaborate with other micromagnetics researchers.\n'
        '              </p>\n'
        '            </div>\n'
        '            <aside class="community-orcid" aria-label="ORCID researcher sign-in">\n'
        '              <div class="community-orcid__badge">\n'
        '                <span class="community-orcid__dot" aria-hidden="true"></span>\n'
        '                ORCID-only researcher sign-in\n'
        '              </div>\n'
        '              <p>\n'
        '                Powered by Discourse with OpenID Connect bound to ORCID iD.\n'
        '                Public to read, open posting for authenticated researchers, with\n'
        '                moderation controls and LaTeX equation support.\n'
        '              </p>\n'
        '            </aside>\n'
        '          </div>\n'
        '          <div class="community-grid">\n'
        f'{cards_html}\n'
        '          </div>\n'
        '          <div class="community-actions">\n'
        f'            <a class="button" href="{forum_url}/"\n'
        '              >Open the forum\n'
        '              <svg class="icon up" aria-hidden="true">\n'
        '                <use href="#icon-up"></use></svg\n'
        '            ></a>\n'
        '            <a class="text-link" href="privacy.html#forum"\n'
        '              >ORCID sign-in &amp; privacy\n'
        '              <svg class="icon arrow" aria-hidden="true">\n'
        '                <use href="#icon-arrow"></use></svg\n'
        '            ></a>\n'
        '          </div>\n'
        '        </div>\n'
        '      </section>'
    )


def _forum_replacements(forum_state: str, forum_url: str) -> dict[str, str]:
    if forum_state == "hidden":
        return {
            "@@FORUM_NAV@@": "",
            "@@FORUM_FOOTER_LINK@@": "",
            "@@FORUM_404_LINK@@": "",
            "@@FORUM_HOME_SECTION@@": "",
            "@@PRIVACY_UPDATED_ISO@@": "2026-12-22",
            "@@PRIVACY_UPDATED_HUMAN@@": "22 December 2026",
            "@@PRIVACY_META_DESC@@": (
                "How the FullMag project website and documentation use personal data, "
                "cookies and external services, and how you can manage your choices."
            ),
            "@@PRIVACY_HERO_LEAD@@": (
                "How the FullMag public website and documentation handle your information "
                "and how you can control your preferences."
            ),
            "@@FORUM_PRIVACY_NAV@@": "",
            "@@FORUM_PRIVACY_SCOPE@@": ' and <a href="https://docs.fullmag.mzelent.pl/">docs.fullmag.mzelent.pl</a>',
            "@@FORUM_PRIVACY_ACCOUNT_SUMMARY@@": (
                "The website presents the project and its documentation. It has no user registration, "
                "checkout, contact form or advertising tags. The interactive scientific illustrations run in your browser."
            ),
            "@@FORUM_PRIVACY_SECTION@@": "",
            "@@FORUM_PRIVACY_PROVIDERS@@": "",
            "@@FORUM_PRIVACY_TRANSFERS@@": (
                "Cloudflare and GitHub describe their use of the EU–US Data Privacy Framework where it applies, "
                "and the European Commission's standard contractual clauses and other safeguards for restricted transfers."
            ),
            "@@FORUM_PRIVACY_RETENTION@@": "The project site itself has no visitor account database.",
            "@@FORUM_PRIVACY_THEME_COOKIE@@": (
                "Shared by the website and documentation, stored for up to one year. Remembers the light, "
                "dark or system theme you explicitly select, so the appearance follows you between the two sites."
            ),
            "@@FORUM_PRIVACY_COOKIES@@": "",
            "@@FORUM_PRIVACY_TERMS@@": (
                "FullMag is an open-source research project. This public site provides information, "
                "scientific documentation, browser demonstrations and links to the project's software and publications. "
                "Access is free and does not require an account or a contract for paid services."
            ),
        }

    return {
        "@@FORUM_NAV@@": _render_forum_nav(forum_url),
        "@@FORUM_FOOTER_LINK@@": f'<a href="{forum_url}/">Community forum ↗</a>',
        "@@FORUM_404_LINK@@": f'<a class="text-link" href="{forum_url}/">Forum ↗</a>',
        "@@FORUM_HOME_SECTION@@": _render_forum_home_section(forum_url),
        "@@PRIVACY_UPDATED_ISO@@": "2026-12-31",
        "@@PRIVACY_UPDATED_HUMAN@@": "31 December 2026",
        "@@PRIVACY_META_DESC@@": (
            "How the FullMag website, documentation and ORCID community forum use personal data, "
            "cookies and external services, and how you can manage your choices."
        ),
        "@@PRIVACY_HERO_LEAD@@": (
            "How the FullMag public website, documentation and community forum handle your information "
            "and how you can control your preferences."
        ),
        "@@FORUM_PRIVACY_NAV@@": '\n          <a href="#forum">Community forum &amp; ORCID</a>',
        "@@FORUM_PRIVACY_SCOPE@@": (
            ', <a href="https://docs.fullmag.mzelent.pl/">docs.fullmag.mzelent.pl</a> and '
            f'<a href="{forum_url}/">forum.fullmag.mzelent.pl</a>'
        ),
        "@@FORUM_PRIVACY_ACCOUNT_SUMMARY@@": (
            "The main website and documentation have no checkout, contact form or advertising tags, "
            "and their interactive scientific illustrations run in your browser. The separate community forum at "
            f'<a href="{forum_url}/">forum.fullmag.mzelent.pl</a> is public to read without an account and '
            'uses researcher sign-in via ORCID for posting and moderation, as described in '
            '<a href="#forum">section 2a (Community forum &amp; ORCID)</a> below.'
        ),
        "@@FORUM_PRIVACY_SECTION@@": (
            '\n          <section id="forum">\n'
            '            <h2>2a. Community forum &amp; ORCID sign-in</h2>\n'
            '            <p>The FullMag community forum at '
            f'<a href="{forum_url}/">forum.fullmag.mzelent.pl</a> runs on self-hosted Discourse. '
            'Public categories can be read without signing in. Creating topics, posting tutorials, commenting and voting require authentication via ORCID OpenID Connect; local password sign-up is disabled.</p>\n'
            '            <dl>\n'
            '              <dt>ORCID identity verification</dt>\n'
            '              <dd>When you sign in, ORCID verifies your researcher identifier (ORCID iD, OIDC <code>sub</code> claim) and any public display name you share. Your verified ORCID iD is stored in a read-only profile field and shown as a link to your ORCID profile alongside your public forum posts so discussions remain attributable to verified researchers.</dd>\n'
            '              <dt>Notification email address</dt>\n'
            '              <dd>Because the ORCID Public API does not share private email addresses by default, first-time forum sign-in asks you once for an email address for account activation, reply notifications and moderation notices. Your email address is not shown publicly on forum posts.</dd>\n'
            '              <dt>Public posts and moderation</dt>\n'
            '              <dd>Tutorials, questions, ideas, replies and attachments you submit in public categories are visible to anyone and indexable by search engines. Moderators may review, edit, move or hide posts to uphold scientific quality and prevent abuse.</dd>\n'
            '              <dt>Legal basis</dt>\n'
            '              <dd>Forum account and contribution data are processed to provide the community forum you choose to use (Article 6(1)(b) GDPR) and for the maintainer\'s legitimate interest in verifying researcher identity, moderating discussions and protecting the forum against spam and misuse (Article 6(1)(f) GDPR).</dd>\n'
            '            </dl>\n'
            '          </section>'
        ),
        "@@FORUM_PRIVACY_PROVIDERS@@": (
            '\n              <li><strong>ORCID, Inc.</strong> (United States) provides OpenID Connect authentication for researcher sign-in on <code>forum.fullmag.mzelent.pl</code>. See the <a href="https://info.orcid.org/privacy-policy/">ORCID privacy policy</a>.</li>'
            '\n              <li><strong>Self-hosted forum infrastructure &amp; transactional SMTP relay</strong> operated for FullMag store the Discourse database, forum attachments and deliver account activation and reply notifications for <code>forum.fullmag.mzelent.pl</code> (specific infrastructure/SMTP processor details are available on request from the controller).</li>'
        ),
        "@@FORUM_PRIVACY_TRANSFERS@@": (
            "Cloudflare, GitHub and ORCID, Inc. process technical or authentication data in the United States and "
            "describe their use of the EU–US Data Privacy Framework where applicable, European Commission standard "
            "contractual clauses and other transfer safeguards (and the same applies if a non-EEA SMTP relay is used)."
        ),
        "@@FORUM_PRIVACY_RETENTION@@": (
            "The main website and documentation have no visitor account database. On the community forum, "
            "account records, verified ORCID identifiers and public contributions are retained while your account "
            "remains active or as long as public technical threads remain part of the community archive; you can "
            "request account anonymization or erasure via the contact email above."
        ),
        "@@FORUM_PRIVACY_THEME_COOKIE@@": (
            "Shared by the website, documentation and community forum, stored for up to one year. Remembers the "
            "light, dark or system theme you explicitly select, so the appearance follows you across all three sites."
        ),
        "@@FORUM_PRIVACY_COOKIES@@": (
            '\n              <dt><code>_t</code> and <code>_forum_session</code> (forum cookies)</dt>'
            '\n              <dd>Set only on <code>forum.fullmag.mzelent.pl</code> when you interact with or sign in to Discourse. <code>_t</code> (stored for up to 60 days while signed in) keeps your authenticated ORCID session active; <code>_forum_session</code> (browser session cookie) provides CSRF and session state protection. Both are strictly necessary for forum sign-in and security.</dd>'
        ),
        "@@FORUM_PRIVACY_TERMS@@": (
            "FullMag is an open-source research project. The public website, documentation and public forum categories "
            "are free to read without an account or contract for paid services. Posting tutorials, comments or topics "
            "on <code>forum.fullmag.mzelent.pl</code> requires signing in with your own ORCID account; by posting "
            "public contributions you grant FullMag and readers permission to display and share them as part of the "
            "public scientific archive, and you agree to respect moderation decisions and refrain from spam, "
            "impersonation or unlawful content."
        ),
    }


def build(
    output: Path,
    docs_base: str,
    forum_state: str = "hidden",
    forum_url: str = CURRENT_FORUM,
) -> None:
    if docs_base not in (CURRENT_DOCS, LEGACY_DOCS):
        raise ValueError(f"Unsupported FullMag documentation origin: {docs_base}")
    if forum_state not in FORUM_STATES:
        raise ValueError(f"Unsupported FullMag forum state: {forum_state}")
    if forum_url != CURRENT_FORUM:
        raise ValueError(f"Unsupported FullMag forum origin: {forum_url}")
    if output.exists() and any(output.iterdir()):
        raise ValueError(f"Output directory must be empty: {output}")
    output.mkdir(parents=True, exist_ok=True)
    shutil.copytree(WEBSITE / "site", output, dirs_exist_ok=True)
    shutil.copyfile(
        ROOT / "apps/control-room/public/brand/hybrid-assembly-renderer.mjs",
        output / "intro-renderer.mjs",
    )
    theme_head = (WEBSITE / "theme-head.html").read_text(encoding="utf-8")
    header = (WEBSITE / "header.html").read_text(encoding="utf-8")
    footer = (WEBSITE / "footer.html").read_text(encoding="utf-8")
    bibtex = ASSETS["CITATION.bib"].read_text(encoding="utf-8")
    forum_tokens = _forum_replacements(forum_state, forum_url)
    for page in output.glob("*.html"):
        html = page.read_text(encoding="utf-8")
        html = html.replace("@@THEME_HEAD@@", theme_head)
        html = html.replace("@@THEME_CSS@@", "/theme.css" if page.name == "404.html" else "theme.css")
        theme_script = "assets/fullmag-theme-preference.js"
        html = html.replace("@@THEME_SCRIPT@@", "/" + theme_script if page.name == "404.html" else theme_script)
        asset_prefix = "/" if page.name == "404.html" else ""
        html = html.replace("@@PRIVACY_CSS@@", asset_prefix + "privacy.css")
        html = html.replace("@@PRIVACY_SCRIPT@@", asset_prefix + "privacy-preferences.js")
        html = html.replace("@@HEADER@@", header).replace("@@FOOTER@@", footer)
        for token, replacement in forum_tokens.items():
            html = html.replace(token, replacement)
        html = html.replace("@@HOME@@", "" if page.name == "index.html" else "./")
        html = html.replace("@@AUTHORS_CURRENT@@", "page" if page.name == "authors.html" else "false")
        html = html.replace("@@AUTHORS_URL@@", "authors.html").replace("@@BRAND_LOGO@@", "assets/logo.svg")
        html = html.replace("@@DOCS_LINK@@", docs_base + "/").replace("@@DOCS_CURRENT@@", "false")
        html = html.replace("@@DOCS_BASE@@", docs_base).replace("@@BIBTEX@@", escape(bibtex))
        page.write_text(html, encoding="utf-8")
    assets = output / "assets"
    assets.mkdir()
    for name, source in ASSETS.items():
        shutil.copyfile(source, assets / name)
    acknowledgements = (DOCS / "acknowledgements/index.md").read_text(encoding="utf-8")
    emblem = re.search(r'<svg viewBox="0 0 54 36".*?</svg>', acknowledgements, re.DOTALL)
    if emblem is None:
        raise ValueError("European Union emblem missing from canonical acknowledgements")
    (assets / "eu-emblem.svg").write_text(emblem.group(), encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=WEBSITE / "dist")
    parser.add_argument("--docs-base", choices=[CURRENT_DOCS, LEGACY_DOCS], default=CURRENT_DOCS)
    parser.add_argument(
        "--forum-state",
        choices=list(FORUM_STATES),
        default=os.environ.get("FULLMAG_FORUM_STATE", "hidden"),
    )
    parser.add_argument("--forum-url", choices=[CURRENT_FORUM], default=CURRENT_FORUM)
    args = parser.parse_args()
    build(args.output, args.docs_base, forum_state=args.forum_state, forum_url=args.forum_url)


if __name__ == "__main__":
    main()
