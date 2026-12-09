# FullMagValid — natywny Centralny Hub na Windows

Ten katalog zawiera komplet skryptów do uruchomienia **FullMagValid** bezpośrednio na hoście Windows (bez Dockera dla samego portalu i SQLite), za reverse proxy **Caddy** z automatycznym TLS 1.3 (Let's Encrypt przez **Cloudflare DNS-01**) oraz zaporą ograniczoną wyłącznie do sieci uczelnianej.

## Architektura

```text
Przeglądarka / zdalne stacje (150.254.0.0/16)
        │  HTTPS :8443 (TLS 1.3, Let's Encrypt DNS-01)
        ▼
  Windows Defender Firewall (tylko 150.254.0.0/16 + lokalny WSL)
        │
        ▼
  Caddy (F:\FullMagValid\bin\caddy.exe, auto_https disable_redirects)
        │  http://127.0.0.1:4180 (SSE bez buforowania)
        ▼
  Node 24 FullMagValid Hub (jedyny pisarz do F:\FullMagValid\data\fullmagvalid.sqlite WAL + artifacts\)
```

## Wymagania wstępne

1. **Node.js 24 LTS** na Windows (`winget install OpenJS.NodeJS.24`).
2. Wypełniony plik `F:\FullMagValid\fullmagvalid.env` na bazie `fullmagvalid.env.example` (nigdy nie commitować sekretów).
3. Rekord DNS w Cloudflare (chmurka szara / DNS-only): `A valid.fullmag.mzelent.pl -> 150.254.111.19`.
4. PowerShell uruchomiony **jako Administrator**.

## 1. Migracja danych ze starszego Dockera (opcjonalna, jednorazowa)

Jeśli działa lokalny kontener `testlab-portal-1` ze scenariuszami i historią uruchomień:

```powershell
powershell -ExecutionPolicy Bypass -File \\wsl.localhost\Ubuntu-22.04\home\kkingstoun\git\fullmag\testlab\deploy\windows\migrate-from-docker.ps1
```

Skrypt wykonuje bezpieczną migawkę online (`VACUUM INTO`), kopiuje bazę i artefakty do `F:\FullMagValid\`, sprawdza `PRAGMA integrity_check` i zatrzymuje `testlab-portal-1` (nie kasując wolumenów Dockera).

## 2. Instalacja lub aktualizacja Hubu

```powershell
powershell -ExecutionPolicy Bypass -File \\wsl.localhost\Ubuntu-22.04\home\kkingstoun\git\fullmag\testlab\deploy\windows\install-hub.ps1
```

Skrypt jest idempotentny — można go ponownie uruchomić po każdym `git pull`:
- blokuje uprawnienia NTFS na `F:\FullMagValid\fullmagvalid.env` wyłącznie dla `SYSTEM`, `Administrators` i instalującego konta,
- pobiera oficjalnego `caddy.exe` z modułem `dns.providers.cloudflare`,
- kopiuje i buduje pakiety `testlab/` do `F:\FullMagValid\app` (bez pobierania przeglądarek Playwright),
- konfiguruje reguły Windows Defender Firewall (`FullMagValid-HTTPS-8443`, blokada zewnętrznego `4180`),
- rejestruje i uruchamia dwa zadania systemowe startujące z systemem: `FullMagValid-Server` i `FullMagValid-Caddy`, oraz zadanie na żądanie `FullMagValid-Updater` (do bezpiecznej aktualizacji Hubu z UI lub automatycznej aktualizacji),
- sprawdza `http://127.0.0.1:4180/api/health` oraz `https://valid.fullmag.mzelent.pl:8443/api/health`.

## 3. Automatyczna aktualizacja Hubu z UI (`FullMagValid-Updater`)

Po jednorazowym uruchomieniu `install-hub.ps1` w górnym pasku Hubu (widoczne wyłącznie dla zalogowanego administratora GitHub) pojawia się przycisk **Ustawienia i aktualizacja Hubu**:
- **Aktualizuj Hub teraz (`origin/master`)** — uruchamia systemowe zadanie `FullMagValid-Updater` (`F:\FullMagValid\bin\update-hub.ps1`), które:
  1. pobiera z GitHub API wyłącznie scalony `origin/master` (dokładny 40-znakowy SHA) i rozpakowuje tylko `testlab/`,
  2. buduje nową wersję w izolowanym katalogu `F:\FullMagValid\app-next` bez przerywania pracy działającego Hubu,
  3. tworzy kopię zapasową SQLite (`VACUUM INTO`) w `F:\FullMagValid\data\backups\`,
  4. wykonuje atomową podmianę `app` ↔ `app-next` (~2–3 s restartu) i sprawdza `/api/health`,
  5. **automatycznie wycofuje zmianę** do `app-prev`, jeśli nowa wersja nie przejdzie healthchecku.
- **Automatyczna aktualizacja** — opcjonalny przełącznik w UI: gdy na `origin/master` zmienią się pliki w `testlab/**` i kolejka uruchomień jest pusta, Hub automatycznie uruchamia `FullMagValid-Updater` (z blokadą pętli ponowień dla commita, który wcześniej nie przeszedł aktualizacji).
- Z PowerShella można też wyzwolić aktualizację jednym poleceniem: `Start-ScheduledTask -TaskName "FullMagValid-Updater"`.

## Logi i diagnostyka

- Serwer Node: `F:\FullMagValid\logs\server.log`
- Reverse proxy / ACME TLS: `F:\FullMagValid\logs\caddy.log`
- Aktualizator Hubu: `F:\FullMagValid\logs\updater.log` i `F:\FullMagValid\data\update-status.json`
- Status usług: `Get-ScheduledTask -TaskName "FullMagValid-*"`
- Restart: `Stop-ScheduledTask "FullMagValid-Server"; Start-ScheduledTask "FullMagValid-Server"`
