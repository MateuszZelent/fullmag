# FullMagValid Central Windows Hub — Plan Wdrożenia

> **Dla agentów wykonawczych:** Użyj skilla `superpowers:executing-plans` (lub `superpowers:subagent-driven-development`) do realizacji zadania krok po kroku w izolowanym worktree `/home/kkingstoun/git/worktrees/fullmagvalid-hub` (branch `antigravity/fullmagvalid-hub`).

**Cel:** Przekształcenie obecnego lokalnego `TestLab` w bezpieczną, centralną platformę walidacyjną zespołu **FullMagValid** hostowaną natywnie na Windowsie (`150.254.111.19`, `https://valid.fullmag.mzelent.pl:8443`) z szyfrowaniem TLS 1.3 (Cloudflare ACME DNS-01), firewallem ograniczonym do `150.254.0.0/16`, logowaniem GitHub OAuth, tokenami stanowisk testowych, centralną deduplikacją testów między deweloperami oraz automatycznym zgłaszaniem regresji do GitHub Issues.

**Architektura:** Natywny Hub na Windowsie: **Windows Defender Firewall** (`RemoteAddress = 150.254.0.0/16`, port `8443`) → **`Caddy.exe`** (usługa Windows z modułem `caddy-dns/cloudflare`, TLS 1.3 DNS-01 bez potrzeby otwierania portów 80/443 z internetu, twardy filtr `remote_ip 150.254.0.0/16`, nagłówki bezpieczeństwa) → **`FullMagValid Server`** (`node.exe` >= 22.13 / Node 24 na `127.0.0.1:4180`, jedyny writer bazy **SQLite WAL** i magazynu artefaktów na lokalnym dysku NTFS `F:\FullMagValid`). Zdalne i lokalne wykonawcy testów (`runner-solver`, `runner-ui`, kontenery Fullmag) pozostają w Dockerze i uwierzytelniają się do API HTTPS za pomocą odwoływalnych tokenów `fmv_...`.

**Stos technologiczny:** Node.js 24 (TypeScript ESM, `node:sqlite`, `node:test`), React + Vite (`testlab/portal/web`), Caddy v2 + `caddy-dns/cloudflare`, PowerShell 5.1+ (usługi Windows + Windows Defender Firewall), GitHub OAuth & GitHub REST API v3.

## Globalne ograniczenia

- **Zero wystawiania bazy danych do sieci:** SQLite WAL leży wyłącznie na lokalnym NTFS; jedyny dostęp sieciowy to HTTPS przez Caddy → `127.0.0.1:4180`.
- **Dwuwarstwowy filtr IP `150.254.0.0/16`:** Windows Defender Firewall (warstwa OS przed WSL2/NAT) + `remote_ip 150.254.0.0/16 127.0.0.1 ::1` w `Caddyfile`.
- **Cloudflare DNS-01 bez proxy:** rekord `A valid.fullmag.mzelent.pl → 150.254.111.19` wyłącznie jako **DNS only (szara chmurka)**; certyfikat Let's Encrypt odnawiany przez DNS-01 bez otwierania portów 80/443 dla świata.
- **Bezpieczeństwo webowe (Modern Web Guidance):** ciasteczka `__Host-fmv_session` (`HttpOnly; Secure; SameSite=Lax; Path=/`), `Clear-Site-Data` przy wylogowaniu, ścisły `Content-Security-Policy` + `frame-ancestors 'none'`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: strict-origin-when-cross-origin`, `Permissions-Policy`, `COOP: same-origin-allow-popups`, `CORP: same-origin`, `Fetch Metadata` dla mutacji API oraz ścisła walidacja `Origin` dla SSE.
- **Wsteczna zgodność:** istniejące bazy `testlab.sqlite` (wszystkie 86 scenariuszy, w tym 83 MuMax3), zmienne `TESTLAB_*` (jako fallback dla `FULLMAGVALID_*`) i obecne testy integracyjne muszą pozostać w pełni zielone.
- **Sekrety poza repo:** żadne tokeny Cloudflare/GitHub/sesji nie trafiają do Git; w bazie zapisywane są wyłącznie skróty SHA-256 tokenów sesyjnych i maszynowych.

## Obszary krytyczne review (Review Focus)

1. **Brudny (`dirty`) checkout dewelopera nie może zatruć wspólnego cache zespołu:** uruchomienie z `target_dirty: true` lub brakującym 40-znakowym `target_commit` nigdy nie zapisuje ani nie trafia w współdzielony `validation_key`.
2. **Brak spamu GitHub Issues przy wielokrotnych porażkach:** powtarzające się porażki tej samej pary `(scenario_id, resolved_profile)` aktualizują jedno otwarte Issue z tabeli `github_issue_links`, nigdy nie otwierają duplikatów; testy `dirty` nie tworzą automatycznych Issues.
3. **Fail-closed w trybie produkcyjnym `github_oauth`:** brak `FULLMAGVALID_GITHUB_CLIENT_ID`, `FULLMAGVALID_GITHUB_CLIENT_SECRET` lub `FULLMAGVALID_SESSION_SECRET` zatrzymuje start serwera; nieuwierzytelnione żądania API/SSE dostają `401` bez wycieku danych.
4. **Natychmiastowe unieważnienie skradzionego tokenu maszyny:** usunięcie/rewokacja tokenu `fmv_...` w bazie musi odrzucić kolejne żądanie workera/CLI z kodem `401` bez restartu serwera.
5. **Cross-site CSRF / CSWSH:** żądanie mutujące (`POST`/`PUT`/`DELETE`) z `Sec-Fetch-Site: cross-site` oraz żądanie SSE z obcym `Origin` muszą zostać odrzucone z `403` przed warstwą autoryzacji.

---

### Task 1: Rebranding `TestLab` → `FullMagValid` i konfiguracja wstecznie zgodna

**Files:**
- Modify: `testlab/portal/api/src/main.ts`
- Modify: `testlab/portal/web/index.html`
- Modify: `testlab/portal/web/src/App.tsx` (tytuł nagłówka i copy brandowe)
- Modify: `testlab/README.md`

**Interfaces:**
- Produces: helper `readEnv(primary: string, fallback: string): string | undefined` w `testlab/portal/api/src/main.ts` obsługujący `FULLMAGVALID_*` z fallbackiem na `TESTLAB_*`.

- [ ] **Step 1:** Dodać `readEnv` dla wszystkich zmiennych konfiguracyjnych (`FULLMAGVALID_HOST`, `FULLMAGVALID_PORT`, `FULLMAGVALID_DB_PATH`, `FULLMAGVALID_ARTIFACTS_DIR`, `FULLMAGVALID_AUTH_MODE`, `FULLMAGVALID_PUBLIC_ORIGIN`, `FULLMAGVALID_GITHUB_*`).
- [ ] **Step 2:** Zaktualizować tytuł i branding UI na **FullMagValid** (`index.html`, nagłówek `App.tsx`, `README.md`).
- [ ] **Step 3:** Zweryfikować build i istniejące testy (`npm run typecheck && npm test` w kontenerze lub Node 24) i zacommitować.

---

### Task 2: Migracja `007_fullmagvalid_auth_dedup_github_issues` i warstwa Store

**Files:**
- Modify: `testlab/contracts/src/types.ts`
- Modify: `testlab/portal/orchestration/src/migrations.ts`
- Modify: `testlab/portal/orchestration/src/store.ts`
- Create: `testlab/portal/orchestration/test/fullmagvalid-hub.test.ts`

**Interfaces:**
- Produces w `@testlab/contracts`: `AuthUserRecord`, `UserSessionRecord`, `ApiTokenRecord`, `ApiTokenScope`, `ValidationCacheLookupResult`, `GitHubIssueLinkRecord`.
- Produces w `TestLabStore`:
  - `upsertGitHubUser(input): AuthUserRecord`
  - `createUserSession(userId, ttlSeconds): { rawToken: string; session: UserSessionRecord }`
  - `resolveUserSession(rawToken): { user: AuthUserRecord; session: UserSessionRecord } | null`
  - `revokeUserSession(rawToken): void`
  - `createApiToken(input): { rawToken: string; token: ApiTokenRecord }`
  - `listApiTokens(ownerUserId?: string): ApiTokenRecord[]`
  - `resolveApiToken(rawToken): ApiTokenRecord | null`
  - `revokeApiToken(tokenId, actorUserId): boolean`
  - `lookupValidationCache(input): ValidationCacheLookupResult`
  - `getOpenGitHubIssueLink(scenarioId, profile): GitHubIssueLinkRecord | null`
  - `upsertGitHubIssueLink(input): GitHubIssueLinkRecord`

- [ ] **Step 1:** Napisać testy jednostkowe w `fullmagvalid-hub.test.ts` obejmujące migrację `007`, cykl życia sesji i tokenów SHA-256 (w tym natychmiastową rewokację), klucz deduplikacji (czysty vs `dirty` commit) oraz unikalność otwartego linku GitHub Issue.
- [ ] **Step 2:** Uruchomić test i potwierdzić fail przed implementacją.
- [ ] **Step 3:** Dodać migrację `007_fullmagvalid_auth_dedup_github_issues` (tabele `users`, `user_sessions`, `api_tokens`, `github_issue_links` + kolumny `target_dirty`, `validation_key`, `dedup_hit_run_id`, `triggered_by_user_id`, `machine_id` w `lab_runs`) oraz metody w `TestLabStore`.
- [ ] **Step 4:** Uruchomić pełne testy `@testlab/orchestration` i potwierdzić PASS.
- [ ] **Step 5:** Commit.

---

### Task 3: Bezpieczeństwo webowe (Modern Web Guidance), GitHub OAuth i Tokeny Maszyn

**Files:**
- Create: `testlab/portal/api/src/security.ts`
- Create: `testlab/portal/api/src/auth.ts`
- Modify: `testlab/portal/api/src/server.ts`
- Modify: `testlab/portal/api/src/main.ts`
- Create: `testlab/portal/api/test/fullmagvalid-auth-security.test.ts`

**Interfaces:**
- Produces w `security.ts`: `buildSecurityHeaders(opts)`, `checkFetchMetadata(req, res)`, `checkAllowedOrigin(req, allowedOrigins)`.
- Produces w `auth.ts`: `createAuthController(options)` obsługujący `/api/auth/status`, `/api/auth/github/start`, `/api/auth/github/callback`, `/api/auth/me`, `/api/auth/logout`, `/api/auth/tokens` (GET/POST/DELETE) oraz uwierzytelnianie `Bearer fmv_...` z bazy SQLite obok statycznych tokenów ENV.

- [ ] **Step 1:** Napisać testy integracyjne sprawdzające:
  - nagłówki bezpieczeństwa (`CSP`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy`, `Permissions-Policy`, `COOP`, `CORP`, `HSTS` dla HTTPS),
  - blokadę `403` dla `Sec-Fetch-Site: cross-site` na `POST /api/runs` oraz obcego `Origin` na `/api/stream`,
  - pełny flow GitHub OAuth (z mockiem transportu GitHub), odrzucenie użytkownika spoza współpracowników repo, ciasteczko `__Host-fmv_session` oraz `Clear-Site-Data` na `/api/auth/logout`,
  - utworzenie, użycie i natychmiastowe unieważnienie tokenu maszyny `fmv_...` (worker + CLI).
- [ ] **Step 2:** Zaimplementować `security.ts`, `auth.ts` i podpiąć je w `server.ts` oraz `main.ts` (fail-closed gdy `FULLMAGVALID_AUTH_MODE=github_oauth` bez sekretów).
- [ ] **Step 3:** Uruchomić testy `@testlab/api` (nowe + wszystkie dotychczasowe Stage 2/3/4) i potwierdzić PASS.
- [ ] **Step 4:** Commit.

---

### Task 4: Centralna deduplikacja uruchomień między deweloperami (`validation_key` + `in-flight lease`)

**Files:**
- Modify: `testlab/portal/orchestration/src/store.ts`
- Modify: `testlab/portal/api/src/server.ts`
- Create: `testlab/portal/api/test/fullmagvalid-dedup.test.ts`

**Interfaces:**
- `POST /api/runs` przyjmuje opcjonalne `target_dirty?: boolean`, `force_rerun?: boolean`, `machine_id?: string`; zwraca `dedup_status: "executed" | "cache_hit" | "in_progress"` oraz `cached_run_id?: string`.
- `POST /api/runs/check-cache` pozwala CLI / UI przed startem sprawdzić tablicę `(scenario_id, version_id, commit_sha, profile)` jednym zapytaniem.

- [ ] **Step 1:** Napisać testy integracyjne: Deweloper A kończy czysty run na `commit_sha=abc...` → Deweloper B dostaje `cache_hit` bez kolejkowania; w trakcie trwania runu Dewelopera A, Deweloper B dostaje `in_progress`; `force_rerun: true` uruchamia nowy run; `target_dirty: true` nie trafia w cache i nie zatruwa go dla innych.
- [ ] **Step 2:** Zaimplementować logikę w `store.ts` i `server.ts`.
- [ ] **Step 3:** Uruchomić testy i zacommitować.

---

### Task 5: Zautomatyzowane zgłaszanie regresji do GitHub Issues

**Files:**
- Create: `testlab/portal/api/src/github-issues.ts`
- Modify: `testlab/portal/api/src/server.ts`
- Modify: `testlab/portal/api/src/main.ts`
- Create: `testlab/portal/api/test/fullmagvalid-github-issues.test.ts`

**Interfaces:**
- Produces w `github-issues.ts`: `GitHubIssuesSync` z wstrzykiwalnym `fetchImpl`:
  - `onRunCompleted(run, attempt, result): Promise<GitHubIssueLinkRecord | null>`
  - `reportRunManually(run, attempt, result, actorLogin): Promise<GitHubIssueLinkRecord>`
- Endpoint `POST /api/runs/:labRunId/github-issue` do ręcznego zgłoszenia (np. z brudnego lub gałęziowego runu).

- [ ] **Step 1:** Napisać testy z mockiem GitHub API: pierwsza czysta porażka na `master` tworzy Issue z dokładnym podsumowaniem asercji/odchyleń/commitu i zapisuje w `github_issue_links`; druga porażka dopisuje komentarz zamiast duplikatu; `target_dirty: true` nie tworzy automatycznego Issue; późniejszy `passed` na nowszym commicie dopisuje komentarz naprawy.
- [ ] **Step 2:** Zaimplementować `github-issues.ts` i podpiąć po certyfikacji próby w `server.ts`.
- [ ] **Step 3:** Uruchomić testy i zacommitować.

---

### Task 6: UI FullMagValid + Pakiet wdrożeniowy Windows Hub (`deploy/windows/`) i Remote Runner (`deploy/remote-runner/`)

**Files:**
- Modify: `testlab/portal/web/src/api/client.ts`
- Modify: `testlab/portal/web/src/App.tsx`
- Create: `testlab/portal/web/src/components/AuthGateAndTokens.tsx`
- Create: `testlab/deploy/windows/Caddyfile.template`
- Create: `testlab/deploy/windows/fullmagvalid.env.example`
- Create: `testlab/deploy/windows/install-hub.ps1`
- Create: `testlab/deploy/windows/migrate-from-docker.ps1`
- Create: `testlab/deploy/windows/README.md`
- Create: `testlab/deploy/remote-runner/compose.yaml`
- Create: `testlab/deploy/remote-runner/README.md`

- [ ] **Step 1:** Zaktualizować `client.ts` (`credentials: "include"`, obsługa `401` → ekran logowania GitHub, API tokenów i ręcznego zgłaszania GitHub Issue).
- [ ] **Step 2:** Dodać komponent `AuthGateAndTokens.tsx` (logowanie GitHub, pasek użytkownika + wylogowanie, generowanie i odwoływanie tokenów stanowisk z gotową komendą konfiguracji) oraz badge'e `CACHE HIT` / `DIRTY` / `GH #N` w raportach.
- [ ] **Step 3:** Stworzyć kompletny pakiet wdrożeniowy `testlab/deploy/windows/` (`Caddyfile.template` z Cloudflare DNS-01 + `remote_ip 150.254.0.0/16`, `install-hub.ps1` konfigurujący Node 24, `caddy.exe`, Windows Defender Firewall i usługi Windows, `migrate-from-docker.ps1` przenoszący istniejącą bazę z 86 scenariuszami bez utraty danych) oraz `testlab/deploy/remote-runner/`.
- [ ] **Step 4:** Uruchomić pełny build & test (`docker build --target test -f testlab/deploy/Dockerfile.portal testlab`), zweryfikować zero błędów TS/testów i zacommitować.
