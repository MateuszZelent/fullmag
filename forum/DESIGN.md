# Specyfikacja projektowa: Forum społecznościowe FullMag na silniku Discourse z uwierzytelnianiem ORCID

- **Data:** 2026-12-31
- **Status:** Zatwierdzony kierunek (Podejście A — self-hosted Discourse w Dockerze + etapowy cutover witryny i dokumentacji)
- **Domena docelowa forum:** `https://forum.fullmag.mzelent.pl`
- **Powiązane domeny publiczne:** `https://fullmag.mzelent.pl` (Cloudflare Workers Static Assets), `https://docs.fullmag.mzelent.pl` (GitHub Pages / Sphinx)

---

## 1. Cel i uzasadnienie

FullMag potrzebuje dedykowanego forum dla społeczności naukowej zajmującej się mikromagnetyzmem obliczeniowym — miejsca do publikowania i omawiania tutoriali, zadawania pytań i rozwiązywania problemów numerycznych/konfiguracyjnych, zgłaszania pomysłów na rozwój solverów oraz dzielenia się publikacjami i wynikami.

Kluczowym wymaganiem produktu jest **logowanie ograniczone wyłącznie do ORCID**, dzięki czemu każdy aktywny autor dyskusji lub tutoriala ma zweryfikowaną tożsamość naukową (ORCID iD), a forum pozostaje wolne od anonimowego spamu i fałszywych kont.

---

## 2. Cele, nie-cele i anty-cele

### Cele
1. **Dojrzały, znany silnik forum dla nauki:** Self-hosted **Discourse** w Dockerze (`discourse_docker`), z natywną obsługą wzorów matematycznych (`discourse-math`), bloków kodu (`python`, `cpp`, `rust`, `bash`, `yaml`, `cmake`), rozwiązań wątków Q&A (`discourse-solved`), załączników, pełnotekstowej wyszukiwarki, powiadomień oraz rozbudowanej moderacji.
2. **Wyłączne logowanie ORCID (OIDC):** Wykorzystanie wbudowanego w rdzeń Discourse OpenID Connect z dokumentem discovery ORCID (`https://orcid.org/.well-known/openid-configuration`, `scope: openid`, wariant testowy `sandbox.orcid.org`), przy wyłączeniu wszystkich pozostałych metod logowania (lokalne hasło, magic-link e-mail, Google/GitHub).
3. **Niemodyfikowalna tożsamość ORCID iD i weryfikowalny badge:** Lekki plugin Discourse (`discourse-fullmag-orcid`) zapisujący zweryfikowany identyfikator ORCID (`sub`, z walidacją formatu i sumy kontrolnej ISO 7064 Mod 11-2) w polu użytkownika tylko do odczytu oraz wyświetlający klikalny link `https://orcid.org/0000-...` na kartach profilu i przy postach.
4. **Publiczny odczyt, otwarte publikowanie na start z możliwością moderacji:** Forum jest w pełni publiczne do czytania (indeksowalne i linkowalne w dokumentacji oraz publikacjach). Na starcie każdy badacz zalogowany przez ORCID może zakładać wątki, publikować tutoriale i komentować; konfiguracja obejmuje gotowe przełączniki moderacji (w tym przejście kategorii *Tutorials & Workflows* w tryb akceptacji przed publikacją oraz opcjonalną wtyczkę `discourse-ai`).
5. **Spójność wizualna i współdzielony motyw jasny/ciemny:** Wersjonowany motyw Discourse odwzorowujący paletę z `website/site/theme.css` (czcionka Inter, jasny/ciemny motyw) i synchronizujący ciasteczko `__Secure-fullmag-theme` na domenie `.fullmag.mzelent.pl` pomiędzy `fullmag.mzelent.pl`, `docs.fullmag.mzelent.pl` i `forum.fullmag.mzelent.pl`.
6. **Bezpieczne, etapowe przełączenie (staged cutover):** Strona główna `fullmag.mzelent.pl` oraz dokumentacja `docs.fullmag.mzelent.pl` zachowują pełną poprawność bez martwych linków dopóki instancja `forum.fullmag.mzelent.pl` nie zostanie uruchomiona i zweryfikowana. Przełączenie na tryb produkcyjny odbywa się jedną flagą w workflow/buildzie po sprawdzeniu `https://forum.fullmag.mzelent.pl/srv/status`.
7. **Przejrzystość RODO / ePrivacy:** Zaktualizowana treść `website/site/privacy.html` (aktywowana wraz z trybem `live`) obejmująca `forum.fullmag.mzelent.pl`, przetwarzanie danych ORCID, adres e-mail do powiadomień, dostawcę hostingu/SMTP oraz niezbędne ciasteczka sesyjne Discourse (`_t`, `_forum_session`).

### Nie-cele
- Brak uruchamiania serwera VPS ani modyfikacji strefy DNS Cloudflare z poziomu repozytorium lub CI (operacje infrastrukturalne wykonuje operator zgodnie z runbookiem w `forum/README.md`).
- Brak osadzania ciężkiego iframe'a z komentarzami (Discourse Embed) na każdej stronie dokumentacji Sphinx na start (unikamy dodatkowych skryptów/ciasteczek pod RODO; zamiast tego stosujemy czysty, statyczny odnośnik „Discuss on Forum” na stronach tutoriali oraz opcjonalną konfigurację hosta embed w skrypcie provisioningu na przyszłość).
- Brak zamiany `fullmag.mzelent.pl` w aplikację Worker z kodem serwerowym — główna witryna pozostaje w 100% statycznym deployem Cloudflare Workers Static Assets (`website/wrangler.jsonc`).

### Anty-cele (warunki porażki)
- Wystawienie martwych linków `https://forum.fullmag.mzelent.pl/` na produkcyjnej stronie `fullmag.mzelent.pl` zanim serwer Discourse będzie działał.
- Możliwość rejestracji konta bez przejścia przez ORCID albo możliwość ręcznej podmiany/odpięcia ORCID iD przez użytkownika.
- Automatyczne dopasowywanie kont po samym adresie e-mail (`openid_connect_match_by_email: true`), które otwierałoby drogę do przejęcia konta lub niespójności z tożsamością ORCID.
- Wyciek sekretów (ORCID Client Secret, hasła SMTP, klucza prywatnego SSL) do repozytorium Git.
- Rozjazd górnego paska nawigacji (`header.html`) pomiędzy `fullmag.mzelent.pl` a `docs.fullmag.mzelent.pl` lub przepełnienie poziome nagłówka przy szerokościach 320–1920 px.

---

## 3. Ograniczenia techniczne i kontekst repozytorium

1. **`website/` (`fullmag.mzelent.pl`):** Czysto statyczna witryna pakowana przez `website/build.py` i testowana przez `website/tests/test_build.py`, `website/tests/redirects.test.mjs`, `website/tests/browser.mjs` i `website/tests/theme_sync.mjs`. Test `redirects.test.mjs` wprost egzekwuje brak skryptu Worker w `wrangler.jsonc`.
2. **Współdzielony nagłówek (`website/header.html`):** Dołączany zarówno przez `website/build.py`, jak i przez szablony Jinja2 w `public_docs/site/_templates/partials/product_header.html` oraz `public_docs/site/_templates/changes/versionchanges.html`. Test `theme_sync.mjs` porównuje `productChrome()` obu stron przez `assert.deepEqual`.
3. **Publiczne API ORCID (`scope: openid`):** Darmowe i dostępne od ręki; zwraca zweryfikowany identyfikator `sub` (ORCID iD) oraz publiczne imię/nazwisko (`given_name`, `family_name`), lecz domyślnie **nie zwraca adresu e-mail**. Ponieważ Discourse wymaga adresu e-mail przy tworzeniu konta (do powiadomień i odzyskiwania dostępu), przy pierwszym logowaniu Discourse wyświetla modal dokończenia rejestracji z prośbą o jednorazowe podanie i potwierdzenie adresu e-mail, a wszystkie kolejne logowania wiążą się bezpośrednio po `provider_uid = sub` (ORCID iD).
4. **Cloudflare Proxy + Discourse:** Wymaga trybu SSL/TLS **Full (strict)** (z certyfikatem Cloudflare Origin CA w `/shared/ssl/ssl.crt` i `/shared/ssl/ssl.key` lub zewnętrznym reverse proxy), włączonych **WebSockets**, wyłączonego **Rocket Loader** oraz szablonu `templates/cloudflare.template.yml`, aby Discourse widział rzeczywiste adresy IP klientów (`CF-Connecting-IP`).

---

## 4. Rozważone podejścia

| Podejście | Ocena | Powód wyboru / odrzucenia |
|---|---|---|
| **A. Self-hosted Discourse w Dockerze na `forum.fullmag.mzelent.pl` + integracja `website/` i `public_docs/`** | **Wybrane** | Spełnia w 100% wymóg znanego silnika naukowego i wyłącznego logowania ORCID (OIDC wbudowany w rdzeń Discourse), obsługuje LaTeX, kod, załączniki, rozwiązywanie Q&A i moderację; pozostawia `fullmag.mzelent.pl` jako statyczny zasób Cloudflare. |
| **B. Własne lekkie forum na Cloudflare Workers + D1** | Odrzucone | Darmowe i bezserwerowe (0 zł), ale wymagałoby napisania i długofalowego utrzymywania własnego silnika forum zamiast znanego, sprawdzonego narzędzia. |
| **C. GitHub Discussions / Giscus lub darmowy hosting zarządzany Discourse** | Odrzucone | GitHub Discussions wymaga konta GitHub (brak ORCID-only); darmowy plan zarządzany Discourse nie udostępnia własnego OpenID Connect (ORCID). |

---

## 5. Architektura wdrożenia

### 5.1. Pakiet wdrożeniowy `forum/`
```text
forum/
├── README.md                                  # Kompletny runbook wdrożeniowy, Cloudflare, ORCID, backup, cutover
├── .env.example                               # Szablon zmiennych środowiskowych operatora (bez sekretów)
├── config/
│   ├── forum-manifest.json                    # Kanoniczna definicja domeny, kategorii, ustawień OIDC i wtyczek
│   ├── app.standalone.yml.tmpl                # Szablon discourse_docker (80/443 + Cloudflare Origin SSL)
│   ├── app.reverse-proxy.yml.tmpl             # Szablon discourse_docker (unix socket za istniejącym proxy)
│   ├── nginx-reverse-proxy.conf.tmpl          # Przykładowa konfiguracja Nginx + WebSockets + real_ip Cloudflare
│   └── Caddyfile.tmpl                         # Przykładowa konfiguracja Caddy
├── plugins/
│   └── discourse-fullmag-orcid/               # Lekki plugin: walidacja ORCID ISO 7064, pole RO, badge i etykiety
│       ├── plugin.rb
│       ├── lib/fullmag_orcid/identifier.rb
│       ├── config/
│       │   ├── settings.yml
│       │   └── locales/{client.en.yml, server.en.yml}
│       └── assets/
│           ├── javascripts/discourse/{api-initializers,components,connectors}/
│           └── stylesheets/fullmag-orcid.scss
├── theme/
│   └── fullmag-discourse-theme/               # Komponent motywu Discourse spójny z website/ i public_docs/
│       ├── about.json                         # Paleta FullMag Light/Dark + self-hosted Inter + logo FullMag
│       ├── common/{head_tag.html, header.html, footer.html, common.scss, color_definitions.scss}
│       └── locales/en.yml
├── scripts/
│   ├── render_app_yml.py                      # Generator i walidator containers/app.yml z .env (fail-closed, 0600)
│   ├── package_theme.py                       # Pakowanie motywu Discourse (.zip) z kanonicznym fontem Inter i logo
│   ├── sync_forum_assets.sh                   # Synchronizacja pluginu, motywu i skryptów na host Discourse
│   └── provision.rb                           # Idempotentny skrypt rails runner konfigurujący OIDC, kategorie i polityki
└── tests/
    ├── test_forum_package.py                  # Testy generatora app.yml, manifestu, szablonów, JSON/YAML i sekretów
    └── test_orcid_plugin.rb                   # Testy jednostkowe walidatora ORCID ISO 7064 Mod 11-2 i ekstrakcji sub
```

#### Kluczowe decyzje techniczne w `forum/`
- **Polityka ORCID w `provision.rb`:**
  - `openid_connect_enabled = true`, `openid_connect_discovery_document = https://orcid.org/.well-known/openid-configuration` (lub `sandbox.orcid.org` w trybie testowym), `openid_connect_authorize_scope = "openid"`, `openid_connect_token_scope = "openid"`.
  - `openid_connect_match_by_email = false`, `openid_connect_allow_association_change = false`, `openid_connect_overrides_email = false`.
  - `enable_local_logins = false`, `enable_local_logins_via_email = false`, wyłączone pozostałe OAuth.
  - `login_required = false` (publiczny odczyt), `allow_new_registrations = true`, `must_approve_users = false` (otwarte na start).
  - Flagi środowiskowe w `provision.rb`: `REQUIRE_TUTORIAL_APPROVAL=true` włącza pre-moderację (kolejkę akceptacji nowych tematów w *Tutorials & Workflows*) jednym ponownym uruchomieniem; `ENABLE_DOCS_EMBED=true` dopisuje `docs.fullmag.mzelent.pl` jako dozwolony host Discourse Embed.
- **Kategorie początkowe (z `forum-manifest.json`):**
  1. `announcements` — **Announcements** (tworzenie wątków: `staff`, odpowiedzi i odczyt: wszyscy zalogowani / publiczny odczyt).
  2. `tutorials` — **Tutorials & Workflows** (tworzenie i odpowiedzi: wszyscy z ORCID, opcjonalna flaga pre-moderacji, szablon tutoriala z wersją FullMag, backendem i kodem Pythona).
  3. `questions` — **Questions & Problems** (włączone `discourse-solved`, szablon zgłoszenia problemu z minimalnym reproduktorem).
  4. `ideas` — **Ideas & Roadmap** (dyskusje funkcjonalne i architektoniczne).
  5. `showcase` — **Showcase & Publications** (publikacje, benchmarki, linki DOI/Zenodo/arXiv).
- **Wtyczki naukowe (wbudowane w rdzeń Discourse 3.5+):** `discourse-openid-connect`, `discourse-math` (provider `katex`, brak zewnętrznego CDN dla wzorów), `discourse-solved` oraz opcjonalna moderacja AI (`ENABLE_AI_MODERATION=true` → `discourse_ai_enabled`) nie są klonowane w `app.yml`, aby nie łamać bootstrapu kontenera. Klonowany jest wyłącznie `docker_manager`, a lokalny `discourse-fullmag-orcid` jest kopiowany z `/shared/fullmag/plugins`.
- **Spójność wizualna i synchronizacja motywu (`fullmag-discourse-theme`):** Motyw pakuje lokalnie kanoniczną czcionkę `InterVariable-v4.1.woff2` i logo FullMag (`package_theme.py`), renderuje identyczny pasek nawigacji `.fm-product-header` (z podświetlonym aktywnym linkiem `Forum` i przełącznikiem motywu) oraz stopkę `.fm-doc-footer`, odwzorowuje wszystkie tokeny kolorów z `website/site/theme.css` przez `dark-light-choose()`, a skrypt w `common/head_tag.html` synchronizuje dwukierunkowo ciasteczko `__Secure-fullmag-theme` z atrybutem `media` arkusza `<link class="dark-scheme">` w Discourse.

### 5.2. Integracja z witryną publiczną (`website/`)
- **Przełącznik cutoveru w `website/build.py`:**
  - Nowy parametr `--forum-state {hidden,live}` (domyślnie `hidden`, aby produkcyjny deploy nie wystawiał martwych linków przed startem serwera) oraz opcjonalny `--forum-url` (domyślnie i walidacyjnie ograniczony do `https://forum.fullmag.mzelent.pl`).
  - W trybie `hidden`: placeholdery `@@FORUM_NAV@@`, `@@FORUM_FOOTER_LINK@@`, `@@FORUM_HOME_SECTION@@` renderują się jako pusty ciąg; `privacy.html` zachowuje obecny opis braku kont użytkowników.
  - W trybie `live`:
    - `website/header.html` dodaje pozycję `Forum ↗` (spójną z `Documentation ↗`).
    - `website/footer.html` dodaje link `Community forum ↗` w kolumnie *Project*.
    - `website/site/index.html` renderuje przed `#get-started` sekcję `#community` (*Research community*) z opisem kategorii (Tutorials & Workflows, Questions & Problems, Ideas & Roadmap, Showcase), czytelną informacją o publicznym odczycie i uwierzytelnianiu badaczy przez ORCID oraz przyciskami `Open the forum ↗` i `ORCID & privacy`.
    - `website/site/privacy.html` rozszerza opis o `forum.fullmag.mzelent.pl`, sekcję `#forum` (logowanie ORCID, przetwarzanie danych profilu i postów, SMTP, moderacja), nowych odbiorców danych (ORCID, dostawca serwera forum i SMTP) oraz niezbędne ciasteczka sesyjne Discourse (`_t`, `_forum_session`) i rozszerzenie zakresu `__Secure-fullmag-theme` o subdomenę `forum.fullmag.mzelent.pl`.
- **Responsywność nagłówka (`website/site/product-chrome.css`):** Dostosowanie odstępów/breakpointu nawigacji tak, aby z dodatkową pozycją `Forum ↗` nagłówek nie przepełniał się w żadnej szerokości testowanej w `browser.mjs` (`320`–`1920 px`, szczególnie `1261 px`).

### 5.3. Integracja z dokumentacją Sphinx (`public_docs/`)
- **`public_docs/site/_static/fullmag-theme-preference.js`:** Rozszerzenie listy hostów współdzielących ciasteczko `__Secure-fullmag-theme` o `forum.fullmag.mzelent.pl`.
- **`public_docs/site/conf.py`:** Odczyt opcjonalnej zmiennej `FULLMAG_FORUM_URL` (domyślnie pusta; akceptuje wyłącznie `""` lub `https://forum.fullmag.mzelent.pl`) i udostępnienie `fullmag_forum_url` oraz identycznego fragmentu `fullmag_forum_nav` w `html_context`.
- **`public_docs/site/_templates/partials/product_header.html` i `changes/versionchanges.html`:** Podstawienie `@@FORUM_NAV@@` z `fullmag_forum_nav` (zachowanie 100% identyczności DOM z `website/header.html`).
- **`public_docs/site/_templates/partials/product_footer.html`:** Warunkowy link `Forum` gdy `fullmag_forum_url` jest aktywny.
- **`public_docs/site/_templates/partials/tutorial_forum_callout.html`:** Lekki, czysto HTML-owy pasek pod treścią stron `tutorials/*` (z wyłączeniem indeksu i widoku osadzonego w Control Room) z linkiem do dyskusji w kategorii *Tutorials & Workflows* na forum (bez zewnętrznych skryptów ani iframe'a).

### 5.4. CI i bezpieczny cutover (`.github/workflows/`)
- **`.github/workflows/website.yml`:**
  - Dodanie ścieżki `forum/**` do triggerów PR/push.
  - Nowy krok walidacji `forum/` (`python -B -m unittest discover -s forum/tests`, `ruby -c` na plikach Ruby + testy jednostkowe `forum/tests/test_orcid_plugin.rb`, `node --check` na JS motywu i pluginu).
  - Walidacja witryny buduje i testuje **oba** tryby (`hidden` i `live`), w tym testy przeglądarkowe `browser.mjs` i `theme_sync.mjs` na wariancie `live` (aby nagłówek z 9 pozycjami i sekcja `#community` były zweryfikowane w prawdziwej przeglądarce przed cutoverem).
  - W zadaniu `deploy` (`workflow_dispatch`) nowy przełącznik `enable_forum` (`default: false`): przed wdrożeniem trybu `live` sprawdza dostępność `https://forum.fullmag.mzelent.pl/srv/status`.
- **`.github/workflows/documentation-build.yml` i `documentation.yml`:** Przekazanie opcjonalnej zmiennej repozytorium `vars.FULLMAG_FORUM_URL` do kroku `sphinx-build` (pusta do czasu cutoveru).

---

## 6. Plan weryfikacji

1. **Testy pakietu `forum/`:**
   - `python3 -B -m unittest discover -s forum/tests -p 'test_*.py' -v`
   - `ruby -c forum/plugins/discourse-fullmag-orcid/plugin.rb forum/scripts/provision.rb`
   - `ruby forum/tests/test_orcid_plugin.rb`
   - `node --check forum/plugins/discourse-fullmag-orcid/assets/javascripts/discourse/initializers/fullmag-orcid-badge.js`
2. **Testy witryny `website/` (oba tryby `hidden` i `live`):**
   - `python3 -B -m unittest discover -s website/tests -p 'test_*.py' -v`
   - `node --test website/tests/*.test.mjs`
   - `node --check` na wszystkich skryptach JS witryny i `public_docs/site/_static/fullmag-theme-preference.js`
   - Weryfikacja przeglądarkowa (`website/tests/browser.mjs` i `theme_sync.mjs`) lokalnie (jeśli dostępna binarka Chromium) oraz obowiązkowo w CI GitHub Actions (`Public website`).
3. **Kontrole dokumentacji publicznej (`public_docs/`):**
   - `python3 -B scripts/check_public_docs_boundary.py`
   - `python3 -B scripts/check_public_docs_information_architecture.py --root public_docs/site`
   - Pełny build Sphinx w CI (`Public documentation build`).
4. **Ograniczenia weryfikacji offline (jawnie oznaczone jako `NOT VERIFIED` do czasu uruchomienia docelowej maszyny):**
   - Faktyczne uruchomienie kontenera `discourse_docker` na docelowym hoście, ręczna rejestracja klienta w ORCID Developer Tools, konfiguracja DNS/Origin CA w Cloudflare oraz test E2E logowania z prawdziwym kontem ORCID na `https://forum.fullmag.mzelent.pl` pozostają do wykonania po stronie operatora zgodnie z `forum/README.md`.
