# Fullmag · Masterplan ograniczenia zajętości dysku w DEV · P0–P4

> Plan wdrożenia dla zespołu pracującego równolegle. Status **w realizacji**. [Stan kodu, weryfikacja i pozostałe warunki odbioru](fullmag-dev-storage-progress.md). Dokument nie uruchamia retencji i nie stanowi zgody na kasowanie historycznych danych. Przy realizacji poszczególnych zadań stosować `executing-plans` lub `subagent-driven-development` zgodnie z regułami repozytorium. Pola wyboru dotyczą całych warunków odbioru. Częściowe wyniki zapisujemy w raporcie.

**Zakres bieżącego odbioru** — zgodnie z decyzją użytkownika pomiary i wdrożenie dotyczą rootless Podmana. [Wyniki T01–T16](fullmag-dev-storage-progress.md#macierz-t01t16) oddzielają dowody z magazynu od pełnych przebiegów aplikacji. [Przydziały i pilotaż](fullmag-dev-storage-progress.md#przydziały-na-podmanie-i-obserwacja) obejmują działający dziennik dla współpracujących procesów i rozpoczętą obserwację do 13 stycznia 2027. Zachowujemy w planie wymagania zgodności z innymi silnikami. Nie są one dowodem osobnej kwalifikacji.

**Cel** — po rozgrzaniu cache i zamknięciu kolejnych worktree koszt odtwarzalnych danych ma zależeć od czynnych grup, utrzymywanych pakietów i ustalonego budżetu. Liczba zakończonych zadań nie powinna wpływać na rozmiar pakietów. Użytkownik zachowuje wyniki, możliwość wznowienia pracy i identyfikację kodu, a agenci nadal budują równolegle.

**Architektura** — jedna procedura zamknięcia grupy, wspólne zasady pomiaru dla Dockera, Podmana i TestLaba, małe pakiety DEV, jawne referencje oraz budżet na nowe zapisy. Dopuszczenie operacji i potwierdzenie zwolnienia bajtów są rozdzielone. Niepewność co do właściciela zatrzymuje usuwanie danego zasobu.

**Technologie** — Python, Rust/Cargo, CMake, ELF/DWARF, Docker Compose, Docker Engine i jego builder, rootless Podman na Linux/WSL, Next.js/pnpm, TestLab w Node.js. Projekt zachowuje dwie stałe usługi aplikacji.

**Podstawa** — `AGENTS.md`, `docs/adr/0061-docker-development-build-and-runtime-container.md`, `0064-docker-development-linux-wsl-host.md`, `0067-docker-dev-group-isolation.md`, `0076-single-private-volume-per-dev-group.md`, `docs/guides/shared-build-storage.md`, `docs/guides/fullmag-build-storage-governance.md` i `docs/guides/docker-build-storage-lifecycle.md`. Numery ADR bez katalogu odnoszą się do `docs/adr/`. Ścieżki w planie są względem katalogu głównego repozytorium. Nazwy nowych modułów, progów i poleceń są propozycjami do wdrożenia.

## Spis treści

1. [Decyzje i punkt odniesienia](#decyzje)
2. [Warunki bezpieczeństwa i przegląd ryzyka](#warunki)
3. [Podział pracy i kolejność integracji](#kolejnosc)
4. [P0 · Bezpieczny cykl życia](#p0)
5. [P1 · Rozmiar pakietu](#p1)
6. [P2 · Współdzielenie i pochodzenie binariów](#p2)
7. [P3 · Retencja, współbieżność i miejsce na dysku](#p3)
8. [P4 · Testy, zależności i pozostałe zapisy](#p4)
9. [Migracja historycznych danych](#migracja)
10. [Weryfikacja poprawności i wydajności](#testy)
11. [Wdrożenie, wycofanie i kryteria zamknięcia](#odbior)
12. [Mapa pokrycia audytu](#pokrycie)

<a id="decyzje"></a>
## 1. Decyzje i punkt odniesienia

### Jak korzystać z planu

Pierwsze zmiany obejmują zabezpieczenie operacji usuwania i kontrolę ich zasięgu w [P0](#p0). Równolegle można mierzyć [warianty pakowania](#p1). Osoba planująca obciążenie hosta znajdzie regułę przydziału i przykład liczbowy w [P3.3](#przydzial). Pracę na oryginalnym dysku 534,18 GB prowadzić według [M1–M4](#migracja) dopiero po uzyskaniu odpowiednich dowodów. [Mapa pokrycia](#pokrycie) łączy wynik audytu z zadaniem oraz testem.

**Słownik operacyjny.** Grupa oznacza projekt Compose przypisany do checkoutu. Generacja pakietu to jedna opublikowana wersja backendu. Rollback jest poprzednią zweryfikowaną wersją. Pin to jawne powiązanie chroniące konkretny zasób. Lease potwierdza prawo aktywnej operacji do korzystania z zasobu. Drain oznacza potwierdzone wygaszenie pracy po zamknięciu przyjmowania nowych zadań. Receipt jest trwałym zapisem wyniku i jego dowodów. GC to mechanizm oceny i usuwania wyłącznie zbędnych danych.

### Co trzeba osiągnąć

1. **Po zamknięciu środowiska nie zostaje żadna nieuzasadniona kopia pakietu ani prywatny target.** Zachowane rekordy zarządzania mają własną inwentaryzację i powód ochrony. Oddzielnie raportujemy, czy wolumen fizycznie istnieje.
2. **Każda czynna grupa zachowuje działającą wersję i bezpośredni zweryfikowany rollback**, o ile poprzednia wersja istnieje. Starsze generacje z rzeczywistym przypięciem pozostają chronione i widoczne.
3. **Praca na tych samych wejściach ma skutkować pojedynczą kompilacją w obrębie zgodnego magazynu.** Inne klucze mogą budować jednocześnie, jeśli wystarcza miejsca. Grupy mogą pracować na różnych wersjach repozytorium.
4. **Nie dokładamy pełnego skanu ani ponownego hashowania całego magazynu do startu API.** Ograniczenia miejsca działają przed rezerwacją kosztownej pracy. Weryfikacja faktycznie używanego pakietu pozostaje obowiązkowa.
5. **Ochrona danych i wydajność są bramkami wdrożenia.** Każda zmiana wymagająca pełnego pomiaru pozostaje wyłączona, gdy brakuje dowodu lub występuje powtarzalna regresja.
6. **Przy braku miejsca zachowujemy możliwość diagnostyki, zapisu, bezpiecznego zatrzymania i odzyskania.** Jeśli bezpiecznie nie da się wykonać nowego buildu, czeka tylko ta operacja. Użytkownik dostaje powód, brakującą liczbę bajtów i identyfikator blokady.

### Jak czytać liczby z audytu

| Sygnał | Wartość i zakres dowodu | Wniosek projektowy |
|---|---|---|
| Historyczny raport użytkownika | 534,18 GB w `…4881c0403b693b235f4eadec` i 5,79 GB w `…fbbfe4de7790b20f7fe28bd8` | Dwa osobne cele inwentaryzacji. Nie sumować ponownie z podkatalogami |
| 20 największych katalogów grup | 311,35 GB według ścieżek, 27 starszych wersji, tylko 8 ponad politykę jednego rollbacku | Usunięcie nadmiarowych backupów nie wystarczy do opanowania wzrostu |
| 16 rozpoznanych wolumenów prywatnych | 153,85 GB, w tym 53,56 GB Cargo i 43,05 GB testów | Oddzielny budżet prywatnych zapisów |
| Próbka z innego Podmana | `…042190e38e896216f9ae7148`, 102,51 GB według ścieżek i 64,05 GB unikalnych bloków plików, czyli 59,65 GiB | Zliczać raz na urządzenie i inode. Samo odpięcie nazwy może odzyskać 0 B |
| Zawartość tej próbki | 38,46 GB wspólnych, 12,79 GB tylko w grupach, 12,80 GB tylko w `artifacts` | Limit 8 wpisów / 64 GiB logicznych w `artifacts` nie kontroluje całego wolumenu |
| Pakiet DEV na badanym masterze | 6,427 GB, w tym 5,207 GB DWARF. Jedna próbka sekcji 430,61 MB po kompresji w pamięci 72,22 MB | Sprawdzić kompresję i pełną diagnostykę w zbudowanej aplikacji. Cel poniżej 2,00 GB wymaga dowodu |
| Współdzielenie | Dwa pakiety po 6 398 619 708 B z tym samym commitem i wejściami różniącymi się tylko ID obrazu toolchaina | Zacząć od wspólnego, identycznego obrazu. Nie zakładać zgodności na podstawie rozmiaru |
| Sprawdzenie mountów | 5 z 5 obserwowanych backendów odrzuconych przez walidator na danych zgodności Docker API, 5 z 5 uznanych po potwierdzeniu natywnym Podmana | Jedna ścieżka dowodu przy starcie, kontroli, zamknięciu i wznowieniu |
| Prywatne testy | 22,72 GB w `test-target` aktywnej grupy, w tym 16,06 GB incremental | Ustalić autora i rejestrować zapisy przed utworzeniem. Sama nazwa nie kwalifikuje do usunięcia |

Pomiary dotyczą różnych środowisk. Oryginalny dysk 534,18 GB pozostaje **NOT VERIFIED**. Nie zakładamy, że 81% jego danych stanowi DWARF. GB oznacza 10⁹ B, GiB oznacza 2³⁰ B. Wszystkie kontrakty przekazują całkowite liczby bajtów.

Baza audytu to `master` na `dd5369523336837ce99c4bb01517f056b0a6f865` oraz osobna gałąź `codex/podman-dev` na `a0b8b40ac771e56f92115d5181f043ab089b3de7` z lokalnymi zmianami. W chwili planowania gałąź Podmana miała 12 własnych commitów i brakowało jej 163 commitów mastera. To źródło sprawdzonych pomysłów i przypadków testowych. Przed implementacją ustalić aktualny stan upstream, uzgodnić własność zmienionych plików i wykonywać integrację na aktualnej bazie, bez nadpisywania aktywnej gałęzi. Podczas planowania na gałęzi Podmana pojawiła się także robocza zmiana potwierdzania mountów w `scripts/docker_dev_codegen.py`. Uwzględnić jej aktualny stan przy wydzieleniu wspólnego adaptera P0.1, unikając równoległych implementacji.

<a id="warunki"></a>
## 2. Warunki bezpieczeństwa i przegląd ryzyka

### Ograniczenia globalne

- Jeden wątek implementacyjny ma własny zarejestrowany worktree, branch, grupę Compose oraz port. `fullmag-master` jest grupą referencyjną. Start i build wyłącznie przez istniejący launcher i zarządzane recepty, z checkoutu przypisanego do obu etapów.
- Dokładnie jeden prywatny `BuildControl.volume` na grupę, stabilny wobec zmian profilu i toolchaina. Root pozostaje na miejscu. `private/backend`, `private/frontend` i `private/ledger` zachowują granice ADR 0076. Frontend nie otrzymuje dostępu do roota, backendu, ledgera ani socketu silnika.
- Jedna stała usługa `backend` kompiluje i uruchamia aplikację, druga obsługuje frontend i HMR. Dopuszczone są dotychczasowe zarządzane, krótkotrwałe operacje techniczne, bez dodatkowego demona i bez osobnej usługi budującej aplikację.
- Zależności, jednoznaczne dowody operacji, techniczne logi, staging i cache zostają w magazynie silnika. Na hoście pozostają wymagane rejestry operacyjne oraz dane użytkownika. Nie przenosimy danych technicznych buildu do `FULLMAG_PROJECT_STORAGE_ROOT`.
- Każde zarządzane odtworzenie porównuje istniejące mounty z żądanymi, także wcześniej przyznany `FULLMAG_SCRIPT_OUTPUT_DIRECTORY` z procesu. Źródła RO, jedynie przyznane poddrzewo RW. Przed Prepare sprawdzić w kontenerze wszystkie przypięte wejścia i aliasy przed pobraniem blokady.
- Zachować odrębne kontrakty Windows i Linux/WSL, dowody ścieżek użytkownika, skrypty, samowystarczalne Zarr, checkpointy, projekty, sesje, ustawienia, historię, logi i informacje potrzebne do odtworzenia. Żadna procedura P0–P4 nie przenosi obrazów ext4 ani nie kompaktuje VHDX.
- Nie usuwać aktywnego lub nierozpoznanego ownera, lease, locka, ledgera ani jego rezerwacji. Nie wnioskować o zbędności z daty, PID, nazwy katalogu, odłączenia worktree czy stanu `Exited`. Wymagać aktualnego potwierdzenia korzystających agentów przed kasowaniem ich Cargo targetów. Brak czynnych procesów jest osobnym dowodem.
- Pełna historia kodu wytwarzającego binaria pozostaje weryfikowalna. Zachować rozróżnienie żądania, wyboru i rzeczywistego wykonania dla FDM CPU, FDM GPU, FEM CPU, FEM GPU oraz `auto`. Bez cichego fallbacku. Bez zmian fizyki, API użytkownika, bramek wydania i kwalifikacji naukowej.
- Zakaz globalnego prune, usuwania całego `fullmag-shared-*`, zbiorczego usuwania wolumenów, dotykania obcych grup i kopiowania mutable cache pomiędzy nimi. Rekord sukcesu nie uchyla bieżącej blokady.
- Zmiana kontraktu współdzielonego wymaga kompatybilnego rozszerzenia i testu ze starszymi klientami. Stare grupy pozostają czynne. Jeśli stary zapisujący nie respektuje nowego mechanizmu, w jego obszarze działa zachowawczy wariant współistnienia.

### Pięć przypadków do niezależnego przeglądu

| Ryzyko | Oczekiwany wynik | Test odpowiedzialny |
|---|---|---|
| Przełączenie silnika lub namespace po wygenerowaniu planu | Zero mutacji na obu silnikach, wymagany nowy plan | P0.1, P0.4 |
| Nowy start tej samej grupy między odczytem lease a usunięciem kontenera | Dokładnie jeden zwycięzca, spójne zamknięcie albo odroczenie | P0.3 |
| Pakiet istnieje w rollbacku i znika z indeksu podczas kolejnego restore | Nienaruszony rollback, ponowne użycie po dowodzie albo bezpieczna odmowa | P2.2, P3.2 |
| Commit UI zachowuje kod backendu, ale zmienia kwalifikację lub stan clean/dirty | Zachowana tożsamość faktycznego producenta, odrzucenie nieuprawnionej kwalifikacji | P2.3 |
| Trzech agentów widzi jednocześnie ostatnie wolne miejsce, jeden zostaje przerwany | Brak podwójnego przydziału i brak przedwczesnego zwolnienia rezerwacji | P3.3, P3.4 |

<a id="kolejnosc"></a>
## 3. Podział pracy i kolejność integracji

Priorytet P0–P4 określa obszar. Wcześnie wprowadzamy pomiary, ochronę przed przepełnieniem i kontrolę TestLaba, żeby kolejne eksperymenty nie pogłębiały problemu.

| Fala | Prace możliwe równolegle | Warunek przejścia |
|---|---|---|
| A · Zabezpieczenie | P0.0, P0.1, pomiary bazowe, spis zapisów P4.1 | Brak drogi usuwającej zasoby z pominięciem kwalifikacji, pewny wybór silnika |
| B · Dowody | P0.2, kontrolowane próby P1.1, P3.3 w trybie obliczeń bez egzekwowania | Rachunek bajtów uzgodniony z systemem plików, zatwierdzone schematy dowodów |
| C · Zamykanie | P0.3–P0.5, P1.2, P4.2, rejestracja zaległości P3.1 | Bezpieczne zamknięcie i wznowienie jednej grupy na obu silnikach |
| D · Ograniczenie wzrostu | P3.2–P3.5, P4.3–P4.4, P2.1, pomiar P1.3 | Budżety egzekwowane na nowych zapisach, kompletne pokrycie autorów zapisów i ochrona przypięć |
| E · Ponowne użycie | P2.2–P2.4, kontrolowane odzyskanie pierwszej historycznej grupy | Potwierdzony brak utraty danych i regresji, także przy starym kliencie |
| F · Udostępnienie | Macierz silników, test długotrwały, migracja kolejnych grup, dokumentacja | Pełny odbiór z rozdziału 11 |

**Podział odpowiedzialności.** Agent A prowadzi adaptery silnika i zamykanie. B odpowiada za ELF, klucze i odtwarzanie pakietów. C odpowiada za inwentaryzację, budżety, kolejkę i kontrolę TestLaba. D prowadzi rejestr zapisów, kwalifikację oraz niezależne testy awarii. Przy mniejszym zespole łączyć role, zachowując oddzielne review zmian usuwających dane. Wersje kontraktów ustalać przed równoległą pracą.

Wspólne pliki `backend_dev.py`, `docker_volume_dev.py`, `docker_build_control.py`, `docker_volume_checks.py` i `justfile` mają na daną falę jednego integratora. Pozostali agenci dostarczają moduły z uzgodnionym interfejsem i testy. Każdy logiczny etap kończy osobny sprawdzony commit. Przed każdym commitem przegląd zmian i osobna kontrola `git diff --cached --name-only`. Integracja według procedury worktree, z zachowaniem aktywnych zasobów innych agentów.

**Zasada wykonania każdego zadania.** Najpierw dodać wskazaną regresję i wykazać jej porażkę z oczekiwanego powodu na starej implementacji. Następnie wprowadzić zmianę, wykazać przejście tej regresji oraz powiązanych testów, zapisać rezultat i ograniczenia, dopiero wtedy commit. Przypadki destrukcyjne wyłącznie na przygotowanych, odtwarzalnych grupach testowych. Przewidziane komendy w rozdziale 10.

<a id="p0"></a>
## 4. P0 · Jeden bezpieczny cykl życia grupy

### P0.0 · Natychmiast zamknąć drogi omijające kwalifikację

**Miejsca zmian** — `scripts/worktree_lifecycle.py` (`gc_worktrees`, `trim_docker_cache`, usunięcie control, wynik CLI), `justfile`, `testlab/adapters/fullmag-provisioner/{build-inventory,slot-pool,server}.mjs`. Wykonać przed próbami porządkowania istniejącego środowiska.

- [ ] Zmienić regresje w `scripts/test_worktree_lifecycle.py`, w szczególności oczekiwania wokół wierszy 428, 641 i 765. Dla czystego zmergowanego worktree z wolumenem control i pakietem grupy wymagać zera bezpośrednich operacji usuwania control. Po błędzie wymagać pozostawienia checkoutu i brancha.
- [ ] Zachować domyślny dry-run, ale rozdzielić `eligible`, `retained`, `blocked` i `unknown`. Do P0.3 droga wykonawcza dla niezintegrowanej klasy celów kończy się jawnym `blocked`. Każdy błąd zastosowania ma skutkować kodem niezerowym i listą pozostałych zasobów. Bezpieczne pominięcie obcej grupy w raporcie pozostaje wynikiem poprawnym.
- [ ] Wyłączyć domyślne wywołania nieselektywnego `builder prune`, odrębnego GC pakietów w TestLabie oraz `--remove-retired-control-volume` przy wycofywaniu slotu. Zablokować te drogi również przy presji dyskowej, pracy okresowej i w wywołaniu bez `just`. Pozostawić bezpieczną inwentaryzację.
- [ ] Dodać testy w `testlab/workers/solver/test/provisioner-build-inventory.test.ts` i `provisioner-slot-pool.test.ts` dla końca buildu, TTL slotu, braku miejsca i błędu silnika. Test wykazuje zachowanie zasobów obcego projektu, właściwego checkoutu oraz ostatniego dobrego pakietu.

**Odbiór** — przechwycona lista komend modyfikujących zawiera wyłącznie zakwalifikowane cele. Dry-run niczego nie tworzy i nie usuwa, również pomocniczych wolumenów. Zmiana ochronna pozostaje włączona przy wycofaniu optymalizacji.

### P0.1 · Ten sam silnik i dowód mountów przez całą operację

**Miejsca zmian** — `scripts/docker_dev_host.py`, `docker_build_control.py`, `docker_volume_dev.py`, `docker_cache_retirement.py`, `docker_worktree_finish.py`, `worktree_lifecycle.py`, `docker_volume_fresh_runtime.py`, `docker_result_archive.py`, `setup_docker.py`, `.env.example`. Nowy wspólny moduł `scripts/docker_engine_inventory.py`.

- [ ] Wprowadzić `resolve_engine(main_checkout) -> EngineBinding` i `inspect_consumers(binding, ids, include_stopped=True) -> ConsumerSnapshot`. Związać typ silnika, endpoint, stabilny skrót magazynu, możliwości, użytkownika i sesję. Dla Dockera Windows zachować `desktop-linux`, dla Linux/WSL bieżący zatwierdzony endpoint. Dla rootless Podmana wykorzystać zweryfikowane ustawienia socketu i tożsamość graph root z gałęzi Podmana.
- [ ] Obsłużyć pierwszeństwo jawnego środowiska nad `.env` głównego checkoutu. Przypiąć wynik na czas próby i porównać przed każdą mutacją i wznowieniem. Odrzucić niejednoznaczny wybór, podmianę store, sprzeczne konteksty oraz niedostępny silnik. Brak kontaktu z silnikiem nigdy nie oznacza pustego magazynu.
- [ ] Zastąpić surowe wywołania `docker` i samodzielny wybór silnika w konsumujących narzędziach wspólnym adapterem. Podman ma używać tego samego socketu dla interfejsu zgodności i natywnego odczytu. Zachować istniejące ograniczenia wersji i uzupełnić je testem możliwości obsługi podkatalogów na zarządzanym syntetycznym wolumenie.
- [ ] Łączyć odpowiedzi po pełnym ID kontenera i celu każdego mountu. Zgodne mają być typ, źródło, nazwa, tryb RW, subpath i docelowa rola. Potwierdzić parę root `/opt/fullmag/shared-backend` i `/opt/fullmag/package` → `groups/<unit_key>`. Zweryfikować aliasy bindów, ścieżki WSL, zatrzymane kontenery, initializer, skaner i helpery. Brakujący lub podwojony wpis wymaga ponownego pełnego spisu lub blokady.
- [ ] W `scripts/test_docker_dev_host.py`, `test_docker_group_storage.py`, `test_docker_cache_retirement.py` i nowym `test_docker_engine_inventory.py` odwzorować pięć obserwacji Podmana. Dodać próbę rotacji socketu, fałszywą etykietę helpera, brak natywnego subpath, znikający kontener i niespójny odczyt. Własność potwierdzać niezależnie od nazwy i etykiety.

**Odbiór** — dla poprawnych obserwacji oba silniki wydają równoważną decyzję. W każdym negatywnym przypadku zero usuniętych zasobów. Test rzeczywisty obejmuje czynną grupę sąsiednią i odrębny kontener `Exited`.

### P0.2 · Rachunek bajtów i wykrywanie zapomnianych grup

**Miejsca zmian** — nowy `scripts/docker_storage_inventory.py` i odczytowy moduł `docker/all-in-one/backend_storage_inventory.py`, integracja z `scripts/docker_shared_build_storage.py`, `docker_backend_volume_cache.py`, `docker_worktree_finish.py`, `fullmag_storage.py` oraz TestLabem.

- [ ] Udostępnić `scan_storage(binding, scope, mode) -> InventoryV1`. `fast` czyta ostatni spójny wynik i zmiany w katalogach. `deep` przechodzi drzewo metadanych w zarządzanym, istniejącym kontekście silnika. Skan tylko do odczytu nie może wywoływać konstruktorów tworzących pliki ani automatycznego tworzenia wolumenu przy montowaniu. Brak dostępnego bezpiecznego odczytu daje `unknown`.
- [ ] Powiązać historyczne ID projektu źródeł i projektu cache, nazwę projektu Compose, ścieżkę źródeł, generację worktree, namespaces, ledger, etykiety wolumenów, `backend/group-storage.json`, receipt publikacji, marker katalogu i wszystkich konsumentów. Uwzględnić stare prywatne wolumeny oraz aktualny układ ADR 0076. Nie zakładać, że różne sufiksy `shared-packages` można scalić.
- [ ] Objąć `artifacts`, `groups` z podziałem na current, backup, kandydatów i kwarantannę, `staging`, pozostałe pliki, prywatne poddrzewa, wspólne zależności, dane kontroli oraz osobno obrazy, builder i warstwy zapisu kontenerów. Identyfikować równoległe zmiany podczas skanu. Skan niestabilny pozostaje diagnostyczny.
- [ ] Dodać klasy `protected`, `active`, `eligible`, `unknown` z przyczyną, właścicielem i warunkiem ponownej oceny. Dla zbioru kandydatów liczyć bloki możliwe do odzyskania dopiero po odpięciu **ostatniego** znanego linku. Nie sumować przyrostowych szacunków z niezależnych planów.
- [ ] Nowy `scripts/test_docker_storage_inventory.py` ma sprawdzić dwa linki w grupach i jeden w indeksie, nieznany czwarty link, plik rzadki, inode o tym samym numerze na innym urządzeniu, podwójny widok mountu, dowiązanie symboliczne, zmianę w trakcie skanu i otwarty plik po unlink. Odtworzyć również rachunek próbki 64 047 095 808 B z metadanych, bez tworzenia wielkich plików.

**Kontrakt pomiaru.** Kluczem obserwacji jest magazyn, tożsamość systemu plików i para `st_dev/st_ino` w obrębie spójnego odczytu. Nie przenosić surowego `st_dev` między niezależnymi przestrzeniami montowań bez dowodu ich zgodności. Raportować `logical_bytes`, `allocated_unique_bytes` z `st_blocks × 512`, `shared_link_bytes`, `pinned_bytes`, `estimated_reclaimable_bytes`, `unknown_bytes`, `free_before/after` oraz jakość odczytu. Oddzielić metadane katalogów. Przy współdzielonych extentach, kompresji, warstwach obrazów lub otwartych plikach rachunek inode jest estymacją fizycznego odzysku. Rzeczywisty efekt mierzyć osobno na systemie plików silnika, nośniku hosta i ewentualnym VHDX. Przy równoległych zapisach oznaczyć zakłócenie.

### P0.3 · Jedna transakcja zamykania

**Miejsca zmian** — `scripts/worktree_lifecycle.py`, `fullmag_storage.py`, `docker_dev_up.py`, `docker_build_control.py`, `docker_worktree_finish.py`, `docker_cache_retirement.py` i `docker/all-in-one/backend_group_retirement.py`. Wydzielić `scripts/docker_group_close.py`. Wszystkie wejścia korzystają z `plan_close(identity, inventory) -> ClosePlanV2` i `execute_close(plan, expected_sha256, resume=None) -> CloseReceiptV2`.

- [ ] Pod wspólną bramką grupy sprawdzić zarejestrowanego właściciela, generację, pracę agentów, źródła, branch, pełny HEAD, scalenie albo jawny dowód uprawnienia do porzucenia. Oddzielić zamknięcie aktywnej grupy od wycofania jednorazowego slotu TestLaba. Cudze lub brudne checkouty kwalifikować wyłącznie do odczytu.
- [ ] Bramką objąć także start przed powstaniem wolumenu, ponowną rejestrację oraz ścieżkę `no-docker-state`. Zastąpić odczyt lease i niezależne zatrzymanie kontenerów pojedynczą operacją `BuildControl.operation("cache-retirement")` z zachowaniem tożsamości `operation.lock`. W jej obrębie przed pierwszą zmianą usług opublikować trwały plan i zgodny znacznik `cache-retirement/closing.json`. Nie otwierać zagnieżdżonej operacji stop lub recreate.
- [ ] Zamykanie stanowi barierę dla nowego startu i testów w tej generacji. Mechanizm zatrzymania ma zapisać projekt, sprawdzić aktywne i oczekujące runy, potwierdzić native drain, zachować dokumenty i potwierdzenie tożsamości właściciela. Trwający Solve, nieznany owner lub stan po niepotwierdzonym sygnale dają `blocked`. Nigdy nie powtarzać Solve. Prawidłowo zatrzymane kontenery uwzględnić nadal jako konsumentów.
- [ ] Ponownie sprawdzić dokładne ID usług i helperów, mounty, lease oraz referencje. Usunąć tylko zakwalifikowane kontenery i sieć jednej grupy. Ponownie zinwentaryzować. Wycofać odtwarzalne poddrzewa i pełny zbiór znanych namespace pakietów z dziennikiem. Prywatne tagi usuwać po kontroli wszystkich pinów obrazu. Domknąć dozwolone dane efemeryczne hosta.
- [ ] Niezależnie potwierdzić usunięcie celów, wykazać pozostałe chronione zasoby i zapisać dowód przed odłączeniem checkoutu. Oznaczyć oddzielnie `resources_retired`, `checkout_removed`, `branch_removed` i `control_preserved`. Następny krok Git tylko po zielonej kontroli poprzedniego, zgodnie z żądaniem i cyklem integracji. Błąd zatrzymuje dalsze działania grupy.
- [ ] `worktree-gc` jedynie wybiera kandydatów i zleca ten sam protokół. `worktree-finish` dla grupy już zatrzymanej używa jego wspólnej części. Aktywny, zahibernowany lub niezidentyfikowany cel pozostaje. Użytkownik może nadal zamknąć inną, niezależną grupę.
- [ ] W `test_worktree_lifecycle.py`, `test_docker_worktree_finish.py`, `test_docker_cache_retirement.py`, `test_backend_group_retirement.py` dodać przeploty start/close, close/close i close/test. Sprawdzić śmierć procesu po każdym trwałym kroku, zmianę HEAD pod koniec, błąd sieci i niedokończone usunięcie plików efemerycznych.

**Stany i wznowienie** — `planned → fenced → drained → detached → retiring → verified → resources_retired → closed`. Każdy etap zawiera zestaw dowodów, a nie sam numer kroku. Po trwałym zamiarze nie cofać znacznika automatycznie. Przy przekroczeniu czasu zbadać rzeczywisty stan operacji w silniku. Wznawiać przy zgodnych pinach i dowodzie poprzedniej próby. Drugi przebieg po sukcesie ma zwrócić istniejące potwierdzenie i wykonać zero dodatkowych usunięć.

### P0.4 · Historia właścicieli, awarie i brak checkoutu

- [ ] W `fullmag_storage.register` oddzielić tożsamość generacji od bieżącego statusu zadania. Zachować historyczne mapowanie i referencję do potwierdzenia zamknięcia w istniejącym rejestrze operacyjnym. Nie dziedziczyć starego `base_commit` ani `created_at` przy nowej generacji. Powtórne użycie ścieżki nie może przyznać uprawnienia do starego cache.
- [ ] W `docker_cache_retirement._private_group_registry` zrekonstruować `prepared_group_owner` tylko po niezależnej walidacji markera, bieżącego namespace, operacji i identyfikatorów źródła. Zachować ścisłą równość profilu i kompatybilny odczyt poprzedniego formatu. Nie przepisywać dawnych etykiet.
- [ ] Rozszerzyć `scripts/docker_completed_cache_reconcile.py` o oddzielną kwalifikację historycznego `groups/<unit_key>`. Pusty zbiór zwrócony przez rejestr wymaga porównania z rzeczywistym spisem. Szybka ścieżka bez stanu pozostaje dostępna bez tworzenia control przy pozytywnym dowodzie braku przypisanych zasobów. Nierozstrzygnięte historyczne mapowanie ma własny wynik.
- [ ] Dla nowych helperów przekazywać ustrukturyzowany kod przyczyny zamiast porównania numerów linii tracebacku w `_group_store_busy_helper`. Zachować dokładny czytnik starych dowodów, wersję helpera i SHA kodu przy wznowieniu. Nie obniżać kontroli zgodności z obrazem.
- [ ] Rozszerzyć `test_fullmag_storage.py`, `test_docker_group_backend_cache.py`, `test_docker_completed_cache_reconcile.py`, `test_docker_retirement_crash_boundary.py` i `test_docker_orphaned_lease.py` o ponowne użycie ID, pusty rejestr z pozostałym pakietem, niepusty namespace i błąd po częściowym wycofaniu. Wznowienie przez `attempt@receipt_sha256` pozostawia oryginalny dowód.

### P0.5 · Ochrona control i ledgera

- [ ] W `scripts/worktree_lifecycle.py`, `scripts/docker_volume_fresh_runtime.py` i TestLabie pozostawić control z ledgerem po zwykłym zamknięciu. Osobno wykazać jego zawartość, liczbę bajtów, retencję i możliwość późniejszego eksportu. Usunięcie cache i fizyczne usunięcie prywatnego wolumenu to dwa odrębne wyniki.
- [ ] Jeśli osobna procedura ma wycofać cały wolumen, wymagać autoryzacji oraz odczytanego zwrotnie archiwum poza tym wolumenem. Zachować niezbędne techniczne rekordy w zatwierdzonym magazynie silnika. Potwierdzić dokumenty użytkownika i wznowienie z WSL lub samowystarczalnego Zarr. Kopia w `runtime-archives/...` na tym samym wolumenie nie spełnia tego warunku.
- [ ] W teście kontrolnie odtworzyć syntetyczne dane i powiązania z archiwum. Podmiana jednej sumy, brak części ledgera, aktywna blokada, brak potwierdzenia eksportu albo istniejąca referencja uniemożliwia usunięcie. Przy braku wdrożonej ścieżki archiwizacji pozostawić `control_preserved` wraz z powodem.


### Dodatkowe warunki transakcji P0.3 i P0.4

- `backend_group_retirement.py` wymaga dziennika v2 na poziomie pliku. Samo zachowanie numeru inode katalogu po awarii nie dowodzi niezmienności jego zawartości. Przed pierwszym unlink utrwalić manifest dopuszczonych względnych nazw, typów, tożsamości, trybów, rozmiarów i dowodów integralności oraz marker właściciela. Trwale zapisać zamiar, dopiero potem wykonywać zmiany. Wznawiać tylko potwierdzony podzbiór tej samej operacji. Nowy plik, nowy kandydat, podmieniony marker, rozpoczęta rotacja lub zmiana treści zatrzymują wznowienie. Marker usuwać ostatni. Osobno obsłużyć awarię po usunięciu markera i po usunięciu pustego katalogu. Dla niejednoznacznego v1 wymagana rekonstrukcja, bez domyślnego podnoszenia wersji.
- Przed mutacją korzystać z bezpiecznego przejścia po deskryptorach, bez podążania za symlinkami, przekraczania mountu ani ponownego rozwiązywania niezaufanej ścieżki. Odróżnić zmianę liczby linków zapieczętowanego pliku od podmiany pliku. Jeśli nie da się zagwarantować wyłączności zapisu danego katalogu, odroczyć usuwanie.
- Podczas zamykania pominąć w spisie wyłącznie potwierdzone ID własnych helperów aktualnej operacji. Istniejący helper `build-control` ma etykiety tej samej grupy. Zbiorczy stop usług objąłby również proces trzymający blokadę. Po operacji potwierdzić jego terminalny stan.
- Dla dry-run w `scripts/just_storage_shell.sh` i `scripts/just_worktree.py` wprowadzić odrębną ścieżkę odczytu. Nie uruchamiać `prepare-links`, `BuildControl.prepare`, inicjalizacji runtime ani zmian uid/mode. Dodać test wykrywający jakąkolwiek mutację. Wznowienie z zachowanego checkoutu musi wskazywać oryginalną generację i przypięty kod helpera.

<a id="p1"></a>
## 5. P1 · Zmniejszyć pakiet bez utraty diagnostyki

### P1.1 · Zmierzyć rzeczywistą cenę każdej strategii

**Miejsca zmian** — nowy `docker/all-in-one/backend_package_metrics.py`, `scripts/test_backend_package_metrics.py`, `Makefile`, `Cargo.toml`, `docker/all-in-one/backend_dev.py` oraz recepta pomiarowa w `justfile`. Pomiary wyłącznie na przygotowanym środowisku testowym.

- [ ] Zdefiniować `measure_package(root, verified_manifest) -> PackageMetricsV1`. Dla każdego programu, rozszerzenia Python i biblioteki podać rozmiar logiczny i zaalokowany, sekcje ładowalne, DWARF, symbole, ścieżki aliasów, liczbę inode, identyfikator buildu i dokładny profil. Rozróżnić pliki skompresowane, brakujące sekcje, `NOBITS` i tablice symboli. Odczytywać nagłówki, nie uruchamiać analizowanych plików.
- [ ] Zmierzyć na tych samych wejściach wariant bazowy, kompresję sekcji przy linkowaniu, kompresję w prywatnym kandydacie oraz oddzielne symbole. Uwzględnić rozmiar wszystkich plików diagnostycznych, chwilowe kopie, czas CPU, zapisane bajty, czas linkowania, obliczania hashy, walidacji i startu.
- [ ] Zestawić także wariant z ograniczoną ilością informacji diagnostycznych dla wybranych procesów pomocniczych, wyłącznie jako eksperyment. Jeśli znika mapowanie funkcji, pliku lub wiersza potrzebne do diagnozy, wariant odpada. Nie zmieniać ustawień release.
- [ ] Sprawdzić dostępność narzędzi w przypiętym obrazie obu silników, a także awarię i brak miejsca w każdym wariancie. Brak narzędzia ma pozostawić poprzedni pakiet nienaruszony. Używać rzeczywistych narzędzi w ramach tego samego backendu.

**Decyzja** — preferować kompresję podczas linkowania, jeśli obsługują ją wszyscy wymagani czytelnicy i przechodzi pomiary. W przeciwnym razie użyć najlepszego zweryfikowanego wariantu. Sama zmiana miejsca zapisu 5 GB symboli nie daje oszczędności.

### P1.2 · Publikacja kompaktowa i diagnostyka

- [ ] Wprowadzić jawny profil pakowania DEV z wersją, algorytmem, wersjami narzędzi i flagami. Włączyć je do tożsamości pakietu i potwierdzenia buildu. Współistnienie profili nie może tworzyć osobnych prywatnych wolumenów. Test `test_backend_dev_build_policy.py` wymaga zmiany klucza po zmianie profilu.
- [ ] W `Makefile` i `backend_dev.py` ustalić kolejność końcowych zmian ELF. Po zakończeniu linkowania, ustawieniu wymaganych ścieżek bibliotek i kompresji przeprowadzić walidację, wyliczyć ostateczne hashe, zapieczętować i opublikować. Nigdy nie wykonywać transformacji na `current`, rollbacku ani istniejącym hardlinku. W razie błędu nie obracać pakietu.
- [ ] Jeśli symbolika jest oddzielna, utrzymywać wiązanie z SHA właściwego pliku i identyfikatorem buildu, kontrolę odczytu offline oraz referencje z potrzeb diagnostycznych. Brak dowodu symbolizacji blokuje publikację. Nie wysyłać symboli do zewnętrznej usługi.
- [ ] W kontrolowanej próbie odtworzyć znany stos błędu z API, workerów, CLI i rozszerzenia Python. Porównać jakość diagnostyki z bazą. Zweryfikować ładowanie natywnych bibliotek, ABI, RPATH, procesy potomne i obsługę przygotowania FEM po usunięciu scratch. Przejść macierz rozdziału 10.

**Cel P1** — mniej niż 2 000 000 000 B na typowy gotowy pakiet dla tego samego zestawu funkcji. Raportować też rozmiar łączny z symbolami. Niespełnienie celu oznacza otwartą optymalizację, bez cichego obniżenia zawartości lub jakości diagnostyki. Udokumentować różnice wynikające z profilu CPU/GPU.

### P1.3 · Aliasy bibliotek i bezpieczna deduplikacja

- [ ] W `backend_dev._flatten_package_library_aliases` i `backend_candidate_retirement.py` rozpoznać wyłącznie dopuszczone nazwy SONAME dla FDM/FEM. W przykładzie trzy kopie każdego zestawu dawały łącznie około 104 MB nadmiaru. Przed zmianą sprawdzić, czy konsument wymaga odrębnych inode, uprawnień lub copy-on-write.
- [ ] Najpierw dopuścić transakcyjnie linki wewnątrz jednego zapieczętowanego pakietu, tylko dla identycznych zweryfikowanych danych i trybów. Oddzielić etap od zwykłego przerwanego Make, dla którego obowiązuje `nlink=1`. Przed pierwszym linkiem zapisać trwały zamiar, po ostatnim kompletny spis. Sprawdzić przerwanie po każdym linku. Nie wykonywać `chmod` na wcześniej zapieczętowanym współdzielonym inode.
- [ ] Dalszą deduplikację plików pomiędzy pakietami dopuścić dopiero po P2.4 i pomiarze potencjalnych oszczędności po kompresji. Bez linków do zapisywalnego Cargo target, pomiędzy wolumenami lub pomiędzy odrębnymi silnikami. Jeśli koszt odczytu i obsługi awarii przekracza zysk, ograniczyć się do bezpiecznych aliasów.


<a id="p2"></a>
## 6. P2 · Zwiększyć rzeczywiste ponowne użycie

### P2.1 · Jeden zweryfikowany obraz zależności w obrębie magazynu

**Miejsca zmian** — `scripts/docker_build_control.py` (`_volume_build_tag`, `build_volume_toolchain`, `build_volume_runtime_images`), `bootstrap_docker_toolchain.py`, nowy `scripts/docker_toolchain_catalog.py` i testy `test_docker_toolchain_host_inputs.py`, `test_bootstrap_docker_toolchain.py`.

- [ ] Zdefiniować `resolve_toolchain(binding, inputs) -> VerifiedImage | Miss`. Pełny skrót wejść obejmuje właściwe wersje, treść Dockerfile i zależności, faktycznie przypiętą bazę, platformę, target, parametry buildu, dokładną architekturę CUDA oraz identyfikację buildera wpływającą na wynik. Nie używać skróconego tagu jako dowodu.
- [ ] Przy zimnym magazynie wybrać jednego producenta pod blokadą danego skrótu w obrębie silnika i projektu. Producent buduje w swojej grupie Compose przez zarządzaną receptę. Inne grupy czekają poza globalną blokadą, następnie niezależnie weryfikują obecność niezmiennego ID, właściwy manifest i kontrakt obrazu. Inny skrót może powstawać równolegle.
- [ ] Zachować osobne dowody i tagi konsumentów, gdzie są wymagane. Własność eksportu obrazu, etykiety oryginalnego projektu, przyznanie użycia obrazu oraz własność kontenera to różne informacje. Jeśli obecna walidacja żąda etykiety bieżącego projektu obrazu, dodać w ADR jawny, ściśle sprawdzany kontrakt producent–konsument. Nie przepisywać etykiet cudzego obrazu ani nie osłabiać kontroli kontenerów.
- [ ] Zarejestrować przypięcie przed użyciem i zweryfikować je po utworzeniu kontenera. Powiązać też zatrzymane kontenery, rollback, odtworzenie i aktywne kompilacje. Usunięcie grupy producenta zwalnia tylko jej własne odniesienie. Zachować trwały dowód producenta poza usuwalnym tagiem.
- [ ] Test trzech grup o tych samych wejściach wymaga jednego eksportu i wspólnego ID. Drugi test obejmuje zmianę obrazu bazowego, zmieniony profil CUDA, utratę producenta po eksporcie, ponowne użycie nazwy tagu oraz zamknięcie producenta przy aktywnych konsumentach. Brak zgodności daje odrębny build lub odmowę ze wskazaniem powodu.

**Granica** — Docker i Podman nie współdzielą fizycznych obrazów, inode ani blokad plików. Protokół i warunki walidacji są wspólne. Pakiet można wykorzystać ponownie w obrębie tego samego, potwierdzonego magazynu.

### P2.2 · Odszukać X po usunięciu X z katalogu cache

**Miejsca zmian** — `docker/all-in-one/backend_shared_store.py`, `backend_shared_recovery.py`, `backend_dev.py`, `backend_group_retirement.py` i `scripts/docker_shared_build_storage.py`. Nowy `docker/all-in-one/backend_package_index.py`.

- [ ] Zachować obecne `artifacts/<key>` jako ścieżkę v1. Obok `artifacts` i `groups` w istniejącym wolumenie pakietów dodać mały, wersjonowany `maintenance-v1/` z indeksami, intencjami i statusami. Nie wkładać nowych wpisów do struktur o ścisłej liście dozwolonych plików. Potwierdzić, że historyczny inicjalizator, GC i narzędzia recovery akceptują układ.
- [ ] Zdefiniować `lookup_exact(key) -> list[PackageLocator]`. Rekord zawiera grupę, generację, rodzaj powiązania, skrót inwentarza, SHA dowodu producenta i ostatnią potwierdzoną obserwację. Zero ścieżek bezwzględnych do ślepego użycia. Indeks jest odtwarzalny z potwierdzonych metadanych. Brak wpisu nigdy nie daje zgody na usunięcie.
- [ ] Przy trafieniu własnego current nie obracać pakietu. Następnie szukać w `artifacts`. Po braku dokładnego klucza wyszukać zweryfikowany odpowiednik w indeksie referencji. Dla nowych publikacji zachować niezmienny manifest producenta w historii metadanych, aby odtworzenie nie wymagało zgadywania. Przy braku pełnego historycznego dowodu pozostać przy ścisłym chybieniu.
- [ ] Przy przywracaniu z innej grupy stosować osobną krótką ochronę odczytu źródła i dowód stabilności generacji, rozpoznawane przez rotację i wycofanie. Wejść bez oczekiwania na obcą blokadę grupy. Jeśli ochrona nie jest dostępna, źródło jest stare albo zmieniło się w trakcie, odroczyć lub bezpiecznie skompilować. Nie nabywać dwóch blokad runtime różnych grup.
- [ ] Zapisać zamiar przed pierwszym linkiem. Zwalidować kompletność manifestu i plików, SHA, tryby i tożsamość w tym samym montowaniu root. Opublikować atomowo przez istniejący staging, zsynchronizować pliki i katalogi. Powtórzyć walidację po publikacji. Nie ruszać aktywnego pakietu innej grupy.
- [ ] Regresje w `test_backend_shared_store.py`, `test_backend_shared_integration.py` i `test_backend_shared_recovery.py` obejmują X→Y→X, usunięcie indeksu przy żywym rollbacku, dwie równoczesne próby X, zamknięcie źródła podczas restore, uszkodzony wpis i przerwanie po pierwszym linku. Dla poprawnego źródła brak nowej kompilacji, a po awarii zawsze pozostaje sprawny pakiet.

### P2.3 · Oddzielić pochodzenie buildu od zgodności checkoutu

To etap o największym ryzyku semantycznym. P0, P1 i P3 mogą działać bez jego włączenia. Domyślna pozostaje ścieżka v1 do przejścia wszystkich poniższych kontroli.

| Obiekt | Co opisuje | Zasada |
|---|---|---|
| `build_origin` | Faktyczny commit, snapshot, stan Git producenta, obraz, kompilator, czas, kontrakty i pliki binarne | Niezmienny. Dotyczy również raportu wersji i wznowienia |
| `dev_inputs_v2` | Pełna, wersjonowana projekcja tego, co rzeczywiście wpływa na zgodność wykonania DEV | Obliczana niezależnie u producenta i konsumenta |
| `launch_binding` | Bieżące źródła, proces, obraz runtime, decyzja o ponownym użyciu, obie tożsamości i dowód równoważności | Nowy dla uruchomienia. Nie modyfikuje pochodzenia programu |

- [ ] Najpierw dodać czytniki v1/v2 i tryb porównujący nowe decyzje bez ich wykonywania. Zidentyfikować źródła odczytywane przez `build.rs`, Make, CMake, generatory, wejścia natywne, zależności, włączone cechy, pliki usunięte, tryby, moduły zależne, flagi, CUDA, helpery oraz kwalifikacje. Nieznane pola traktować jako wpływające na zgodność.
- [ ] W `backend_source.py` i `backend_dev.py` porównywać efektywną treść i właściwe wejścia DEV. Osobno przechowywać indeks Git i stan źródeł. Dopuszczać `git add` przy identycznych plikach oraz commit wyłącznie UI lub dokumentacji dopiero po wykazaniu braku wpływu na wykonanie. Nie wyłączać szeroko `examples/`, rozszerzeń graficznych ani całego katalogu wyjścia. Dowieść, że generowany wynik jest wykluczony i nie jest źródłem.
- [ ] Jawnie rozdzielić `sha256(raw_receipt_bytes)` od skrótu kanonicznego JSON stosowanego przez wspólny store. Wersjonować serializację, kodowanie i końcowy LF. Nie zmieniać oryginalnych bajtów receiptów. Ponownie przechwycić źródła przed przełączeniem. Zmiana w trakcie przygotowania odrzuca tę próbę.
- [ ] Powiązać `_prepare_with_shared_package`, `_package_matches_fresh_live_manifest` i `_publish_runtime_provenance` z `scripts/docker_dev_up.py`, `docker_volume_dev.py` i `docker_dev_codegen.py`. W działającym API bez restartu nie nadpisywać dowodu istniejącego procesu. Zapisać wyłącznie wynik porównania. Eksport ma nadal wskazywać rzeczywisty build.
- [ ] Zweryfikować konsumentów w `crates/fullmag-build-info/build.rs`, `scripts/rust/build_version_stamp.rs`, `crates/fullmag-runner/build.rs`, `crates/fullmag-session/src/docker_desktop_storage.rs` i `crates/fullmag-api/src/{development_accepted_restore,worker_startup_gate}.rs`. Przy zmianie clean/dirty, żądaniu ścisłego SHA, kwalifikacji RK45, recovery, release lub nieznanym konsumencie obowiązuje dotychczasowe ścisłe związanie. Nowa zgodność nie przenosi dowodów naukowych.
- [ ] W `test_docker_backend_live_source.py`, `test_docker_dev_codegen.py`, `test_build_version.py` i odpowiednich testach Rust wykazać oba kierunki. Niesemantyczny ruch Git nie tworzy generacji w dopuszczonym DEV. Zmiana bajtów Rust, flag, kwalifikacji, CUDA, trybu, usunięcie pliku lub rozjazd źródeł musi odrzucić trafienie. Przeróbka samego klucza bez testu czytników nie przechodzi review.

### P2.4 · Spójność podczas zmian liczby hardlinków

- [ ] Odtworzyć odczyt dowodu biblioteki FEM w `docker_desktop_storage.rs` podczas linkowania i odpinania przez inną grupę. Zmiana `ctime` jest możliwa bez zmiany treści. Zachować rygorystyczne kontrole tożsamości załadowanej biblioteki, trybu, rozmiaru, hasha oraz mapowania procesu.
- [ ] Preferować ponowne sprawdzenie stabilnego odczytu przez otwarty deskryptor lub zgodną blokadę odczytu dla zapieczętowanych plików. Nie wyłączać globalnie kontroli `ctime`. Podmiana inode, modyfikacja treści, zmiana właściciela lub uprawnień ma zostać wykryta. Przy starym konsumencie bez zgodnego protokołu odroczyć kolidującą operację.
- [ ] Testy muszą objąć jednoczesne restore, GC, rozruch FEM i awarię po utworzeniu linku bez potwierdzenia. Dopiero po pozytywnym wyniku otworzyć szersze współdzielenie z P1.3 i P2.2.


<a id="p3"></a>
## 7. P3 · Automatyczna retencja i przydział miejsca

### P3.1 · Trwałe ponowienia i prawdziwy status

**Miejsca zmian** — `docker/all-in-one/{entrypoint,backend_auto_maintenance,backend_dev}.py`, `scripts/{docker_volume_cache_maintenance,docker_volume_dev,docker_shared_build_storage}.py`, nowy `docker/all-in-one/backend_maintenance_queue.py`. Utworzyć zgodną strukturę `maintenance-v1/` z P2.2 już w tej fali, zanim pojawi się indeks.

- [ ] Zdefiniować `request_maintenance(scope, generation, reason) -> ticket_id` i `run_due(scope, now, budget) -> MaintenanceResultV2`. Trwały identyfikator żądania wiąże generację, rodzaj operacji i docelowy magazyn. Scalać równoważne żądania, zachowując powody i czas najstarszego otwartego żądania. Nowsza generacja nie kasuje długu starszej.
- [ ] Zdarzenia wyzwalające obejmują publikację, osiągnięcie gotowości API, zakończenie testów, przerwanie, kontrolowany stop po drain, zamknięcie, odzyskanie oraz ponowną ocenę przed kosztownym zapisem. Utworzyć trwały zamiar przed przejściem, którego przerwanie zostawiłoby dane. Po awarii bez zdarzenia końcowego wykryć niespójny stan przy najbliższej obserwacji.
- [ ] Wykonać pracę z niskim priorytetem w nadzorowanym mechanizmie backendu. Odroczenie po zajętej blokadzie ponawiać z opóźnieniem 5, 15, 45, 120 i maksymalnie 300 s, z losowym rozproszeniem do 20%. To wartości startowe do pomiaru. Jeden wykonawca danego zakresu, limit pracy na przebieg, bez podwójnego uruchomienia z hosta. Po 15 min pokazać zaległość i najbliższą próbę. Nie wygaszać ochrony z powodu wieku.
- [ ] Gdy wszystkie backendy są zatrzymane, żądanie pozostaje w magazynie. Zarządzany stop lub close może wykonać dozwolony zakres, a następna operacja launchera wznowi resztę. Bez obietnicy działania w całkowicie wyłączonym silniku. Brak autonomicznej ingerencji w inne grupy.
- [ ] Zachować dotychczasowy format potwierdzenia v1 dla starych klientów. Dla nowego kontraktu odczytać wynik każdego zakresu także z odpowiedzi v1. `scheduled-by-container` i `deferred-busy` nie są sukcesem GC. Kod 0 ręcznej konserwacji tylko dla pełnego potwierdzenia, 75 dla przejściowego odroczenia i odrębny kod niezerowy dla błędu lub blokady. Gotowość API i status utrzymania mają niezależne wyniki.
- [ ] Test `test_backend_auto_maintenance.py` symuluje zajęty store przy udanej retencji lokalnej, zajęty build, ucięty JSON, przerwany proces, restart, dwa nadzory i awarię po wykonaniu przed potwierdzeniem. Nie powtarzać poprawnie zakończonych zadań. Przetestować opóźnienia na sztucznym zegarze.

| Stan zakresu | Znaczenie i dalsza decyzja |
|---|---|
| `queued / running` | Zaplanowane lub wykonywane, bez deklaracji zwolnienia przestrzeni |
| `succeeded / no-op` | Niezależny odczyt potwierdza wynik albo brak celu |
| `deferred-busy` | Znany konflikt przejściowy, trwałe ponowienie |
| `blocked` | Nierozstrzygnięte pochodzenie, ochrona, niespójność danych albo brak uprawnienia. Widoczny warunek ponownej oceny |
| `interrupted / unknown` | Najpierw ustalić skutki poprzedniej próby |
| `failed` | Trwały błąd, identyfikator operacji, powód i bezpieczna ścieżka odzyskania |

Dla zakresów `group_backups`, `shared_cache`, `staging`, `private_outputs` i `evidence` zwracać osobne decyzje. Wynik zbiorczy jest niepełny, jeśli pozostał jakikolwiek wymagany zakres bez potwierdzenia. Rozróżnić `api_ready`, `group_close_verified` oraz `maintenance_complete`. Zaległość niezwiązanej grupy nie blokuje potwierdzonego zamknięcia własnej grupy.

### P3.2 · Ograniczony koszt GC bez obchodzenia blokad

**Miejsca zmian** — `backend_shared_store.Store.collect`, `backend_dev._retain_package_backups`, `backend_shared_recovery.py`, `backend_candidate_retirement.py` i `backend_group_retirement.py`. Jeden planista `plan_retention(inventory, policy, observations) -> RetentionPlan`.

1. Wyznaczyć korzenie ochrony z bieżących pakietów, bezpośrednich rollbacków, przypiętych starszych generacji, aktywnych publikacji, otwartych operacji, potrzebnych symboli, projektów i konsumentów. Indeks jest przyspieszeniem. Niezgodność z obserwacją chroni zasób.
2. Dla zaległej grupy potwierdzić cały łańcuch rotacji. Usuwać starszy koniec w dozwolonej kolejności, z trwałą intencją i dowodem po każdym kroku. Nigdy nie przeskakiwać przez uszkodzony fragment. Inne poprawne grupy zachowują możliwość działania.
3. Dla `staging/evicted-*`, przerwanego publikowania, częściowego restore i kwarantanny stosować osobne procedury. Potwierdzić identyfikator pierwotnej operacji, stan terminalny, brak procesu i lease, manifest i zakres potrzebnych dowodów. Kandydat możliwy do promocji pozostaje. Nieznany wpis jest raportowany, bez kasowania według wieku.
4. Najpierw wybierać rzeczywiście odzyskiwalne bloki. Wśród dozwolonych celów preferować dawno nieużywane, tanie do odtworzenia. Odczyty aktualizują skrót ostatniego użycia zbiorczo. Brak aktualizacji nie uchyla pinu. Wyrzucenie nazwy o zerowym odzysku ma sens wyłącznie przy limicie wpisów, jeśli P2.2 zapewnia ponowne wyszukanie albo limit v1 tego wymaga.
5. Użyć budżetu IO na partię. W zwykłym przebiegu zbierać zmienione metadane. Pełny hash wykonywać dla faktycznych kandydatów wymagających kwalifikacji i przy użyciu pakietu, poza krótką sekcją wyłączną. Nie rozszerzać zaufania do surowego mtime. Głębokie kontrole w tle mogą wykryć utratę spójności indeksu. Nigdy nie zastępować obowiązkowej walidacji startowej samym wpisem cache.
6. Przed zmianą ponownie sprawdzić kompletność obserwacji i piny pod odpowiednią blokadą. Jeżeli stan zmienił się od pomiaru, odrzucić plan dla dotkniętego zakresu. Po operacji wykazać odpięte nazwy, utrzymane referencje, przejściowy staging i faktyczne wolne miejsce.

**Koszt utrzymania samego rejestru.** W `maintenance-v1` zachować tylko aktualne lokalizatory oraz potrzebne dowody i intencje. Po potwierdzeniu operacji usuwać zbędne pozycje indeksu pod kontrolą rewizji, agregować liczniki, ograniczyć bajty zamkniętych biletów, rozliczać również przyrost plików blokad. Nie usuwać ani nie zastępować używanych inode locków. Migrację dawnych blokad per klucz rozważać wyłącznie w osobnej procedurze po dowodzie braku wszystkich otwartych deskryptorów i pełnej zgodności klientów. Stare rekordy nadal potrzebne do wznowienia pozostają chronione. Test T14 ma uwzględniać liczbę inode.

**Kolejność blokad.** Dla danej operacji pomijać niepotrzebne poziomy, nigdy nie odwracać kolejności. Bramka generacji grupy → istniejący `operation.lock`, gdy wymagany → blokada danego zasobu w grupie → `.gc.lock` → `locks/<key>` przy publikacji. Operacja frontendowa zachowuje własną blokadę. Jeśli potrzeba kilku zasobów grupy, ustalić stałą kolejność lub zwolnić i ponowić. Nie czekać na zwolnienie obcej grupy pod własną blokadą globalną. Krótki przydział miejsca z P3.3 nie przejmuje blokad pracy, nie wywołuje GC i nie utrzymuje blokady podczas kompilacji.

- [ ] Zachować fizyczne inode istniejących locków. Starszy `Store.claim` utrzymuje współdzieloną `.gc.lock` i wyłączną blokadę klucza. Zachować pojedynczego producenta, równoległość różnych kluczy i ochronę v1. Globalne odpięcie stosuje osobne nieblokujące pobranie EX, bez podnoszenia istniejącego SH. Wycofywanie wyłącznie własnych linków grupy nadal może pracować pod SH po kontroli kolizji.
- [ ] Przy ciągłym obciążeniu mierzyć wiek najstarszego odroczenia. Krótkie okno dla GC może odłożyć wejście **nowych** producentów objętych tą polityką, jeśli blokują wymagany odzysk. Zakazane przerywanie aktywnych buildów lub blokowanie działającego API. Stary klient ignorujący ten protokół pozostaje chroniony i występuje jako jawna przyczyna odroczenia.
- [ ] W `test_backend_package_backup_retirement.py`, `test_backend_shared_store.py`, `test_backend_shared_recovery.py` i `test_backend_group_retirement.py` wymusić równoległy restore i GC, ciągły napływ publisherów, zmianę liczby linków w recheck, śmierć po rename do staging, przerwany unlink oraz nieznaną zawartość. Po ustaniu konfliktu kolejka ma dojść do stanu końcowego.

<a id="przydzial"></a>
### P3.3 · Budżet systemu plików i równoległe rezerwacje

**Miejsca zmian** — nowy `scripts/docker_disk_budget.py`, `docker_build_control.py` (`space`, `prepare`, `operation`, `require_build_space`), `docker_volume_dev.py`, `backend_dev._preflight_candidate_storage`, `scripts/setup_docker.py`, `.env.example` oraz TestLab. Opisać kontrakt osobną ADR, w tym wyraźne oddzielenie od ledgera runtime z ADR 0067.

**Zakres koordynacji.** Przyjąć jedną domenę przydziału dla współpracujących grup na tym samym fizycznym magazynie. W obrębie jednego projektu użyć wyodrębnionych technicznych rekordów pod `maintenance-v1/` w stabilnym shared packages, bez dostępu frontendu do tego montowania. Wymaga to również obsługi zimnego startu przed istniejącym inicjalizatorem pakietu. Przydział wykonuje zarządzany helper launchera. Rejestr pełni wyłącznie rolę księgowania miejsca, bez przejmowania jobów, portów, ownerów ani obsługi CPU/GPU.

Jeśli kilka projektów lub silników konkuruje o ten sam fizyczny nośnik, ich odrębne lokalne blokady nie chronią się nawzajem. Wymagać udowodnionej wspólnej domeny albo rozłącznych, wymuszonych limitów przydzielonych przez operatora. Dla niezależnych maszyn wirtualnych sprawdzać także wolne miejsce nośnika nadrzędnego. Gdy nie da się ustalić bezpiecznego pokrycia, ujawnić ograniczenie i wstrzymać nowe nieograniczone zapisy. Dopuszczać odczyty, restart gotowego pakietu po kontroli i bezpieczne operacje odzyskania. Nie tworzyć ukrytego globalnego ledgera na hoście.

- [ ] Interfejsy `estimate_peak(phase, profile, history) -> PeakBytes`, `reserve(domain, attempt, generation, peak) -> Grant | Wait`, `checkpoint(grant, observed)` i `settle(grant, terminal_proof)`. Rekord zawiera faktyczny silnik i magazyn, fazę, grupę, generację, token, oczekiwany pozostały przyrost, numer rewizji, posiadacza oraz dowód zakończenia.
- [ ] Dla każdej lokalizacji mierzyć rzeczywisty wolumen pakietów, prywatny cache, magazyn obrazów i builder. Grupować lokalizacje dzielące pojemność. Nie sumować dostępnej przestrzeni kolejnych mountów tego samego urządzenia. `storage_root` i `df` katalogu projektu są osobnymi pomiarami.
- [ ] Rozdzielić koszty pobrania obrazu, budowy zależności, kompilacji natywnej, Cargo, publikacji kandydata, frontendowej instalacji i testów. Współbieżne koszty sumować. Dla udowodnionych faz szeregowych używać maksymalnego nakładającego się przyrostu. Przed pierwszym obciążeniem stosować konserwatywny profil z pomiaru zimnego startu, potem wyższy z profilu i zmierzonego wysokiego percentyla z marginesem.
- [ ] Przydział pod krótką blokadą wykonuje świeży odczyt, rozliczenie poprzednich limitów, decyzję i trwały zapis. Dopuszczenie przed pierwszym ciężkim zapisem, również dla obrazu lub pull. Przy zimnym rozruchu bez gotowego helpera najpierw użyć kwalifikowanego lekkiego mechanizmu bootstrapu z potwierdzonymi limitami. Brak takiej możliwości ujawnić przed dużym transferem.
- [ ] Sprawdzać rezerwację przed kolejną fazą i przy przekraczaniu oszacowania. Zmniejszać ją tylko o potwierdzony przyrost własnej operacji już widoczny w pomiarze. Nie traktować spadku wolnego miejsca całego hosta jako zapisu konkretnego agenta. Brak wiarygodnej atrybucji powoduje konserwatywne przeszacowanie. Nie zaliczać spodziewanego odzysku przed pomiarem.
- [ ] Po utracie klienta lub zaniku sygnału aktywności zachować rezerwację do dowodu zakończenia pracy silnika, w tym budowy obrazu. Po restarcie odtworzyć stan z dziennika i ponownie zweryfikować lease. Kolejka z uwzględnieniem wieku ma chronić większe oczekujące operacje przed zagłodzeniem. Współdzielony build rezerwuje koszt kompilacji raz, pozostali konsumenci jedynie własny koszt odtworzenia.

**Warunek przydziału w każdej domenie**

`wolne teraz − rezerwa bezpieczeństwa − suma pozostałych zobowiązań ≥ szczyt nowej operacji`

Jednocześnie `unikalne bajty objęte limitem + pozostałe zobowiązania + nowy przyrost ≤ limit domeny`. Zobowiązania muszą być liczone na tym samym przekroju co bieżące bajty. Nie dodawać ponownie przestrzeni już zajętej przez chronione pliki. Gdy nie ma wymuszanego limitu systemowego, jawnie oznaczyć typ zabezpieczenia jako kontrolę dopuszczenia. Nie deklarować twardej kwoty wobec obcych procesów i nieograniczonego zapisu w pojedynczej fazie.

**Test arytmetyczny** — 100 GiB wolnego, 32 GiB rezerwy i trzech równoczesnych agentów po 30 GiB. Przechodzą dwie operacje. Trzeciej brakuje 22 GiB. Gdy pierwsza zapisze 12 GiB, pomiar daje 88 GiB, zaś jej pozostałe zobowiązanie po potwierdzeniu wynosi 18 GiB. Decyzja dla trzeciej pozostaje taka sama. Utrata pierwszego klienta nie otwiera dodatkowego przydziału bez dowodu zakończenia.

**Regresje** — `test_docker_build_control_cache_admission.py` i nowy `test_docker_disk_budget.py`. Testy wieloprocesowe z barierą, niezgodną rewizją, podwójnym zakończeniem, rozdzielnymi filesystemami, starym agentem bez rezerwacji i utratą połączenia. Wymagać braku wspólnej blokady trzymanej przez czas kompilacji.


### P3.4 · Polityka pojemności i praca przy niemal pełnym dysku

- [ ] Dodać do konfigurowanej polityki `capacity_limit_bytes`, `package_limit_bytes`, `evictable_cache_limit_bytes`, `private_test_limit_bytes`, `min_free_bytes`, `recovery_reserve_bytes`, limit równoległych operacji utrzymania i limit ich IO. Zapisać wersję i skrót polityki w potwierdzeniu. Każda grupa odczytuje ten sam zatwierdzony budżet domeny. Ustawienie procesu nie może go zwiększyć.
- [ ] Skalibrować limity na podstawie rzeczywistej pojemności, innych użytkowników dysku, docelowej liczby agentów, próby zimnej i szczytu równoczesnej pracy. Minimalny budżet pakietów obejmuje unikalne przypięte generacje, maksymalne jednoczesne kandydaty i zapas transakcji. Przy zbyt małym limicie pokazać deficyt i największe chronione zasoby. Bez arbitralnego limitu dla wszystkich hostów.
- [ ] Jako politykę pilotażową rozpocząć od odzysku przy 80% przyznanego budżetu, docelowo zejść do 70%, przy 90% powstrzymać nowe opcjonalne rozgrzewanie cache. Przy prognozie przekroczenia 100% albo rezerwy odroczyć obciążającą operację. Nie kasować aktywnych rollbacków dla osiągnięcia 70%. Ocenić koszt odbudów i skorygować progi przed włączeniem.
- [ ] Zachować istniejące minimum 32 GiB dla rzeczywistego buildu jako podłogę przy projektowaniu nowej kontroli. Dzisiejsze 1280 MiB minimum operacji kontrolnej może uniemożliwić sprzątanie. Ustalić osobny koszt zapisu małego dziennika ratunkowego, sprawdzić dostępne inode i miejsce na metadane. Rezerwa ratunkowa zawarta w wolnym zapasie liczona raz. Nie przydzielać jej kompilacjom.
- [ ] Rozdzielić preflight zwykłego buildu, odczytu, kontrolowanego stop/drain i małej operacji odzyskania. Przy braku miejsca nie uruchamiać kosztownego pobrania obrazu potrzebnego tylko do diagnozy. Używać przypiętego lokalnego helpera. Bez możliwości trwałego zapisu intencji ograniczyć się do diagnozy i procedury niezależnego zwolnienia przestrzeni przez operatora. Nie usuwać danych bez dziennika.
- [ ] Dodać syntetyczne testy dla progów, braku inode, stale rosnącego zajęcia przez obcy proces, przerwanego zapisu i pełnego dysku. Sprawdzić `stop_idle` i inne ścieżki stop w `docker_volume_dev.py`, aby kontrola ciężkiego builda nie uniemożliwiała bezpiecznego wygaszenia. Nie wypełniać realnego dysku użytkownika.

**Przykład wymiarowania, bez narzucania konfiguracji.** Przy 10 zachowanych grupach, dwóch różnych generacjach po 2,00 GB i trzech równoczesnych kandydatach minimalny łączny koszt samych generacji w tym modelu wynosi 46 GB przed uwzględnieniem współdzielenia. Dodać bufor, staging i koszt testów, obrazów oraz kompilacji ze zmierzonej historii. Odjąć wyłącznie dowiedzione współdzielenie. Nie utożsamiać tego z 64 GiB limitu `artifacts`.

### P3.5 · Jeden protokół dla TestLaba, obrazów i zależności

- [ ] W `testlab/adapters/fullmag-provisioner/{build-inventory,server,slot-pool}.mjs` korzystać z P0.1–P0.3 oraz P3.1–P3.4. Zastąpić drugą politykę 3 wersji / 24 GiB i osobne operacje trim zapytaniem do launchera o plan dla tego samego magazynu. Zamiast `df` katalogu projektu wykorzystywać pomiar silnika i wynik przydziału. Utrzymać widoczne oczekiwanie w kolejce slotów.
- [ ] Sprawdzenie slotu w stanie `warm_idle` po domyślnych 8 h wyzwala ponowną ocenę. Atomowo potwierdzić brak nowego lease i status właściciela. Traktować `leased`, uruchomienie, oczekujące kwalifikacje i odtwarzanie jako ochronę. Narzędzia TestLaba nie mogą przejąć zwykłych worktree. Uwierzytelnić dokładne ID i zakres odczytu helperów.
- [ ] W `worktree_lifecycle.trim_docker_cache` oraz `docker_worktree_finish._prune_worktree_images` ująć rzeczywiste rodziny tagów DEV, toolchain, obrazy bazowe i tagi grup. Uwzględnić wszystkie kontenery, także zatrzymane, użytkowników obrazu, multi-tag, manifesty i trwający build. Raportować usunięte tagi niezależnie od zwolnionych warstw. Dla buildera bez dowodu izolacji zakresu wolno wyłącznie raportować. Oddzielnie kwalifikować mechanizm Podmana.
- [ ] Wspólne Cargo registry/git i pnpm mają własną inwentaryzację, obserwację przyrostu i budżet nowych pobrań. Zamykanie grupy nigdy ich nie usuwa. Retencja zawartości wymaga osobnego, jawnie autoryzowanego mechanizmu właściwego dla narzędzia, pełnej kontroli konsumentów i dowodu odtwarzalności zależności. Bez takiej możliwości raportować presję i ograniczyć nowe pobrania, zachowując istniejące dane.
- [ ] Testy `provisioner-{build-inventory,slot-pool,slot-identity,entrypoints}.test.ts` muszą wykazać spójny wynik dla równoległej publikacji, odczytu, zakończenia slotu oraz nowego lease. Sprawdzić nieznany silnik, odroczony GC, brak odpowiedzi, starszy serwer i obraz używany przez obcy projekt. Baza i artefakty portalu TestLab są poza zakresem GC buildów.


<a id="p4"></a>
## 8. P4 · Każda recepta odpowiada za swoje zapisy

### P4.1 · Rejestr ścieżek i konsumentów

**Miejsca zmian** — nowy `scripts/docker_storage_writers.py`, `scripts/docker_build_control.py`, `docker_volume_checks.py`, `docker_activation_history_inventory.py`, `docker_volume_verification_interrupted.py`, `justfile` i wrappery. Rejestr opisuje dozwolone klasy danych. Nie jest listą uprawnień do ich usuwania.

- [ ] Zbudować spis wszystkich zapisujących procesów łącznie z podprocesami. Wymagać dla każdej trasy `writer_id`, fazy, właściciela, wymaganej blokady, docelowego mountu i podkatalogu, typu danych, maksymalnego przyrostu, liczby generacji, koniecznych dowodów, zdarzenia końcowego i sposobu weryfikacji konsumentów.
- [ ] Dodać `begin_write(spec, attempt, grant) -> WriterLease` i `finish_write(lease, outcome, inventory) -> WriterReceipt`. Każda próba ma chronioną od początku do końca tożsamość. Nieznana faza nowego klienta ma być odrzucona przed utworzeniem katalogu. Zastane nieznane dane są chronione i widoczne w raporcie.
- [ ] Analiza AST `scripts/*.py` bez testów na bazie audytu znalazła 48 różnych literalnych nazw `.operation(...)`. Z nich 31 jest poza zbiorem znanych katalogów historii aktywacji. Kolejnych 20 wywołań dobiera nazwę dynamicznie. To sygnał do sklasyfikowania, nie liczba stwierdzonych awarii. Przejrzeć osobno shell, Node, recepty, Rust i narzędzia uruchamiane w obrazie.
- [ ] Dodać `scripts/test_docker_storage_writers.py` oraz testy `test_docker_activation_history_inventory.py`. Zmiana dodająca fazę, dynamiczną nazwę spoza jawnego zbioru, nowy target lub nieznany katalog control bez klasyfikacji ma powodować błąd CI. Odczyt historii aktywacji i wycofywanie danych wymagają osobnych decyzji. Nie rozszerzać globalnej listy ignorowanych katalogów.

### P4.2 · Rust, Cargo, CMake i testy

| Zasób | Zasada zapisu i zakończenia |
|---|---|
| `/build/workspace/.fullmag-build` | Zachować ADR 0076. Przed rzeczywistym buildem i po zweryfikowanej publikacji wyłącznie rozpoznane wyniki kompilacji, po błędzie najwyżej jedna generacja, trafienie cache bez sprzątania i kompilacji |
| `/build/verification/authoring-contracts/target` i `tmp` | Osobny target QA, wynik próby, dowody i prywatne pliki tymczasowe klasyfikowane oddzielnie. Cleanup po ustaniu użytkowników i wymaganych potwierdzeniach |
| `/build/test-target` | Historyczny katalog z niepotwierdzonym autorem. Zidentyfikować źródło przez środowisko procesu, logi i mounty. Do tego czasu chronić go i pokazywać koszt |
| `/build/cargo` | Oddzielić prywatną konfigurację, ewentualne dane wrażliwe i odtwarzalne źródła. Dla zgodnych recept przejść na już dopuszczony shared Cargo, walidując ścieżkę i blokady |
| `/build/verification-tmp` i `/control/verification/offline-check-tmp` | Własny zakres operacji, dokładny owner, terminalna próba i sprzątanie niezależne od końca procesu |
| `/opt/fullmag/control/verification` | W tym obszarze są również wymagane dowody recovery. Zakaz usuwania całego drzewa jako targetu |
| `/build/cache`, `cuda-cache` i inne cache | Odrębne reguły per autor i typ, osobne przypięcia do kwalifikacji i runtime. Nazwa `cache` nie daje uprawnień |

- [ ] W `scripts/docker_authoring_contract_checks.py`, `docker_claimed_runtime_checks.py`, `docker_volume_checks.py` i `docker_volume_verification_interrupted.py` kierować kompilacje testowe do prywatnego, stabilnego celu testów, z weryfikacją wejść i unieważnieniem przy zmianie ABI. Nie mnożyć pełnych celów per próba.
- [ ] Porównać `CARGO_INCREMENTAL=0/1` osobno dla pełnej publikacji i kolejnych testów. Włączyć korzystniejszą opcję dla konkretnej klasy po bramce wydajności. Przy testach iteracyjnych zachować sprawdzony cache w ramach jawnego budżetu. Nie stosować jednego ustawienia dla wszystkich ścieżek.
- [ ] Zarejestrować wyłączność zapisu targetu i blokadę wycofania na całą próbę. Odczytowe zadania frontendu mogą działać w trakcie kompilacji backendu. Po błędzie lub anulowaniu zachować minimalną potrzebną diagnostykę i ponownie ocenić scratch. Rozszerzyć odzyskiwanie poza dwa dotychczasowe zakresy i przetestować także zakończenia z kodem innym niż 255.
- [ ] W `scripts/run_rkky_qualification.py`, `run_mtj_qualification.py` i `verify_mtj_authoring_parameter_parity.py` wyeliminować kolizję ze ścieżką kompilacji runtime. Utrzymać odrębne zarządzane kontrakty kwalifikacji, zweryfikować grupę i snapshot przed zapisem. Nowa próba MTJ nie kasuje starszych receiptów przed sprawdzeniem wejść. Publikować nową wersję dopiero po weryfikacji.
- [ ] W testach `test_docker_volume_checks.py`, `test_docker_claimed_runtime_checks.py`, `test_docker_volume_verification_interrupted.py`, `test_rkky_summary.py`, `test_verify_mtj_qualification.py` i `test_mtj_authoring_parameter_parity.py` sprawdzić nieprawidłową grupę, przerwany proces, utratę klienta, jednoczesny prebuild i pozostawienie wszystkich dowodów. Nowy test porównuje prywatne poddrzewa przed i po 10 cyklach.

### P4.3 · Frontend, tymczasowe katalogi i logi

- [ ] Zachować `--package-import-method=copy` w `docker/all-in-one/frontend_dev.py` jako bezpieczny punkt wyjścia. Instalacja prywatna chroni inne grupy przed mutacją zależności. Nie zastępować jej współdzielonym zapisywalnym `node_modules`. Próby optymalizacji kopiowania uzależnić od dowodu niezależności zapisu i zgodności na danym filesystemie.
- [ ] Wykrywać aktywny fingerprint lockfile, pnpm, Node i profilu. Bez zmiany wejść brak ponownej instalacji. Kontrolować znane katalogi Next.js, ich aliasy i genezę. Przy HMR nie usuwać używanego cache. Na zamknięciu czyścić wyłącznie rozpoznane ścieżki bez przejścia po symlinku poza zakres.
- [ ] Objąć trwałym rejestrem wszystkie próby `frontend-woodpile`, `frontend-stl`, `frontend-bdmm`, `frontend-materials`, `frontend-materials-full` i `frontend-microlab-profile`. Obecne katalogi `verification/<scope>-checks/attempts` mogą rosnąć niezależnie od limitu operacji BuildControl. Zablokować konkurencyjne zamknięcie w trakcie próby.
- [ ] Rozdzielić ograniczenia rozmiaru pojedynczego logu, liczby prób i faktycznych bajtów archiwum. Dzisiejsze limity 64/128/256 prób zależnie od fazy oznaczają odmowę kolejnej operacji. Dodać kwalifikowaną rotację i kompresję zakończonych, nieprzypiętych rekordów. Zachować źródłowy hash i czytnik archiwum. Gdy obowiązujący czytnik wymaga dokładnej ścieżki, pozostawić rekord na miejscu. Bez nieskończonego katalogu `retired`.
- [ ] Zmierzyć logi silnika, warstwy zapisu, Python, Corepack i pozostałe cache narzędzi. W `test_docker_frontend_dev.py`, `test_docker_group_frontend_seed.py` i `test_docker_build_control_cache_admission.py` sprawdzić HMR po retencji, utrzymanie ustawień, przekroczenie limitów, nietypowy link i brak ponownej instalacji.

### P4.4 · Zachowanie wyników zależnych od plików technicznych

- [ ] W `crates/fullmag-session/src/recovery_candidate_storage.rs` i `crates/fullmag-api/src/succeeded_namespace_recovery.rs` zinwentaryzować wymagane ścieżki i SHA dowodów. Zapisać je jako rzeczywiste referencje. Nie stosować wspólnej reguły dla wszystkich katalogów o nazwie `verification`.
- [ ] Dla `scripts/docker_boris_reference.py`, `docker_nf_common_volume.py`, `docker_gsg_mesh_preparation.py`, `docker_gsg_reference.py` i `docker_dev_browser_qa.py` ustalić, które dane są odtwarzalne, a które stanowią jedyny wymagany dowód. Jeśli raport odsyła do pliku w wolumenie, zachować ten plik do zweryfikowania pełnego eksportu lub rozliczenia zależności.
- [ ] Sprawdzić obie ścieżki siatek FEM, w tym `/build/cache/fem-mesh` i `local/cache/fem_mesh_assets` w stanie runtime. Powiązać JSON, FMMQ v1/v2 i referencje jakości z `packages/fullmag-py/src/fullmag/meshing/remesh_cli.py` oraz `crates/fullmag-cli/src/{python_bridge,orchestrator/manual_remesh}.rs`. To inwentaryzacja i ochrona danych, bez zmian numeryki.
- [ ] Po symulowanym sprzątaniu odtworzyć sesję, otworzyć model, wyniki i metryki siatki, przejść wznowienie z checkpointu i sprawdzić brak nowego Solve. Rozszerzyć `test_docker_nf_common_volume.py`, `test_docker_gsg_mesh_preparation.py`, `packages/fullmag-py/tests/{test_api,test_meshing}.py` i testy Rust. Odróżnić przypadek, w którym działa odczyt na ciepło, od prawdziwego ponownego otwarcia w świeżym procesie.


<a id="migracja"></a>
## 9. Migracja i odzyskanie miejsca na istniejących dyskach

Migrację oddzielić od wydania kodu. Pierwsze wydanie powinno zapobiegać tworzeniu następnych osieroconych zasobów. Historia otrzymuje osobne plany o dokładnie określonych celach. **Nie uruchamiać masowej rekompresji 534 GB**. Zmieniłaby hashe, mogłaby zdublować zużycie w trakcie przejścia i naruszyć przypięte pakiety. Kompaktowy format stosować do kolejnej normalnej publikacji.

### M1 · Inwentaryzacja bez zmian

- [ ] Zidentyfikować silnik i magazyn zawierający dokładnie `fullmag-shared-packages-v1-4881c0403b693b235f4eadec`. Analogicznie, niezależnie zbadać `fullmag-shared-packages-v1-fbbfe4de7790b20f7fe28bd8`. Nadać osobny identyfikator pomiarowi bieżącego Podmana. Brak dostępu do starego endpointu oznacza `NOT VERIFIED` dla tego konkretnego celu.
- [ ] Zmierzyć wszystkie grupy, bez ograniczenia do największych 20. Porównać logiczne ścieżki z unikalnymi inode i pomiarem filesystemu. Udokumentować konsumentów aktywnych, zatrzymanych, kontenery techniczne, brakujące checkouty, archiwalne ID i nierozliczone operacje. Dla każdej tożsamości wykazać spójność lub brak dowodu.
- [ ] Zapisać podstawę porównawczą dla chronionych rekordów i próbek danych użytkownika. Zweryfikować odczyt ze źródeł WSL/Zarr. Rozróżnić informacje potrzebne do rekonstrukcji od samego technicznego cache. Ochrona obejmuje także wyniki ze starych sesji i dowody spoza najnowszego namespace.
- [ ] Pokazać trzy odrębne liczby dla proponowanej operacji — logiczny rozmiar usuwanych nazw, szacunek unikalnych bloków po odpięciu ostatnich referencji oraz **zmierzoną po wykonaniu** różnicę wolnych bajtów. W preview to ostatnie pole pozostaje puste.

### M2 · Klasyfikacja konkretnych grup z raportu

| Przykład | Co wyjaśnić przed decyzją |
|---|---|
| `integration-pcss-20261225`, 25,12 GB | Rozdzielić current, łańcuch dwóch poprzedników, kandydatów i inne pliki. Ustalić rzeczywistą blokadę. Sam rozmiar nie wyznacza czwartej generacji |
| `pr-queue-932-qa-20261229`, 12,82 GB, zero starszych | Porównać sumę manifestu current z resztą drzewa i linkami. Szukać etapów przygotowania, przerwanych operacji i podwójnego liczenia |
| `magnetic-textures-completion-20261229` | Osobno zbadać 19,27 GB pakietów i 26,37 GB prywatnych danych. Ustalić aktywność Cargo, testów i Next.js |
| `fege-2nm-20261225` i podobne z dwiema starszymi wersjami | Sprawdzić ciągłość rollbacku i przypięcia najstarszej generacji. Usunięcie tylko po pełnym dowodzie |
| `mel-audit-20261225`, `pcss-cpu-final-20261226` | Rozdzielić odtwarzalne artefakty testowe, aktualne cache frontendowe i wymagane dowody |
| `fullmag-w5-build` | Brak dowodu właściciela. Pozostawić bez zmian do identyfikacji |
| Wspólne Cargo, pnpm, aktywne lub nierozpoznane operacje | Domyślnie chronić. Nie kompensować braku miejsca kasowaniem zależności |

### M3 · Bezpieczna kolejność odzyskiwania

1. Na odtwarzalnym przypadku kontrolnym sprawdzić pełny przebieg, łącznie z awarią i wznowieniem. Później wybrać jedną zakończoną, jednoznacznie przypisaną i nieużywaną grupę. Nie wybierać pierwszego celu według samej wielkości.
2. Zakwalifikować terminalne, odtwarzalne wykonania testów. Następnie rozliczyć staging, tymczasowe kopie źródeł i niewykorzystane zakończone operacje. Zachować materiały potrzebne do diagnozy.
3. Dla zachowywanych środowisk wycofać kwalifikowane najstarsze backupy. Dla zakończonych środowisk wycofać komplet należących do nich przestrzeni przez P0.3. Usunięcie grupy nie usuwa automatycznie żadnego przypięcia innego konsumenta.
4. Odświeżyć graf i dopiero wtedy obliczyć plan dla osieroconych, potwierdzonych pakietów. Jeżeli po usunięciu grupy pozostał wpis cache, uwzględnić go w budżecie aż do kwalifikowanego odpięcia.
5. Oddzielnie ocenić obrazy i cache buildera. Bez mechanizmu gwarantującego zakres projektu zachować je i podać saldo. Terminy retencji służą do wybrania kandydatów, nie do ustalania właściciela.
6. Po każdej grupie przeprowadzić odczyt kontrolny danych, weryfikację sąsiadów i bilans przed/po. Po niezgodności zatrzymać kolejne mutacje powiązanej domeny. Pracujące grupy przechodzą procedurę przy swoim własnym naturalnym zamknięciu.

### M4 · Operacje i dowody dla operatora

Poniższe wejścia `just` stanowią **projekt nowych recept**. Nie zakładać ich dostępności na obecnym masterze.

| Proponowana recepta | Działanie |
|---|---|
| `just dev-storage-inspect <source_root> <fast_or_deep>` | Czysty odczyt, wynik na stdout. Bez inicjalizacji i bez wyboru zastępczego silnika |
| `just dev-storage-plan <source_root> <scope_id>` | Czysty podgląd pełnego planu i skrótu dla jednej grupy lub jednego magazynu. Cel z rejestru, bez dowolnej ścieżki do usunięcia |
| `just dev-storage-apply <source_root> <scope_id> <plan_sha256>` | Odtworzenie planu, sprawdzenie uprawnień, porównanie selekcji i dowodów, trwały zapis intencji przed pierwszą zmianą |
| `just dev-storage-resume <source_root> <attempt> <receipt_sha256>` | Wznowienie przez zachowany checkout z niezależnym powiązaniem źródłowej generacji i magazynu |
| `just dev-storage-status <source_root>` | Zaległości, chronione bajty, aktywne przydziały, blokady, ostatnia próba i warunek następnej |
| `just dev-storage-qualify <source_root> <scenario>` | Zarządzane próby wyłącznie na zarejestrowanych syntetycznych środowiskach testowych |

Skrót planu liczyć deterministycznie z istotnych dowodów według wersji schematu. Zegar wyświetlenia i losowe ID żądania nie mogą uniemożliwiać odtworzenia. Wyłączyć z hasha wyłącznie wyliczone pola prezentacyjne. Zmiana właściciela, źródła, planowanego zbioru, polityki, pinów, silnika lub rewizji wymaga nowej kwalifikacji. SHA planu wiąże treść, nie zastępuje upoważnienia do operacji. Historyczne usuwanie i usuwanie całego control wymagają odrębnej autoryzacji.

**Minimalny rekord wyniku** zawiera wersję, token operacji, typ i stabilne ID silnika, magazyn i filesystem, projekt, grupę, generację, właściciela, niezmienne referencje do źródeł i obrazu helpera, skrót planu, rolę, akcję, przyczynę, dowody braku użytkowników, bajty przed/po, zasoby zachowane, blokady, warunek wznowienia i stan końcowy. Zapisywać atomowo w zatwierdzonym miejscu. Nie umieszczać sekretów, surowego środowiska ani danych użytkownika.

<a id="testy"></a>
## 10. Weryfikacja poprawności i wydajności

### 10.1. Trzy poziomy testów

**Kontrakty i regresje.** W aktywnej grupie wykonać `just docker-dev-control-checks "$PWD" storage-lifecycle` lub odpowiedni [krótszy zakres](../guides/docker-volume-development.md) od `storage-p0` do `storage-p4`. Wyniki kontraktów zapisać osobno od testów wielogrupowych i kwalifikacji aplikacji. Nie zakładać, że `all` uruchamia każdy plik w `scripts/`. Dla testów złożonych z checkoutów Git wybrać istniejącą trasę CI albo doposażyć zarządzany helper w izolowane dane testowe. Żaden test atrapowy nie może wskazać prawdziwego wolumenu.

**Integracja w zarządzanym runtime.** Z wybranego zarejestrowanego worktree po weryfikacji mountów, przydziału, miejsca, grupy i możliwości sprzętu obowiązuje istniejąca sekwencja bazowa. W Linux/WSL wygląda ona następująco.

```sh
python3 -B scripts/setup_docker.py --check
just docker-dev-toolchain
just docker-dev "$PWD" "$PORT"
just docker-dev-control-checks "$PWD" all
```

Port musi należeć do tej grupy. Zimny build narzędzi wykonuje się, gdy wymaga tego scenariusz. Dla Windows stosować równoważne wejście przez PowerShell i Windows Python. Dla Podmana dopiero po integracji adaptera P0.1. Retencję na zdrowej grupie sprawdza istniejąca `just docker-dev-maintain-cache <attempt> <config_sha256> <source_root>` z aktualnymi dowodami. Zmiana obrazu lub mountów wymaga zarządzanego odtworzenia i potwierdzonego drain. Zwykły restart starego kontenera nie wdraża nowych helperów.

**Kwalifikacja.** Włączyć nowe testy do `scripts/ci/test_storage_lifecycle.sh` i `.github/workflows/contract-guard.yml`. Uwzględnić `test_docker_volume_verification_interrupted`, `test_docker_nf_common_volume` oraz `test_docker_gsg_mesh_preparation`. Zmienić `.github/ci-required-paths.json` i `scripts/test_ci_required.py`. Na sprawdzonym commicie samodzielna zmiana `backend_shared_store.py`, `worktree_lifecycle.py` lub `docker_cache_retirement.py` nie uruchamia bramki TestLaba. Po zmianie wszystkie trzy muszą wybrać właściwe testy konsumentów. Wymagać dowodów runtime oddzielnie od testów CI.

### 10.2. Macierz silników i awarii

Dla każdej wspieranej konfiguracji oddzielny raport. Minimalny zestaw obejmuje Docker Linux/WSL, Docker Desktop z PowerShell i `desktop-linux` oraz rootless Podman Linux/WSL. Docker Desktop przez WSL i natywny Linux mają osobne zapisy, jeśli są używane. Obsługi Podmana na natywnym Windows nie zakładać na podstawie gałęzi linuksowej.

| ID | Próba | Warunek przejścia |
|---|---|---|
| T01 | Zimny start, następnie 10 restartów bez zmian | Jedna publikacja, brak rotacji przy trafieniu, stabilne identyfikatory i brak wzrostu o pełną generację |
| T02 | Trzy równoległe grupy z tym samym kwalifikowanym wejściem na pustym indeksie | Jeden producent, dwa potwierdzone użycia, własne dowody i porty, zero współdzielonych zapisywalnych targetów |
| T03 | Trzy różne klucze i wystarczająca przestrzeń | Potwierdzone nakładanie przedziałów buildów. Jedna grupa może zakończyć pracę bez restartu pozostałych |
| T04 | Zmiana UI, dokumentacji, samo `git add`, zmiana źródła, clean/dirty, CUDA i toolchain | Wyłącznie dopuszczone trafienia według P2.3. Zawsze prawdziwa wersja binariów |
| T05 | Publikacja A, B, C, D i przerwany E | D pozostaje sprawny, C zachowany jako rollback, E rozliczony. A/B bez przypięć po pełnej retencji |
| T06 | Usunięcie wpisu indeksu, aktywny rollback, nowa grupa prosi o X | Odtworzenie bez kompilacji, gdy komplet dowodów na to pozwala. Brak zmiany działających plików |
| T07 | Kontener obcy, zatrzymany, initializer, helper TestLaba, podmiana mountu lub socketu | Brak usunięcia przy niepewności, brak fałszywej blokady po zgodnym uwierzytelnieniu |
| T08 | Zakończenie procesu po każdym trwałym kroku close, publikacji, GC i rotacji | Powtórzenie nie gubi danych ani dowodów. Nowy plik w tym samym katalogu chroniony. Nieznany wynik nie jest sukcesem |
| T09 | Presja miejsca, brak inode, pełny dysk w atrapach, przerwany producent | Poprawny przydział, ochrona rezerwy i wznowienia, brak ryzykownego automatycznego kasowania |
| T10 | Równoległe GC, test QA i Solve w sąsiedniej grupie | Niezmienione ID i czas startu sąsiada, brak utraty sesji, brak niezamierzonego zatrzymania, brak obcej mutacji |
| T11 | `no-docker-state` z osieroconym katalogiem oraz stary projekt bez checkoutu | Prawidłowa klasyfikacja lub blokada. Brak pustego sukcesu i brak zbędnego control |
| T12 | Stary i nowy obraz jednocześnie, migracja jednej grupy, powrót do poprzedniego czytnika | Brak awarii starszego GC, niezmienione stare dowody, zgodny odczyt lub kontrolowana odmowa |
| T13 | Ponowne otwarcie projektu, Zarr, metryk FEM i wznowienie | Zgodne dane, poprawny odczyt bez zależności od usuniętego cache, żadnego ponownego Solve |
| T14 | 50 cykli od utworzenia do zamknięcia oraz równoległa seria testów | Po rozgrzaniu brak narastania nieuzasadnionych bajtów według 10.4 |
| T15 | Włączony GC w czasie pracy frontendu i solvera | Brak regresji według 10.3, zapis diagnostyki i działający HMR |
| T16 | Usunięcie jednego tagu z wieloma użytkownikami obrazu, odtworzenie i rollback | Sprawność pozostałych użytkowników, brak globalnego przycinania obcych warstw |

Próby wymuszonego przerwania i błędów dysku ograniczyć do kontrolowanych atrap lub dedykowanej bezpiecznej grupy testowej z punktami wstrzyknięcia błędu. Nie zatrzymywać globalnego silnika obsługującego inne projekty.

### 10.3. Bramka braku regresji wydajności

- [ ] Przed zmianami zebrać bazę na tym samym hoście, tej samej wersji silnika, porównywalnym stanie cache i tych samych wejściach. Przypiąć SHA, obraz, wersje, CPU/RAM, aktywne grupy, obciążenie IO, GPU i architekturę. Przy zmianie silnika zebrać osobną bazę. Nie używać globalnego czyszczenia dla symulacji zimnego startu.
- [ ] Dla każdej zmiany A/B przeplatać kolejność, osobno mierzyć stan zimny, ciepły i równoległy. Na początek co najmniej 5 sparowanych prób ciężkich i 30 lekkich. Dla wiarygodnego p95 lub niejednoznacznych wyników zwiększyć próbę, podając liczebność i przedział niepewności. Nie wyprowadzać stabilnego p95 z pięciu buildów.
- [ ] Mierzyć zegarem monotonicznym czas do gotowości API, start z current, restore z innej grupy, zmianę Rust, pełny build, HMR, instalację zależności, kompilację i przebieg testów, symbolizację, przepustowość całego zestawu agentów, czas oczekiwania na blokady oraz P50/P95 żądań API w trakcie GC. Zapisać także szczyt pamięci, IO, zajętość w czasie i obciążenie po zgłoszeniu ready.
- [ ] Uruchomić te same reprezentatywne zadania FDM CPU, FDM GPU, FEM CPU i FEM GPU zarządzanymi receptami. Sprawdzić żądany i rzeczywisty backend, wyniki według istniejących tolerancji, kroki/s i opóźnienie. Brak GPU oznacza `NOT VERIFIED` dla tej komórki. Oddzielić wynik z dostępnego CPU i rzeczywistej karty.
- [ ] W UI potwierdzić HMR bez restartu backendu, czytelność projektu i stabilność interakcji. Jeśli zmiana wpływa na viewport, wymagać widocznego canvas, żywego WebGL i niezerowego drawing buffer. Testy solvera oraz interfejsu przeprowadzić z aktywnym workerem utrzymania i bez niego.

**Reguła decyzji.** Celem jest brak mierzalnego pogorszenia. Jako początkowe granice rozdzielczości pomiaru przyjąć 2% dla wydajności solvera, 3% dla łącznej przepustowości agentów i 5% dla czasu buildu, startu, HMR i p95 API. To propozycje do kalibracji, bez automatycznej akceptacji wolniejszej funkcji. Powtarzalne spowolnienie blokuje włączenie nawet poniżej tych wartości. Dla metryk czasu sprawdzać górną granicę 95% przedziału stosunku nowy/baza, dla przepustowości odpowiednio dolną. Przy zbyt dużym szumie rozszerzyć próbę lub pozostawić funkcję wyłączoną jako `NOT VERIFIED`. Dla prawie zerowych czasów raportować dodatkowo różnice bezwzględne.

Porównywać przy wystarczającym miejscu i przy presji osobno. Gdy przewidywane zapisy przekraczają dostępne miejsce, kolejka jest świadomym ograniczeniem dopuszczania nowych buildów. Raportować łączny czas ukończenia, również oczekiwanie. Nie ukrywać kosztu w pracy tła.

### 10.4. Bramka stabilizacji zajętości

1. Przygotować stałą grupę kontrolną oraz rozgrzany zbiór zależności. Zmierzyć stan początkowy. Dla każdego silnika przejść co najmniej 50 pełnych cykli worktree. Proponowany zestaw obejmuje 15 identycznych wejść, 15 unikalnych generacji, 10 cykli z testami, 5 przerwanych i 5 mieszanych ze starym formatem. Dodatkowo wymusić przeploty trzech agentów i większe obciążenie w granicach udowodnionej pojemności.
2. Po każdym cyklu mierzyć saldo bieżących grup, zamkniętych namespace, prywatnych targetów, cache nieprzypiętego, archiwów, logów, obrazów i nieznanych danych. Pomiary 10, 25 i 50 wykonać także po opróżnieniu kolejki. Ustawić stały limit cache i identyczny zestaw grup docelowych.
3. Po zamknięciu grupy i rozliczeniu operacji wymagać **0 B** nieuzasadnionych pakietów, ukończonych targetów, stagingu i niezarejestrowanych danych po jej generacji. Żadne dodatkowe aktywne kontenery, obce mounty ani nieznane referencje nie mogą pozostać niezauważone.
4. Zmierzone zużycie po ustaleniu stanu musi mieścić się w sumie potwierdzonych unikalnych przypięć oraz jawnych limitów cache i danych technicznych, bez podwójnego liczenia. Dodatkowe trwałe dowody mają własną pozycję z przyrostem na zakończone zadanie i polityką archiwizacji. Nawet przy stałym rozmiarze cache niewyjaśniony przyrost w innej kategorii blokuje odbiór.
5. Powtórzyć cykle pokrywające co najmniej dwa pełne obroty limitu nieprzypiętego cache, jeśli 50 cykli go nie wypełnia. Porównać końcowe salda i wykonać ponowny GC bez nowych danych. Oczekiwane zero dodatkowych usunięć i brak nierozliczonych operacji w kontrolowanym teście. Dla późniejszego pilota na realnym hoście obserwować również dni 1, 7 i 14.


<a id="odbior"></a>
## 11. Wdrożenie, wycofanie i kryteria zamknięcia

### 11.1. Kolejność przełączeń

| Krok | Zakres | Warunek następnego kroku |
|---|---|---|
| 0 | Blokady P0.0 i pomiary bazowe | Brak szerokiego prune i usuwania control bez eksportu. Istniejące wejścia mają test ochronny |
| 1 | Czytniki nowych schematów, tylko obserwacja | Dwa niezależne spisy zgadzają się dla stabilnych zasobów. Różnice opisane dla aktywnych |
| 2 | Jedna syntetyczna grupa każdego silnika | Udany close, wznowienie po przerwaniu i brak ingerencji w grupę kontrolną |
| 3 | Pomiar i przydział miejsca, kolejka, P4 | Brak podwójnego przydziału przy konkurencji, terminalny status każdego zapisu, bezpieczna ścieżka odzyskania |
| 4 | Kompaktowy pakiet i wspólny toolchain, osobne przełączniki | Sprawdzona diagnostyka, odbiór runtime, próba regresji i kontrolowany powrót do poprzedniego pakietu |
| 5 | Nowe trafienia P2.2 i P2.3 | Najpierw porównanie w tle. Zero błędnych trafień, pełna zgodność klientów, potwierdzona korzyść czasowa |
| 6 | Pilotaż istniejącej grupy i stopniowe rozszerzenie | Uzgodnione saldo, pełne dane, brak regresji. Każda kolejna grupa przechodzi niezależne sprawdzenie |
| 7 | Obserwacja długotrwała | Raport po 14 dniach i rozliczona lista historycznych pozostałości. Osobny status dla niedostępnych środowisk |

Wdrożenie ma osobne ustawienia dla pomiaru, egzekwowania przydziału, workera retencji, profilu diagnostycznego, indeksu referencji i rozszerzonego ponownego użycia. Stan ustawień zapisywać w dowodzie danej próby. Przełącznik funkcji nie pozwala obchodzić ochrony danych.

**Zależności techniczne.** P0.1 jest warunkiem wykonania P0.2 na silniku. P0.2 poprzedza mutacje P0.3 i P3.2. Najpierw wdrożyć ochronę plików i wznowień P0.4 oraz P0.5, potem dopuścić transakcję P0.3 do użycia na istniejących danych. P1.3 oraz P2.2 mogą testować nowe linki na danych syntetycznych, ale ich włączenie wymaga P2.4. P2.3 wymaga P2.1, czytników obu formatów i poprawnego P2.2. P3.1 dostarcza wersjonowane miejsce na metadane także dla P2.2 oraz P3.3. Wcześniejsze próby P3.3 są obliczeniowe i nie rezerwują miejsca. Egzekwowanie wymaga P3.4 i udokumentowania objętych operacji w P4.1. Dla wdrożenia historycznego obowiązuje dodatkowo pozytywna próba M3 na danych testowych.

**Pierwszy pakiet zmian do scalenia** obejmuje P0.0 z testami komend, oba miejsca wywołania trim w TestLabie, ochronę control i propagowanie błędów. Równolegle przygotować zestaw odczytów Docker/Podman do P0.1. Drugi pakiet dostarcza odczytowy raport P0.2. Dopiero po tych krokach włączyć wykonywanie nowej procedury zamknięcia. P1.1 może od razu działać na syntetycznej grupie z odpowiednią ilością miejsca.

### 11.2. Wycofanie

- **Niespójność danych** — natychmiast zatrzymać kolejne mutacje powiązanego zakresu, zapisać ostatni stan, zabezpieczyć dowody i rozpocząć kwalifikowane recovery. Nie odblokowywać worktree przez usunięcie pliku lock. Nie cofać kodu do wersji ponownie dopuszczającej niebezpieczny GC.
- **Regresja rozmiaru lub diagnostyki** — przywrócić poprzedni profil dla kolejnych publikacji. Zweryfikowany rollback uruchamiać wyłącznie po sprawdzeniu zgodności i potwierdzonym drain. Sam fakt jego zachowania nie dowodzi zgodności z aktualnym ABI.
- **Fałszywe trafienie cache** — wyłączyć rozszerzoną zgodność, zachować materiał diagnostyczny i wszystkie wiązania producentów. Wrócić do ścisłej identyfikacji. Zachować pierwotną identyfikację dotychczasowych wyników. Oznaczyć konkretne uruchomienia do ponownej oceny.
- **Problemy z blokadami lub wydajnością** — ograniczyć częstotliwość i IO workera, przejść na obserwację nowych optymalizacji, utrzymać ochronę i konserwatywny przydział miejsca. Nie zwalniać nieustalonych rezerwacji.
- **Niekompatybilny starszy klient** — zatrzymać wdrażanie nowych zapisów w tym zakresie. Pozostawić czytniki obu wersji i oryginalne dowody. Cofnięcie wersji nie może oddać procesu aplikacji klientowi, który nie potrafi zweryfikować jego stanu.
- **Po fizycznym usunięciu** — regenerować można wyłącznie dane uprzednio sklasyfikowane jako odtwarzalne. Cofnięcie commita nie przywraca skasowanych bajtów. Weryfikacja archiwum oraz kontrolna próba odtworzenia muszą poprzedzać nieodwracalną operację.

### 11.3. Dokumenty wymagające aktualizacji w trakcie wdrożenia

- [ ] Nowa ADR o zarządzaniu przestrzenią DEV, numer przydzielony na aktualnym masterze. Opisać granicę względem ADR 0067, lokalizację i wersjonowanie koordynacji, brak centralnego zarządzania solverami oraz zgodność z ADR 0076.
- [ ] Oddzielna decyzja dotycząca równoważności wejść DEV, tożsamości producenta, ograniczeń kwalifikacji i nowego formatu danych diagnostycznych. Wskazać jawnie, które decyzje zastępuje.
- [ ] Uzgodnić `docs/guides/shared-build-storage.md`, `docker-build-storage-lifecycle.md`, `docker-volume-development.md`, `fullmag-build-storage-governance.md` i odpowiednie sekcje `readme.md`. Rozstrzygnąć różnicę między wycofaniem prywatnego cache a fizycznym usunięciem wolumenu z unikalnym stanem. Zaktualizować inwentarz autorów zapisów oraz pomoc `just` przy dostarczeniu implementacji.
- [ ] W kontrakcie zamknięcia raportować trzy osobne wyniki — zasoby grupy wycofane, chronione archiwum/control obecne lub przeniesione, fizyczne obiekty usunięte. Tam, gdzie wymagana jest pełna likwidacja wolumenu, zachowany control oznacza nadal otwarty etap, z powodem i kolejnym krokiem.

### 11.4. Warunki uznania prac za zakończone

- [ ] Każdy punkt T01–T16 ma przypisany silnik, pełne SHA, identyfikator próby, dowód, wynik i recenzenta. Statusy `PASS`, `FAIL`, `BLOCKED` i `NOT VERIFIED` nie są zamienne.
- [ ] Nie wykazano utraty lub cichej podmiany plików chronionych. W niezależnym procesie udało się odczytać wymagane materiały i wznowić pracę.
- [ ] Po zamknięciu nie zostały nieuzasadnione prywatne kopie danych, niepotrzebne sieci i kontenery, nieznane referencje ani przekroczone budżety. Zachowane dane mają identyfikację właściciela, rozmiar i warunek dalszego przechowywania.
- [ ] Koszt pakietu i czas wykonania są zmierzone dla tych samych wejść. Zapisano przyczyny wszystkich nietrafień cache i osobno pokazano trafienia bieżącego pakietu, wspólne restore, odbudowy po usunięciu indeksu i prawdziwe kompilacje.
- [ ] Presja wolnego miejsca odracza wyłącznie wymagające alokacji operacje. Przy wystarczającym miejscu różne klucze budują równolegle. Testy powtarzalnego obciążenia i konkurencji spełniają progi z 10.3 i 10.4.
- [ ] Po świadomym odroczeniu kolejka podejmuje zadanie ponownie. Nie ma wyniku `succeeded` maskującego niezakończoną wymaganą operację. Nie osiągnięto stabilizacji przez przeniesienie przyrostu do archiwum, obrazu lub innego wolumenu.
- [ ] Podać osobno stan nowego kodu oraz wynik odzyskania na każdym historycznym magazynie. Do czasu potwierdzenia oryginalnego wolumenu pozycja 534,18 GB pozostaje otwarta. Raport nie zamienia prognoz w odzyskane bajty.

<a id="pokrycie"></a>
## 12. Mapa pokrycia audytu

| Problem | Zadanie | Dowód rozstrzygający |
|---|---|---|
| Limit wyłącznie na `artifacts` i zawyżone sumowanie hardlinków | P0.2, P3.2–P3.4 | T09, T14 i bilans przed/po |
| Nadmiarowe backupy, nieprzypisani kandydaci, kwarantanna i staging | P3.1–P3.2 | T05, T08 |
| Duży DWARF w procesach pomocniczych, powielone biblioteki | P1.1–P1.3, P2.4 | Profil rozmiaru, T08, T13, T15 |
| Inne ID obrazu przy zgodnych wejściach | P2.1, P3.5 | T02, T03, T16 |
| Zmiana Git bez zmiany wykonywanego kodu, ryzyko fałszywej identyfikacji | P2.3 | T04 i kontrola pochodzenia |
| Kolejny build istniejącego pakietu po GC | P2.2, P2.4 | T06, T08 |
| Rozbieżne close, finish, gc, znikający rejestr i szybka ścieżka bez stanu | P0.0, P0.3–P0.5 | T07, T08, T11 |
| Błędne rozpoznanie Podmana, innych konsumentów i starych namespace | P0.1, P0.4 | T07, T10, T12 |
| Pozorny sukces i brak ponowienia po blokadzie | P3.1 | Test supervisora i T08, T10 |
| Jednoczesne przydzielanie tego samego miejsca i pomiar innego dysku | P3.3–P3.4 | T03, T09 |
| TestLab, globalny trim i niekontrolowane cache zależności | P0.0, P3.5 | T07, T10, T16, bramka CI |
| Prywatne targety, incremental, duplikacja Cargo, Next.js i historia prób | P4.1–P4.3 | T01, T08, T14, T15 |
| Dane recovery i naukowe ukryte pod nazwą cache | P0.5, P4.4 | T12, T13 |
| Historyczne wolumeny z raportu | M1–M4 | Zweryfikowany bilans na właściwym silniku |

**Najważniejszy warunek końcowy** — po kolejnych falach pracy można wskazać, z czego wynika każdy istotny przyrost, kto nadal używa tych danych, kiedy zostaną ponownie ocenione i czy następny build zmieści się bez zagrożenia dla istniejących wyników.
