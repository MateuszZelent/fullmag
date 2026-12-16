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

Do zwykłej aktualizacji użyj panelu Hubu albo włącz automat z warunkiem pustej kolejki. Pełny instalator służy do konfiguracji hosta i zatrzymuje API oraz Caddy na czas budowania. Uruchamiaj go z aktualnego checkoutu po zakończeniu zadań.

Instalator i aktualizator współdzielą blokadę `data\update.lock`. Gdy aktualizacja już działa lub czeka na uruchomienie, instalator przerywa pracę przed zmianą katalogu aplikacji i przed zatrzymaniem usług. Poczekaj na zakończenie operacji i sprawdź wersję przez `/api/health`. Windows zwalnia blokadę po zamknięciu procesu. Nie usuwaj jej ręcznie.

```powershell
powershell -ExecutionPolicy Bypass -File \\wsl.localhost\Ubuntu-22.04\home\kkingstoun\git\fullmag\testlab\deploy\windows\install-hub.ps1
```

### Zakres pełnej instalacji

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
  2. buduje wersję w `F:\FullMagValid\app-next`, przygotowuje przenośne pakiety `@testlab/*` i sprawdza importy API, gdy dotychczasowy Hub nadal działa,
  3. sprawdza migawkę utworzoną przez [SQLite Online Backup API](https://www.sqlite.org/backup.html) za pomocą `PRAGMA quick_check` i publikuje samodzielny plik w `F:\FullMagValid\data\backups\`,
  4. przenosi `app` do `app-prev` i `app-next` do `app`, uruchamia serwer i sprawdza w `/api/health` nazwę usługi, status, czas startu procesu i SHA wydania. API lokalne i HTTPS z konfiguracji Caddy muszą wskazywać ten sam nowy proces,
  5. **automatycznie wycofuje zmianę** po błędzie podmiany, uruchomienia lub weryfikacji. Status `rolled_back` oznacza, że poprzedni Hub ponownie odpowiada lokalnie i przez HTTPS.
- **Automatyczna aktualizacja** uruchamia się po wykryciu zmian w `testlab/**` na docelowej gałęzi. Domyślnie czeka na pustą kolejkę, także na zakończenie uzgadniania wyników. Po instalacji nowego skryptu ponownie sprawdza kolejkę i ustawienia przed zatrzymaniem serwera. Jeśli w czasie budowania pojawi się zadanie, Hub działa dalej i może ponowić próbę po opróżnieniu kolejki.
- **Po odrzuceniu pakietu** automat czeka na zmianę w `testlab/**` względem odrzuconego commita. Dotyczy to zarówno wycofania wersji (`rolled_back`), jak i błędu `npm run build` lub kontroli gotowego pakietu (`failed` z `build_rejected: true` w `data\update-status.json`). Dzięki temu zmiana w innej części repozytorium nie powoduje ponownego budowania tej samej uszkodzonej paczki. Administrator może ponowić próbę ręcznie.
- **Po zbyt wolnej kopii** Hub pozostaje dostępny. Automat pomija ten sam nieudany commit, ale może spróbować po kolejnym, nawet jeżeli pliki Hubu pozostały bez zmian. Tak samo obsługuje błędy pobierania, `npm ci` i starsze wpisy `failed` bez oznaczenia odrzuconego pakietu.
- **Kontrola przed podmianą** chroni działający Hub. Przed usunięciem katalogu `app-prev` aktualizator sprawdza kolejno API lokalne i HTTPS. Każdy adres ma do 60 sekund na potwierdzenie wersji oraz czasu startu tego samego procesu. Przy braku potwierdzenia aktualizator przerywa operację, zachowuje oba katalogi i nie restartuje Caddy. Po oczekiwaniu ponownie sprawdza kolejkę, ustawienia, wersję Hubu i czas do końca zadania. Jeżeli stara konfiguracja Caddy wymaga zmiany katalogu roboczego, aktualizator potwierdza dostępność Hubu także po jej naprawie. Podczas uruchamiania nowej lub przywracanej wersji i ponawiania instalacji tej samej wersji aktualizator nadal może przywrócić Caddy i ponownie sprawdzić HTTPS.
- **Start zadania w Windows** odbywa się przez `schtasks.exe /Run`. Hub czeka na potwierdzenie do 60 sekund. Jeśli odpowiedź nie nadejdzie i aktualizator nie zgłosi postępu, automat może ponowić start raz, najwcześniej po dwóch minutach. Ponownie sprawdzi ustawienia, kolejkę, blokadę wdrożenia i docelową wersję. Odmowa dostępu, błąd aktualizacji i wycofanie wersji nie uruchamiają takiej próby.
- **Oczekiwanie na porównanie Git** oznacza, że Hub nie ma jeszcze pełnej listy zmian. Przy 300 plikach w odpowiedzi GitHub lista może być ucięta. Hub zleca wtedy porównanie stacji obsługującej `fast-rpc`. Jeśli nie uzyska wyniku, poprosi o niego ponownie przy synchronizacji Git ze stacji. Po odrzuceniu pakietu sprawdza również zmiany względem odrzuconej wersji. Do czasu potwierdzenia zmian automat czeka. Jeśli ten stan się utrzymuje, sprawdź usługę `fullmagvalid-provisioner` oraz dostępność obu commitów w lokalnym repozytorium stacji.
- Z PowerShella można też wyzwolić aktualizację jednym poleceniem: `Start-ScheduledTask -TaskName "FullMagValid-Updater"`.

### Pierwsza aktualizacja po błędzie `ERR_MODULE_NOT_FOUND`

W Windows npm tworzy dowiązania katalogowe NTFS (junctions) z bezwzględnymi ścieżkami do `app-next`. Po zmianie nazwy katalogu Node tracił dostęp do pakietów, m.in. `@testlab/orchestration`. Końcowy krok `npm run build` w katalogu `app-next` na Windows zastępuje zweryfikowane dowiązania lokalnymi kopiami zbudowanych pakietów. Zwykła instalacja w `app` i środowiska deweloperskie zachowują dowiązania npm.

Zainstalowany wcześniej aktualizator wykonuje ten krok już przy pobraniu pierwszego wydania z poprawką. Po udanym starcie sam odświeża `bin\update-hub.ps1`. Przy włączonej automatycznej aktualizacji wystarczy poczekać na synchronizację. Wynik można sprawdzić w PowerShellu.

```powershell
Get-Content 'F:\FullMagValid\data\update-status.json' -Raw | ConvertFrom-Json | Select-Object state, target_sha
Invoke-RestMethod 'http://127.0.0.1:4180/api/health' | Select-Object service, status, hub_commit_sha, started_at
Invoke-RestMethod 'https://valid.fullmag.mzelent.pl:8443/api/health' | Select-Object service, status, hub_commit_sha, started_at
```

Po udanym wdrożeniu `state` ma wartość `succeeded`, a `hub_commit_sha` jest taki sam jak `target_sha`. Przy wycofaniu widoczny jest SHA przywróconej wersji. Podczas diagnostyki zachowaj `app-prev`, katalogi nieudanych prób w `staging` i kopie SQLite.

### Wznowienie przerwanej podmiany

Jeżeli zadanie zostało przerwane w stanie `swapping` lub `verifying`, zachowaj `data\update-status.json`, wskazaną w nim kopię SQLite oraz katalogi aplikacji. Sprawdź stan zadania i blokadę wdrożenia. Gdy poprzednie zadanie już nie działa, a blokada została zwolniona, jako administrator uruchom `Start-ScheduledTask -TaskName 'FullMagValid-Updater'`. Samo uruchomienie serwera może połączyć niewłaściwe wersje aplikacji i bazy.

Aktualizator kończy przerwaną operację przed pobraniem kolejnego wydania. Podczas odzyskiwania zachowuje SHA i ścieżkę kopii. Jeżeli przywrócenie wymaga brakującej lub uszkodzonej kopii, zatrzymuje się przed uruchomieniem poprzedniej aplikacji. Szczegóły zapisuje w `logs\updater.log`. Po zakończeniu sprawdź stan i oba adresy API poleceniami powyżej. Stan `rolled_back` oznacza sprawdzoną poprzednią wersję. Stan `succeeded` potwierdza wersję docelową.

### Limit czasu aktualizacji w Windows

Pełny instalator ustawia limit **60 minut** dla zadania `FullMagValid-Updater`. Zadania `FullMagValid-Backup` i `FullMagValid-WSL-Firewall` zachowują limit 30 minut. Aktualizacja z panelu odświeża skrypt, ale pozostawia ustawienia Harmonogramu zadań bez zmian.

Przed zatrzymaniem serwera aktualizator wymaga co najmniej **20 minut** do końca zadania. Na start nowej i ewentualnie przywracanej wersji, operacje na katalogach i kontrolę HTTPS przewiduje łącznie 10 minut. Przy każdym starcie czeka do 180 sekund na lokalne API, aby serwer mógł wykonać migracje. Każda z dwóch prób HTTPS ma osobny limit 30 sekund.

Na przywrócenie SQLite aktualizator rezerwuje kolejne 10 minut lub trzykrotność zmierzonego czasu wykonania i sprawdzenia kopii, jeśli to więcej. Zaokrągla wynik w górę do pełnej minuty. Przy kopii trwającej 7 minut i 58 sekund łączna rezerwa wynosi 34 minuty. To oszacowanie uwzględnia trzy pełne kontrole spójności bazy podczas wycofywania zmian. Jeśli brakuje czasu lub nie można odczytać limitu zadania, obecny Hub pozostaje uruchomiony. W `updater.log` znajdziesz czas wykonania kopii, a przy odmowie podmiany także wymaganą rezerwę i pozostały czas.

Na starszym hoście sprawdź limit poleceniem `(Get-ScheduledTask -TaskName 'FullMagValid-Updater' -TaskPath '\').Settings.ExecutionTimeLimit`. Jeśli wynosi 30 minut (`PT30M`), administrator Windows może po zakończeniu bieżącej próby ustawić 1 godzinę w ustawieniach tego zadania i ponowić aktualizację ręcznie przy pustej kolejce.

Dopóki proces aktualizacji trzyma blokadę, panel pokazuje bieżący etap. Gdy nie ma już działającego właściciela blokady, Hub uznaje niedokończoną próbę za przerwaną po **65 minutach** od jej rozpoczęcia. Zmiana etapu nie zeruje tego czasu. Ten sam próg chroni oczekującą aktualizację przed równoległą instalacją.

### Czas sprawdzania kopii SQLite

W `updater.log` wpis `SQLite copy` podaje oddzielnie czas kopiowania i sprawdzenia gotowego pliku (`quick_check`). Przy odzyskiwaniu bazy trzy wpisy `SQLite integrity_check` dotyczą kolejno kopii, pliku tymczasowego i przywróconej bazy. Odczyty sprawdzające mogą korzystać z [mapowania pliku przez SQLite](https://www.sqlite.org/mmap.html) do 1 GiB. Pole `mmap_size` pokazuje limit połączenia w bajtach. Wartość zero oznacza zwykły odczyt. Aktualizator zamyka połączenie przed przeniesieniem pliku. Ustawienie nie dotyczy działającej bazy Hubu.

SQLite może pominąć reguły `CHECK` przy wczytywaniu schematu z uchwytu tylko do odczytu. Dlatego przed podmianą bazy aktualizator otwiera do pełnej kontroli osobny, tymczasowy plik z opcją `query_only=ON`, która blokuje zapisy SQL. Oryginał kopii i przywróconą bazę sprawdza przez uchwyty tylko do odczytu.

### Przerwanie zadania podczas tworzenia kopii

Nowy skrypt zapisuje kopię w katalogu roboczym z członem `.partial-` w nazwie. Do pięciu ostatnich kopii wlicza tylko opublikowane pliki bez towarzyszącego dziennika. Po zatrzymaniu starszego aktualizatora plik z sąsiednim `-journal` może być niekompletny. Przed użyciem kopii do odzyskiwania sprawdź jej spójność.

## Logi i diagnostyka

- Serwer Node: `F:\FullMagValid\logs\server.log`
- Reverse proxy / ACME TLS: `F:\FullMagValid\logs\caddy.log`
- Aktualizator Hubu: `F:\FullMagValid\logs\updater.log` i `F:\FullMagValid\data\update-status.json`
- Status usług: `Get-ScheduledTask -TaskName "FullMagValid-*"`
- Restart: `Stop-ScheduledTask "FullMagValid-Server"; Start-ScheduledTask "FullMagValid-Server"`
