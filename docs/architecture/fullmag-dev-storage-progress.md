# Magazyn DEV Fullmaga. Stan wdrożenia P0–P4

31 grudnia 2026 r. · [Masterplan i kryteria odbioru](fullmag-masterplan-storage-p0-p4.md) · [PR 1031](https://github.com/MateuszZelent/fullmag/pull/1031)

**T01–T16 przeszły na Podmanie w zakresie macierzy.**
[Ostatnie próby T04 i T15](fullmag-dev-storage-qualification.md)
obejmują ponowne użycie po dodaniu do indeksu Git, poprawione przykłady
GPU i pomiary wydajności. **Pełny odbiór wdrożenia jest otwarty.**
Skanowanie co 100 ms spowalnia FEM CPU i pozostaje wyłączone.
[Analiza wzrostu o 12,96 GB](fullmag-dev-storage-allocation.md)
rozdziela unikalne bloki od nazw wskazujących te same dane.
Rezerwacje chronią start operacji współpracujących klientów.
Stare uruchomienia, ręczne zapisy i niezmienione wersje launchera
mogą ominąć tę kontrolę. Nie rozszerzono domyślnej retencji starszych pakietów.
Okres obserwacji trwa od 30 grudnia 2026 do 13 stycznia 2027 r.
Wolumenu 534,18 GB z pierwotnego zestawienia nie odnaleziono w tym
magazynie. Nie przypisujemy mu żadnego odzysku miejsca.

Środowiskiem pomiarowym jest rootless Podman 6.1.3 w Linux/WSL.
Nazwy recept `docker-*` są historyczne. Adapter sprawdza gniazdo, użytkownika,
tożsamość magazynu oraz natywne mounty Podmana. Zgodność z interfejsem Docker
API i testy na atrapach nie stanowią kwalifikacji osobnego Docker Engine.
Tego silnika nie uruchamiano na hoście użytkownika.

## Co wyjaśnia wzrost zajętości

1. Limit 8 wpisów i 64 GiB dotyczy indeksu `artifacts`. Każdy nadal podłączony
   katalog w `groups` może utrzymywać bieżącą generację i bezpośredni rollback.
   Usunięcie nazwy w indeksie nie zwalnia danych, gdy plik ma inne dowiązania.
   Po utracie ostatniego wpisu pod kluczem starszy klient może ponownie
   zbudować te same bajty.
2. Przy zmiennym kluczu wejść nawet podobne gałęzie mają odrębne pliki.
   Na badanym pakiecie 5,21 GB z 6,43 GB to informacje DWARF. Nowa pełna
   generacja jest droga także po ograniczeniu liczby kopii. Samo ograniczenie
   liczby starszych wersji nie usuwa przyczyny. W historycznym zestawieniu
   20 największych grup pozostawało tylko 8 wersji ponad jeden rollback.
3. Zatrzymane kontenery, przerwane operacje, różne profile mountów i brak
   historii właściciela mogą pozostawiać przestrzenie grup po zniknięciu
   checkoutu. Blokada jest prawidłowa, dopóki brakuje dowodów. Potrzebne
   są odtworzenie powiązań i ponowna kwalifikacja konkretnej generacji.
4. Zdrowe API nie gwarantuje prawidłowej retencji. W próbie nowej wersji
   na Podmanie wystąpił błąd praw do nowego podkatalogu `maintenance-v1`.
   Rozwiązanie tworzy go pod blokadą inicjalizatora i przekazuje wyłącznie
   nowy katalog UID/GID 65532. Ten błąd dotyczy pilotażu i nie ustala
   historycznej przyczyny problemu z 534,18 GB.
5. Oddzielny koszt mają katalogi QA, prywatne targety Cargo, Next.js,
   zależności frontendu, warstwy obrazów i pliki otwarte przez działające
   procesy. Zmiana licznika logicznego, liczby tagów i wolnego miejsca
   na urządzeniu to różne pomiary.

## Co jest w kodzie

| Punkt | Procedura i sprawdzony zakres | Pozostałe warunki |
|---|---|---|
| P0.0 | Domyślny podgląd GC i trim. Blokady szerokiego prune, usuwania control i starych zadań TestLaba. | Bramki T07, T11 i T16 przeszły w kontrolowanych grupach B. Zbiorcze sprzątanie pozostaje wyłączone. |
| P0.1 | `docker_engine_inventory.py`, weryfikacja podkatalogów, CDI, cgroups i wznowienie obserwacji bez ponawiania buildu. | Pozostałe przypadki odzyskiwania. Odbiór tego wdrożenia obejmuje wyłącznie Podmana. |
| P0.2 | `docker_storage_inventory.py` i `backend_storage_inventory.py`. Przebiegi po deskryptorach, rozdzielenie kosztu wyłącznego, współdzielonego i nieznanego, stan workera. | Brak czytnika zostawia `unknown`. Osobny pomiar obrazów i SizeRw nie ustala łącznej alokacji. Dziennik pojemności mierzy także wolne bajty nośnika nadrzędnego WSL. Brakuje pełnego rozliczenia warstw Buildah. |
| P0.3 | `docker_group_close.py` wymaga potwierdzenia bezczynności i zakończenia, sprawdza dokładne ID usług, sieć oraz stan grupy. Start na Podmanie weryfikuje generację pod blokadą wspólną z zamknięciem. Kontrola obrazu poprzedza zapis planu. | Pełne zamknięcie po integracji. Brak automatycznej likwidacji niezakwalifikowanych rekordów przez GC. |
| P0.4 | Rejestr generacji i właścicieli, dziennik v2 na poziomie pliku, rozpoznanie historycznych namespace i przypadków zajętej blokady. | Dawne grupy bez pełnych dowodów pozostają zablokowane. Próby T08 objęły przerwania w testowych zasobach oraz odmowę wobec niejednoznacznych wyników. |
| P0.5 | Osobne porównanie chronionych rekordów control i ledger przed i po wycofaniu cache. | Brak zweryfikowanego eksportu i odtworzenia całego control. Jego usunięcie pozostaje zablokowane. |
| P1.1 | Inwentaryzacja ELF, SHA i bloków, eksperymenty na odrębnej kopii pod blokadą w przypiętym backendzie. | Porównanie wariantu linkera, wydzielonych symboli, narzędzi i diagnostyki we wszystkich rolach. |
| P1.2–P1.3 | Profil `link-zlib-v1`, wersje narzędzi i zasady aliasów SONAME mają bramki kwalifikacji. | Brak zatwierdzonych dowodów dla produkcji. Domyślna publikacja pozostaje bazowa. |
| P2.1 | Opcjonalny katalog obrazów, pojedynczy producent na klucz. Stary obraz zachowuje status `legacy-private`. | Równoległe zimne wejścia i odtworzenie po awarii rzeczywistego producenta. |
| P2.2 | Przy wycofaniu nowy czytnik może zatrzymać zapieczętowany katalog producenta przez rename, gdy wszystkie pliki mają inne dowiązania. Limit 16 wpisów i 64 GiB logicznych w `maintenance-v1/references`. | Utrata wszystkich dowodów producenta daje chybienie. Powrót do odrębnego czytnika przeszedł na danych testowych T12. Produkcyjne rozszerzenie trafień czeka na kwalifikację. |
| P2.3 | Porównanie v2 nadal ma `authorizes_reuse=false`. Grupa może jawnie włączyć [lokalną kontrolę indeksu](../adr/0097-dev-package-origin-and-reuse.md) w ramach jednego commita. | Przy zmianie commita, profilu lub obrazu pozostaje rygorystyczna decyzja v1. |
| P2.4 | Odczyt zapieczętowanych plików przez stały deskryptor i kontrola bibliotek FEM w Rust. | T10 potwierdził równoległość z Solve. W T15 zaliczono progi dla pojedynczej kontroli. Wykluczono cykliczny skan co 100 ms. |
| P3.1–P3.2 | Ponowienia przy zajętej blokadzie, kod 75, weryfikacja metadanych i trwały spis plików odpinanych do stagingu. Wznowienie po przerwaniu po pierwszym unlink. | Nieprzypisany staging blokuje GC. Potrzebny pomiar pod pełnym obciążeniem. |
| P3.3–P3.4 | Globalne przydziały dla współpracujących launcherów rootless Podmana. Weryfikacja w dwóch magazynach i przy rzeczywistym zaniku procesu. | Starsze launchery pozostają poza protokołem. Brak twardych limitów dla procesów zewnętrznych. |
| P3.5 | Usunięcie niezależnych ścieżek GC w TestLabie, spis tagów, bramka dla wtórnego aliasu obrazu. Sprawdzenie pojemności Podmana przed zajęciem slotu i dołączeniem frontendu. | Bez odrębnego dowodu buildera automatyczne przycinanie pozostaje wyłączone. |
| P4.1–P4.2 | Rejestr zapisujących control, odrębny target QA, pomiar jego unikalnych bloków i progu przeglądu 32 GiB, protokół potwierdzenia wyjścia gościa, kontrole Cargo oraz MTJ i RKKY. | Potwierdzenia agentów i selektywne odzyskanie prywatnego targetu QA. Nie usuwać nieprzypisanych danych. |
| P4.3–P4.4 | Klucz instalacji pnpm, limity prób i logów, zachowanie oraz kontrola materiałów BORIS, GSG, MTJ, eksportów i testów przeglądarki. | T13 potwierdził odczyt projektu i wznowienie obserwacji zakończonego GPU. Historyczne pozostałości wymagają odrębnej decyzji. |

Zasady i kolejność wdrażania opisują propozycje
[ADR 0096](../adr/0096-dev-storage-admission-and-retirement.md) i
[ADR 0097](../adr/0097-dev-package-origin-and-reuse.md).

## T08 · Przerwanie odzyskiwania rotacji pakietu

Po odtworzeniu starego pakietu kontroler sprawdza jego manifest i tożsamość
plików. Do zamknięcia dziennika zachowuje kompletny katalog kandydata z
oznaczeniem `ready`. Kolejny etap startu stosuje dotychczasową weryfikację
publikacji albo archiwizacji. Brak danych potrzebnych do zweryfikowania
pochodzenia zatrzymuje operację. Nie wprowadzamy dodatkowego dziennika,
którego wcześniejsze wersje nie potrafią odczytać.

Usunięcie pustej kopii wymaga zgodności jej metadanych. Do usunięcia
katalogu służy wyłącznie `rmdir`. Plik dodany po inspekcji uniemożliwia
usunięcie katalogu i pozostaje na miejscu. Macierz T08 sprawdza ponowne
przerwanie odzyskiwania przed przeniesieniem, po przeniesieniu części starej
generacji oraz po częściowym opublikowaniu następnej.
Niepełny zapis tymczasowego dziennika sprzed jego publikacji nadal wymaga
interwencji operatora. Procedura zachowuje taki plik.

## Pomiar Podmana

Badany wolumen to `fullmag-shared-packages-v1-042190e38e896216f9ae7148`.
Wolumenów kończących się na `4881c0403b693b235f4eadec` oraz
`fbbfe4de7790b20f7fe28bd8` nie było w tym magazynie. **Odzysk historycznych
534,18 GB i 5,79 GB pozostaje niezweryfikowany.** Nie wywołano zbiorowego
usuwania ani sprzątania obcych grup.

| Moment | Grupy | Bajty logiczne plików | Bajty bloków unikalnych | W tym bloki z wieloma dowiązaniami |
|---|---:|---:|---:|---:|
| Pierwszy stabilny spis | 7 | 129 194 135 424 | 96 702 119 936 | 32 370 139 136 |
| Podczas drugiego buildu | 8 | 135 564 057 473 | 96 677 154 816 | 38 758 981 632 |
| Po drugiej publikacji i ręcznej kontroli | 8 | 148 417 248 284 | 103 097 675 776 | 45 179 420 672 |

Spis po publikacji B objął 952 wpisy. Skrót metadanych wynosi
`af6162d5ef5f81ecfbbc1e491758fe01695dae659b3b592b6e55b15a2aa519cb`.
Dla grupy zadania 151 552 B było wyłącznych, a 12 840 869 888 B miało
dowiązania poza grupą. Po drugiej publikacji przybyło 12 853 190 811 B
według ścieżek oraz 6 420 520 960 B według unikalnych bloków plików.
W czasie pomiarów inne grupy pozostawały aktywne. Różnice opisują cały
wolumen. Nie przypisujemy ich w całości jednej operacji.

Dwa kolejne odczyty po połączeniu danych z rejestrem dały ten sam skrót
metadanych. Cztery grupy miały aktywnych konsumentów, dwie zatrzymanych,
dwie pozostały nierozliczone. Dla tej ostatniej pary kod wyjścia 2 jest
zamierzony. Tabela dotyczy tylko `…042190e38e896216f9ae7148`.

| Początek klucza | Wpis rejestru | Bloki plików w grupie | Wyłączne | Wspólne z innymi katalogami |
|---|---|---:|---:|---:|
| `118301fd04` | `active`, brak checkoutu w Git | 6 420 533 248 B | 77 824 B | 6 420 455 424 B |
| `50f7f57d8a` | `blocked`, checkout bez podłączonego konsumenta grupy | 12 799 995 904 B | 12 799 995 904 B | 0 B |

Rejestr drugiej grupy wskazuje odmowę identyfikacji procesu pomocniczego
Podmana przed zapisem planu. Dodatkowy spis potwierdził działający
`build-control` o wskazanej nazwie, montujący wyłącznie `/control`.
Tego przypadku nie widać w spisie samych mountów pakietów. Raport oznacza
go jako `control-consumer-without-package`. Grupa ma bieżący pakiet i jeden
backup. Przed wznowieniem wymagane są sprawdzenia oryginalnego właściciela,
planu, próby i zależności wyników opisane w [procedurze odzyskiwania](../guides/fullmag-build-storage-governance.md#wznowienie-po-odmowie-przed-zapisaniem-planu).
Pierwsza grupa wymaga sprawdzenia historii rejestru i aktywnych operacji.
Nie wznawiano obcych operacji. Żaden rozmiar w tej tabeli nie jest zgodą na
wycofanie zasobów ani obietnicą odzysku miejsca.

Spis współdzielonego pnpm objął 50 566 plików w widoku `store` i wykazał
1 176 321 079 B logicznych oraz 1 317 076 992 B w blokach. Szybki spis
control po ręcznym sprawdzeniu wykazał cztery automatyczne próby ze stanem
`succeeded`, jedną historyczną `failed` w grupie testowej i trzy wolumeny bez
potwierdzonego czytnika. Kod 2 zachowuje informację o niepełnej obserwacji.
Podgląd `worktree-gc` nie zakwalifikował żadnego celu. Podgląd
`docker-cache-trim` wskazał 31 zachowanych i 5 zablokowanych tagów.

Niezależne `deep layers` po zatrzymaniu obu usług wskazało 55 tagów DEV
i 33 identyfikatory obrazu. Ze znalezionych 353 różnych skrótów warstw
179 wystąpiło w więcej niż jednym obrazie. W tym zestawieniu są też tagi
bazowe. Widok `image ls` skracał prefiks `docker.io/fullmag/`, który
znajdował się w `RepoTags`. Uzgodnienie nazw dotyczy tylko odczytu.
Suma próbek `SizeRw` z 12 zweryfikowanych usług wyniosła 2 452 607 B.
Na grupę testową przypadało 232 480 B dla backendu i 26 796 B dla
frontendu. Wynik nie obejmuje danych w wolumenach i współdzielonych
warstwach obrazów. Nie wyliczono z niego odzysku miejsca.

## Próby w środowisku roboczym

Grupa `fullmag-worktree-storage-p0-p4-20261230-0f0f066072a8eefa` używała
portu loopback 3374 oraz potwierdzonego celu CUDA `89-real`. Baza gałęzi
to `e66cb6e34cea28c9c88e01f9073e302ed7d06ff8`.
Pierwsze dwie kompilacje odbyły się na zmieniającej się gałęzi. Każda ma własny
zapisany commit i skrót źródeł. Nie są porównaniem czasu dla jednakowych
wejść ani walidacją finalnego HEAD.

| Operacja | Identyfikator próby | Wynik |
|---|---|---|
| Obraz zależności | `d372a635aee74a589f6b32a13ada7d1c` | Zbudowany przez Compose w Podmanie po korekcie wyboru buildera. |
| Ponowne żądanie z włączonym katalogiem | `b077e8eeb79e4a7389518237ff81b108` | Trafienie `legacy-private`. Nie dowodzi działania wspólnego producenta na pustym magazynie. |
| DEV A | `866ca32b9f544bb9915c19414c06b745` | Sukces. Make 934 161 ms, pakowanie 15 522 ms, 25 plików. |
| Kontrole A | `e55cdeea1691495e894df0b6953f0d06` | 70 testów Python i 4 Rust w usłudze backend. |
| Kontrole B | `46224e80138a486d98225c043eb7e2c6` | 74 testy Python i 4 Rust w tym samym backendzie. Ponowny krok Cargo 0,47 s. |
| Zatrzymanie A | `8360669ce9f7445a9013f957504968de` | Obie usługi zakończyły pracę z kodem 0. |
| Odtworzenie usług | `c5122578cfca416089848d2305018f73` | Zachowana grupa i dane przy zmianie obrazu. |
| DEV B | `17520464e1184c58abaf01ca2306a741` | Po sygnale SIGTERM klienta dokończono obserwację na tej samej blokadzie. Bez ponawiania startu. Make 746 953 ms, pakowanie 10 163 ms, 25 plików. |
| Automatyczna retencja B | `c55ceeed77c04f2c95bc6400099e0356` | Błąd praw do nowego katalogu. Zdarzenie pozostaje widoczne w spisie automatycznych prób. |
| Przygotowanie metadanych | `5798548007894094b37b89a1a21cdbf2` | Utworzono `maintenance-v1` pod istniejącą blokadą. Bez montowania wolumenów Cargo i pnpm. |
| Ręczna retencja B | `8aa7f2bd8cb3445abf277219a8be6c66` | Sukces. Current i rollback zachowane. 58 272 922 556 B logicznie w indeksie. Zero odpiętych wpisów i zwolnionych referencji, brak stagingu. Do tej próby ustawiono 1000 wpisów i 1 TiB, aby nie wycofywać danych na wspólnym hoście. |
| Zatrzymanie B | `7f190580796441cc9315f82354132a83` | Obie usługi zakończyły pracę z kodem 0. Dane pozostają dostępne do kontroli przed integracją. |

Po zatrzymaniu B dwa odczyty planu `fullmag.group-close.v2` dały ten sam
skrót `1ba1384bac663cac0aee44fb40e2e7a00695054d16b24875b5e6603d8fa45f2d`.
Sprawdzono 16 dowodów, obie zatrzymane usługi, brak znacznika aktywnej
operacji i zgodność rejestru prywatnej grupy. Był to podgląd bez odłączania
kontenerów i bez kasowania cache.

Po włączeniu poprawek z [PR 1033](https://github.com/MateuszZelent/fullmag/pull/1033)
trzeci odczyt planu dał ten sam skrót. Krótkotrwały proces kontrolny grupy
potwierdził zgodność natywnego odczytu Podmana i widoku przez API Docker
dla obrazu, komendy, uprawnień i montowań. Zakończył się z kodem 0.
Sprawdzenie `existing_only` potwierdziło obecność oryginalnego wolumenu
i brak aktywnej próby, zapisanego planu i znacznika zamknięcia.
Testy z atrapami pokryły odmowę po spóźnionym zapisie, wznowienie
sprzed utworzenia planu oraz pełne ponowienie spisu po zniknięciu
kontenera. Na rzeczywistym hoście nie wywoływano awarii ani wycofania
danych w celu sprawdzenia tego scenariusza.

**Identyfikacja kompilacji**

- A powstała dla `fcf870c271083ab01d306a50b84ba3421374f315`,
  snapshot `470fafb2a855c4c8a5766e3d6d9fa571d90ca3eb3d22c98ec5ad0496fb663c0a`.
  Skrót potwierdzenia to `bddc57a8e47673c0793bdec769192f2b226d10c532288a8c679a611abc005c99`.
  Koszt plików wyniósł 6 426 558 660 B logicznych, w tym 5 207 066 570 B
  DWARF i 72 189 888 B tablicy symboli.
- B powstała dla `f6f8228dc159096fa3ada0787db4bf52a01d9373`,
  snapshot `7e69573b9621d4a13d56a4bd7bf98828d19d4da98e246a805d35652c08ac92a2`.
  Obraz backendu to `sha256:9890a96e48f0e9c2d4453b5c4c23eb2689df96bc2b11de6a9a13ec5303f4d892`.
  Skrót potwierdzenia to `0c938787ac27c1440a0ae4e5650fc4c0506b85d605ccd6a3aeaf648d407e190a`,
  konfiguracji `ef04fdf2d7ba3008d99403269c9042d6421c9dbe5e82ba752a23b41391a566f2`.
  Porównanie wejść wykazało zmianę plików, wyłączeń, obrazu oraz wejść
  toolchaina i buildu. Tryb obserwacji nie dopuścił dodatkowego trafienia.

### T01 na Podmanie po naprawie inicjalizacji

**PASS w tej konfiguracji.** Zimny build aplikacji i dziesięć kolejnych
restartów bez zmian. Zakres obejmuje zachowanie pakietów przy trafieniu
oraz pracę automatycznego kontrolera. Wspólne GC działało w trybie podglądu.
Test nie kwalifikuje rzeczywistego odpinania współdzielonych plików,
zimnego obrazu zależności, innego silnika ani wydajności solverów.

Próba C odbyła się na czystym lokalnym commicie `f45bc7a75f632e8ad856155caa201ea7be1b37a3`.
W [PR 1031](https://github.com/MateuszZelent/fullmag/pull/1031) zawartość
odpowiada commitowi `b17dd66ac6dde3edc4403cf29c31257d448060ab`.
Drzewo Git obu commitów to `2576575c2c6dfaa47350a7c1a6b1148b8272212f`.
Skrót zarejestrowanego snapshotu to `b1ca2e1ddea4dd347eeb946683e7d15202b2420baafbbb7cecc76590f6874a04`.
Publikacja na GitHubie ma własny identyfikator commita. Klucz v1 uwzględnia
commit, więc zgodność treści nie oznacza trafienia pomiędzy checkoutami.

| Parametr | Wartość |
|---|---|
| Podman | rootless 6.1.3, WSL, Compose 2.40.3, RTX 4070, `89-real`, port 3374 |
| Grupa | `fullmag-worktree-storage-p0-p4-20261230-0f0f066072a8eefa` |
| Sprawdzenie obrazu zależności | `4462c078a6184eacaec731fd0c5edd74`, trafienie |
| Odtworzenie zatrzymanych usług B | `67ba20a4515f4a4b971e694eebe17782` |
| Obraz nowego backendu | `sha256:ee72aed386e2f2f7a29c36f40305f20e0c40bff3fa12f4745561b83f3ed4ed7b`, próba `a068a4af1fb5410694503daa3964446a` |
| DEV C | `0e4295d8f9b94bcfa0333c6f5229ebed`, `backend_package_cache_hit=false` |
| Konfiguracja | `e1070bcf11c0d3623a2ac19472ca78653f33a51f22169261ee664a30c170948d` |
| Backend | `4b5c86f16e558b944c6c28d2816538e1e91a3e1101bde75a8b603f1564e323b7` |
| Frontend | `e67c2b38ac4de551c6cb5df792c3a92a3c899a940da9f69ba55ab1d5b736ba95` |
| Klucz grupy | `05a6446a7ab2142769c44a483fad74891f3db81886fe82a74bcef19fafbc0650` |
| SHA-256 potwierdzenia pakietu | `c4fca048f318ebe3a810fcce5b464dc3e1ac5c81a1cf8c9d455f416230f7c031` |
| Pierwsza automatyczna kontrola C | `d6aa01b19abf4416876b25d53f35888a`, kod 0 |
| Weryfikacja integralności C | `52a26a5150a442ceb36579d5d6adf3de`, 77 testów Python i 4 Rust |
| Zatrzymanie C po testach | `a37b496f37d04e0aa2d9f06324c69319`, obie usługi zakończone z kodem 0 |

Użyto `FULLMAG_DEV_CUDA_ARCHITECTURES=89-real` oraz
`FULLMAG_DEV_SHARED_GC_PREVIEW=1`. W tym samym katalogu wywołano
`just docker-dev-toolchain`, `just docker-dev "$PWD" 3374 "" required`,
następnie po każdorazowej kontroli tożsamości i bezczynności
`just docker-dev-restart-idle "$attempt" "$config_sha256" "$PWD" 3374`.
Piny odnoszą się do DEV C. Po każdej iteracji musiały zgadzać się
kontenery, obraz, commit, snapshot, konfiguracja i potwierdzenie pakietu.
Każdy wynik workera sprawdzono względem nowego startu i klucza grupy.
Odczyt przed pierwszym restartem i po ostatnim objął cały wolumen pakietów.
Na końcu wykonano `just docker-dev-control-checks "$PWD" storage-integrity`
oraz `just docker-dev-stop-idle "$attempt" "$config_sha256" "$PWD" 3374`.

| Nr | Próba restartu | Próba automatycznej retencji | Start backendu UTC | Polecenie restartu [s] | Kontrola pakietu [ms] |
|---:|---|---|---|---:|---:|
| 1 | `0f7b82e8660d400ab27dfebdf817fe33` | `7b30212ddfb64de8a0d87018bcbdedec` | 11:37:50 | 112,22 | 4352 |
| 2 | `d02dc54b2afb4e58819ac1468a269715` | `54e9377f661343cc96a177517bdb564b` | 11:39:54 | 97,89 | 4103 |
| 3 | `3a43a9a6c76a42c49c52cb902ffe1a94` | `e8f02a50261b40b6920782313d3b3984` | 11:41:44 | 101,50 | 4301 |
| 4 | `3f7c1bc6df294a798b860cb8e3f2fd5c` | `2a3f60ebc24e42d29193cc6f25ee2468` | 11:43:39 | 102,43 | 4149 |
| 5 | `1062b6a5f6924caabedd863d94924652` | `527336db1d70444a8d1778de1a3027f8` | 11:45:33 | 95,63 | 4098 |
| 6 | `fbebce4425d24d5cb818b9274b291c13` | `b0a69cb577684ca2849d69fc737fd644` | 11:47:20 | 94,68 | 4105 |
| 7 | `11693c73a9134ca48b62bc05149b73c0` | `1af7a1d082f14265a7ca1dbce6f73ef1` | 11:49:07 | 94,00 | 4093 |
| 8 | `57310d3eddd7462a8db1b41272e21c0c` | `9795368a7111491581e0d2ecb5fe13e8` | 11:50:54 | 93,94 | 4069 |
| 9 | `8c92a91e2ec2453cb08fc1d4e4488689` | `c6961658cc464fc9a5bdfaa6a37df396` | 11:52:40 | 93,79 | 4195 |
| 10 | `395b1b70003f43d887069b230e7518a7` | `b5582a74e07346c1ac80b77f94d72e1c` | 11:54:27 | 93,26 | 4062 |

Log zawiera 11 startów, jeden Make, jedną publikację 25 plików,
10 zdarzeń `cache-hit` oraz 11 weryfikacji kompletu plików. Czas Make
wyniósł 1 282 292 ms, pakowania 15 548 ms, pierwszej weryfikacji 4649 ms.
Mediana czasu polecenia restartu to 95,155 s, a sprawdzenia pakietu
4104 ms. To dwa różne pomiary. Nie przeprowadzono porównania parami
z tą samą wersją aplikacji i kontrolowanym obciążeniem.

| Pomiar wolumenu `…042190e38e896216f9ae7148` | Przed restartami [B] | Po 10 restartach [B] |
|---|---:|---:|
| Rozmiar logiczny | 167 697 529 236 | 167 697 529 236 |
| Bloki plików policzone jednokrotnie | 115 939 004 416 | 115 939 004 416 |
| Bloki grupy C | 12 841 086 976 | 12 841 086 976 |
| Wyłącznie w grupie C | 172 032 | 172 032 |

Skrót metadanych w obu próbach wyniósł
`cec53441417773b3cdf131ffa8c4c7b2ecdce15f77b93596ec83bf31529288cd`. Bieżący katalog
zawierał 27 plików wraz z metadanymi. Pozostał dokładnie jeden rollback.
Własna retencja grupy działała standardowo. Wspólny indeks `artifacts`
w pierwszej próbie miał 71 126 293 492 B logicznych. W każdym z 11
przebiegów worker sprawdził partię dwóch kandydatów i nie odpiął żadnego
wpisu ani referencji. Zarejestrowano dalsze zaległości. Spis kontrolny
odczytał `shared_preview=true` i ostatnią próbę. Z dziewięciu wolumenów
control cztery nie miały potwierdzonego odczytu. Kod 2 zachował tę informację.

Podczas odrębnej kontroli z backendu C odczytano 13 335 plików w widoku
`home` współdzielonego Cargo, 234 760 577 B logicznych i 267 522 048 B
w blokach. Odczyt prywatnego control zmienił się pomiędzy przebiegami
i zawierał dowiązania symboliczne lub pliki specjalne. Pozostał oznaczony
`unknown`. Po zatrzymaniu C dwa odczyty planu zamknięcia potwierdziły
te same 16 dowodów i skrót
`fe81ee7b08ecdc6cacaf74664998b04dbef331f7c50e84ac159548b999f1ad14`.
Plan nie został wykonany. Oba zatrzymane kontenery, control i sieć
pozostają przypisane do zadania do czasu integracji.

## Koszt diagnostyki

W pierwszym obrazie zabrakło `patchelf` do pełnej walidacji publikacji.
Dla prywatnych kopii próba porównuje RPATH i RUNPATH przez `readelf`.
Próba `501937a0565d417c8084d3a471ac0ac8` potwierdziła przekroczenie
120 s dla `addr2line` na `bin/fullmag-api-resource-pool`.
Porównanie wielkości sprawdza następnie wszystkie bajty diagnostyki DWARF
na oryginale i kopii po dekompresji w ograniczonym buforze. Prawidłowa
symbolizacja programów, bibliotek i kontrolowanych stosów błędów pozostaje
odrębnym wymaganiem do publikacji. Pomiary nie zmieniają wskazania bieżącego
pakietu ani zasad dopuszczenia profilu.

### Dwie kopie tego samego pakietu B

Kontroler użył `--checkout-probe` ze skrótami trzech modułów QA, działającego
backendu i GNU Binutils 2.38 z jego obrazu. Obie próby mają ten sam skrót
wejść `e98332b396eefcfb4793f76cd91b1bb2682390cf4b8116542890b545d79de9d3`.
Poniżej podano bajty w jednostkach dziesiętnych oraz czas monotoniczny
prywatnego eksperymentu obejmującego kopię, kontrolę i sprzątanie.

| Pomiar | Baza | Kopia z kompresją zlib |
|---|---:|---:|
| Próba | `b8e55b51e9b94c1eb97efdab9f59adb7` | `700eb6fbda2b433ab07810e23526d26e` |
| Rozmiar logiczny w B | 6 426 558 660 | 1 975 523 116 |
| Bloki prywatnej kopii w B | 6 426 660 864 | 1 975 595 008 |
| DWARF w B | 5 207 066 570 | 793 817 655 |
| Tablica symboli w B | 72 189 888 | 72 189 888 |
| Szczytowy koszt plików roboczych w B | 6 426 660 864 | 2 317 991 936 |
| Licznik zapisów w B | 6 426 632 192 | 8 242 864 128 |
| Czas w s | 52,388 | 127,851 |
| Czas CPU w s | 41,385 | 126,981 |
| Weryfikacja w s | 26,362 | 34,209 |
| Obliczenie hashy w s | 4,303 | 1,008 |

Eksperyment zmniejszył rozmiar o **4 451 035 544 B (69,26%)** i spełnił
próg 2 000 000 000 B na tej próbce. Koszt to dodatkowe **75,46 s**
i 1 816 231 936 B w liczniku zapisów względem bazowej próby kopiowania.
Nie jest to prognoza kosztu kompresji na etapie linkowania. Po obu pomiarach
kontrola wszystkich 25 plików pakietu B potwierdziła te same SHA i skrót
potwierdzenia. Oryginał nadal zajmuje 6 420 439 040 B unikalnych bloków
powiązanych z indeksem. Obie prywatne kopie zostały zwolnione przez ich
własny kontroler. Nie zmieniono wersji domyślnej ani historycznych pakietów.

## Testy i granice odbioru

W serii po wdrożeniu podglądu wspólnego GC przeszło 3876 z 3882 testów
w 182 poleceniach. Sześć przypadków pominięto. Dodatkowy test odmowy przed
odtworzeniem usługi oraz powiązane kontrole startu i odzyskiwania przeszły
w późniejszym zestawie 69 testów. W CI na wersji C przeszły oba zestawy
`python-contracts`, kontrola magazynu w Ubuntu i Windows oraz testy
portalu i solvera TestLaba. W [teście Inspektora](https://github.com/MateuszZelent/fullmag/actions/runs/52737594639/job/163223321703)
punkt końcowy przeciągnięcia znalazł się poza widocznym obszarem.
Ten wynik jest odrębny od kwalifikacji T01.

Wykonano lokalny przegląd 182 poleceń skryptu
[`test_storage_lifecycle.sh`](../../scripts/ci/test_storage_lifecycle.sh).
W pierwszej serii uruchomiono 3832 testy, w tym 6 pominiętych. Jeden zestaw
przekroczył limit długości polecenia w sztucznie wydłużonym katalogu tymczasowym.
Po powtórzeniu `test_docker_volume_network_failure_reconcile` w zwykłym katalogu
przeszło 50/50 testów. Nie zmieniano limitu. Metodę wymagającą Make uruchomiono
w backendzie. Dla źródłowych testów interfejsu Docker wybrano konfigurację
atrap Docker. Nie połączono tych testów z Docker Engine. Po zmianach
punktowych wykonano ponownie właściwe podzbiory testów.
Po integracji czytnika Podmana z PR 1033 kolejny przebieg wszystkich
182 poleceń zgłosił 3857 testów, 6 pominiętych i brak awarii. Po poprawce
wejścia do wznowienia uruchomiono dodatkowo 257 testów powiązanych
z wycofaniem. Wyniki zestawów częściowo się pokrywają.
Po dodaniu obserwacji warstw i historycznych właścicieli zestaw 182
poleceń obejmował 3869 testów. Po zmianie kontroli zatrzymania obejmował
3872 testy. W obu seriach pominięto 6 testów i nie było błędów.

W próbie odczytowej dla potwierdzenia STOP B kontroler rozpoznał wszystkie
wymagane pola żądania zatrzymania. Podman zgłosił 800 528 150 528 B
i 65 605 991 wolnych inode na kontrolnym wolumenie. Próg 1280 MiB
i 256 inode obejmuje dziennik i przejściowe wpisy podczas publikacji.
Odmowę przy braku inode po uzyskaniu blokady oraz zachowanie 32 GiB dla
restartu sprawdzono na danych syntetycznych. Nie zapełniano dysku operatora.
Nie zmierzono minimalnego rozmiaru osobnego dziennika ratunkowego.

Po dodaniu kontroli `graphRoot` przeszły 192 testy powiązanych modułów.
Podman przed symulowanym pobraniem i budowaniem zwrócił odpowiednio
800 820 109 312 B oraz 800 819 568 640 B wolnego. Były to rzeczywiste
odczyty wstępne bez transferu i kompilacji. Osobny spis `fast layers`
wykazał 800 597 725 184 B oraz 65 605 937 wolnych inode przy pojemności
1 081 101 176 832 B. Nie sumowano tej pojemności z wolumenami.
Testy podmiany katalogu, rozbieżnych liczników i odmowy przed pobraniem
użyły danych syntetycznych. Brak pomiaru nośnika nadrzędnego pozostaje
ograniczeniem w WSL.

Odczyt TestLaba na hoście wskazał 800 669 483 008 B dostępnego
miejsca i brak deficytu. W osobnej próbie sprawdzono wskazanie tego
samego wolumenu pakietów przez klienta Node i launcher. Pięć testów
Node sprawdza m.in. odmowę przy zmianie magazynu, ochronę ciepłego
backendu i odroczenie uruchomienia frontendu. Lokalnie wykonano również
15 testów spisu i cyklu kontenerów pomocniczych. Zależny od skompilowanych
pakietów portalu test integracyjny jest częścią oddzielnej kontroli CI.
Próba nie kwalifikuje pracy całej stacji TestLab pod obciążeniem.

W końcowym przebiegu po połączeniu TestLaba z launcherem z 3876
testów przeszło 3870 i pominięto 6. Pięć lokalnych zestawów Node dało
łącznie 63 zaliczone testy. [Przebieg CI](https://github.com/MateuszZelent/fullmag/actions/runs/52722661591)
potwierdził kontrole storage na Windows i Ubuntu, portal oraz solver
TestLaba. W odrębnym zadaniu `python-contracts` atrapa uruchamiania
procesów w teście MicroLaba przechwyciła odczyt rejestru Git.
Odtworzono błąd oraz analogiczny problem przy odtwarzaniu frontendu.
Po ograniczeniu atrapy do procesu MicroLaba i jawnym wskazaniu profili
testowych przeszło lokalnie 11 i 18 testów z obu zestawów. Samo
uwierzytelnianie i reguły ochrony sesji pozostały bez zmian. Wyniki
poprzednich zadań CI nie określają stanu nowej wersji PR.

Regresja `test_fifty_retirements_keep_one_pinned_publisher_and_no_unaccounted_payload`
odtwarza 50 publikacji, podłączeń rollbacku, wycofań i ponownych GC na
prywatnym drzewie testowym. W każdym cyklu inna grupa trzyma klucz przy
wycofywaniu sąsiada. Między cyklami saldo zaalokowanych bloków plików
pozostaje stałe, liczba obcych dowiązań jest znana i chroniony plik zachowuje
inode oraz bajty. Zostają celowo liczone osobno puste inode blokad v1 i
dzienniki wycofywania w archiwum. Próba nie obejmuje tworzenia 50 grup Compose.

### Przydziały na Podmanie i obserwacja

Dla procesów używających tej wersji launchera obowiązuje wspólny budżet.
Właścicielem jest użytkownik rootless Podmana. Główny endpoint z konfiguracji
projektu przechowuje dziennik w `fullmag-shared-disk-budget-v1-*`. Klucz
identyfikuje użytkownika i system plików. Dwa różne graph root na tym samym
urządzeniu obciążają ten sam budżet. Pole `authorizes_writes=false` w wyniku
spisu nadal dotyczy samego odczytu. Zgody na konkretną operację udziela
[koordynator](../../scripts/podman_admission.py).

| Operacja | Rezerwacja przyrostu |
|---|---:|
| Pobranie przypiętego obrazu bazowego na zimno | 24 GiB |
| Budowa brakującego obrazu | 80 GiB |
| Przygotowanie backendu DEV z możliwością kompilacji | 56 GiB |
| Testy kodu i kwalifikacja magazynu | 32 GiB |
| Testy przeglądarkowe lub pomiar prywatnej kopii pakietu | 16 GiB |
| Odtworzenie frontendu lub kontrola kodu w uruchomionym frontendzie | 12 GiB |
| Operacja metadanych | 1 GiB |

Budżet chroni 32 GiB wolnego miejsca, z odrębną rezerwą odzyskiwania
2 GiB. Uwzględnia pojemność dysku nadrzędnego WSL, wolne inode i niespłacone
zobowiązania. Próby bez udowodnionej atrybucji zachowują pełną rezerwację.
Klient nie zalicza przewidywanego odzysku jako wolnego miejsca.
Przy dwóch seriach QA i trwającym buildzie zaobserwowano trzy przydziały
łącznie 154 618 822 656 B. Po testach pozostał jeden przydział obrazu
85 899 345 920 B. Obowiązuje kolejka FIFO. Blokada dziennika obejmuje
decyzję, a blokada rejestru startu i zamknięcia dotyczy tylko danego worktree.

Oszacowania określają dopuszczenie operacji. Nie narzucają limitu zapisów
procesom z innych wersji repozytorium i obcym kontenerom. Brak przypisanego
przyrostu oznacza możliwe nadmiarowe rezerwacje dla odtworzeń. Jednoczesne
puste starty mogą zająć po 56 GiB, mimo że tylko jeden backend publikuje.
Przy niepotwierdzonym zakończeniu producenta obowiązuje blokada. Wyjście
klienta z błędem nie zwraca przydziału buildu. Po utracie klienta pobierania
pierwsza rewizja dowodzi braku wysyłki, a druga wymaga zainstalowanego obrazu
z przypiętym digestem. Dla wcześniejszych pobrań bez nowego powiązania
wymagany jest odrębny przegląd. Zapis po odzyskaniu wymaga zgodności silnika,
grupy i wpisu. Utrata sygnału wystarcza do wycofania jedynie oczekującego
biletu z potwierdzonym zwolnieniem jego blokady.

**Obserwacja przez 14 dni rozpoczęta 30 grudnia 2026 o 19.09.46 UTC.**
Główny magazyn ma identyfikator `f88c4556dde8efd5846c0edfdb34cf6f1930b1460c833a5afb2cd4cb83420c97`.
Dzień 0 dał następujący wynik.

| Wielkość | Odczyt |
|---|---:|
| Logiczne bajty pakietów | 161 270 656 557 B |
| Unikalne bloki plików pakietów | 115 938 947 072 B |
| Katalogi | 1 159 168 B |
| Grupy z nieustalonym właścicielem lub stanem | 2 z 9 |
| Wolne miejsce przed odczytem, graph root | 755 696 345 088 B |
| Wolne miejsce na dysku nadrzędnym WSL | 1 504 374 591 488 B |

Skan bloków był stabilny. Próbka jest **częściowa** z powodu dwóch
nierozstrzygniętych grup. Seria z takim dniem nie otrzyma automatycznie
wyniku pełnego po 14 dniach. Różnica między sumą po ścieżkach i unikalnymi
blokami nie jest rozmiarem do usunięcia. To inny magazyn niż wskazany
historyczny wolumen 534,18 GB.

Pierwszą próbkę zapisał [czytnik](../../scripts/podman_storage_watch.py)
`2541a290214cbefeeef23d3003f544ef63f407f7`. Czytnik działa poza worktree,
z wybranego wolumenu `fullmag-shared-disk-watch-v1-*`. Użytkownik ma włączony
timer `fullmag-storage-watch-0f0f0660.timer` z 14 datami od 31 grudnia do
13 stycznia 2027, codziennie o 19.11.46 UTC. Ostatni pomiar jest planowany na
**13 stycznia o 20.11.46 CET**. Gdy WSL jest wyłączony, timer trwały może
nadrobić jedno wywołanie. Nie odtwarza brakujących pomiarów. Dni po oknie
nie zastępują dnia 14. Timer nie inicjuje czyszczenia ani wznowienia symulacji.

```sh
systemctl --user list-timers --all fullmag-storage-watch-0f0f0660.timer
python3 -B scripts/podman_storage_watch.py status \
  --store f88c4556dde8efd5846c0edfdb34cf6f1930b1460c833a5afb2cd4cb83420c97 \
  --run storage-p0-p4-20261230
```

### Odizolowana kwalifikacja magazynu

[Launcher prób](../../scripts/qualify_podman_storage.py) wymaga przypiętego,
odrębnego gniazda oraz osobnych katalogów danych silnika. Test wykorzystywał
rootless Podman 6.1.3, graph root i wolumeny oddzielone od magazynu głównego.
Oba magazyny leżą na tym samym ext4. Przepełnienie i brak inode odtworzono
na modelu pojemności. Test nie zapełnia rzeczywistego dysku. Wszystkie
syntetyczne kontenery i wolumeny miały identyfikator próby. Przed ich
wycofaniem sprawdzano dokładne ID, etykiety, mounty i konsumentów.

| Dane wejściowe | Identyfikator |
|---|---|
| Magazyn prób | `b584527496b0a993857c65ec183ac67d0039e6279b37f8dc852433219c24ee81` |
| Obraz bieżący próby | `sha256:ee72aed386e2f2f7a29c36f40305f20e0c40bff3fa12f4745561b83f3ed4ed7b` |
| Obraz poprzedni | `sha256:9890a96e48f0e9c2d4453b5c4c23eb2689df96bc2b11de6a9a13ec5303f4d892` |
| Seria T02–T16 z rozszerzonym pomiarem | `225b0fa3e08345d8` |
| Kod sond tej serii po zapisie do Git | `ce2913908b7399b3634a53be5c68d17f8c80e448` |
| Drzewo Git | `f703e6372cab9f9b0446a592e03d7c589e3cacf0` |
| Seria 50 cykli po poprawce GC | `8cfc21bcd46e4c7c` |

W tych dwóch seriach przeszło po 190 testów kontraktowych bez pominięć.
Po kolejnych poprawkach przeprowadzono trzy kolejne próby. Każda zakończyła
się kodem 0 bez pomijania testów. W tabeli podano commit lokalny odpowiadający
kodowi sondy. Odpowiedniki na GitHubie mają te same drzewa Git.

| Próba | Kod sondy | Testy | Zakres potwierdzenia |
|---|---|---:|---|
| `baff6d67090249c3` | `5393870f5fd77c2685e83e5f07fb7716ff2e0634` | 200 | T02–T16 z dodatkową odmową przy braku dowodu producenta |
| `f68afce1763342d4` | `5393870f5fd77c2685e83e5f07fb7716ff2e0634` | 200 | 50 cykli po zmianie blokady GC. Identyczny bilans jak poniżej |
| `84168b42a9804ab9` | `b4c5822b771d25c83333b7effd903dd9b80786fa` | 201 | T02–T16 z odczytem kontrolnym T13 i próbami 120 par |

W ostatniej próbie T13 pierwszy prywatny wolumen był źródłem pięciu
syntetycznych rekordów. Obejmowały blokady, ledger i potwierdzenia bieżącego
oraz zakończonego uruchomienia. Osobny proces odtworzył je ze wspólnego
wolumenu prób na drugim prywatnym wolumenie. Skrót spisu przypięty przed
odczytem wyniósł `a4acfe713bfed285a171823da597f73f6378ce28213d161f1ef336ce3793f3b7`.
Zmieniony skrót, brak rekordu i aktywna rezerwacja powodują odmowę.
Zakres obejmuje wyłącznie próbki. Właściwe zamknięcie zachowuje control
i ledger, a wynik odczytu ma `removal_authorized=false`.

[Próby w kontenerze](../../scripts/podman_storage_probes.py) korzystają
z modułów z podmontowanego checkoutu tylko do odczytu. W T12 ładowany jest
dodatkowo kod z każdego obrazu. Testy nie kompilują aplikacji w pomocniczych
kontenerach. Kontrolowane ładunki pozwalają przerwać konkretny krok publikacji.
Nie obejmują całego stosu usług i nauki.

| Cykl | Unikalne bloki chronionego pakietu | Nierozpoznane dane pakietów | Archiwum potwierdzeń | Inode plików i blokad |
|---:|---:|---:|---:|---:|
| 1 | 16 384 B | 0 B | 4 096 B | 4 |
| 10 | 16 384 B | 0 B | 40 960 B | 4 |
| 25 | 16 384 B | 0 B | 102 400 B | 14 |
| 50 | 16 384 B | 0 B | 204 800 B | 39 |

Wywołano 50 osobnych grup Compose z testowymi repozytoriami i worktree Git.
Zakres obejmował 15 odtworzeń, 15 nowych kluczy, 10 prób z danymi QA,
5 przerwanych i 5 mieszanych. Powtórne GC bez nowych danych nie zwolniło
dodatkowych wpisów. Zapis 4 KiB dowodu na cykl i pliki blokad pozostają
oddzielnym kosztem. Po wycofaniu testowej puli nie ma ciągłości tych
archiwów między seriami. To ogranicza wnioski o długookresowym koszcie dowodów.

**Pomiar czasu weryfikacji pakietu.** Kolejność wariantów A i B zmieniała
się co parę. W każdej próbie było 30 odczytów i taka sama przerwa 6 ms między
seriami pięciu żądań. Czas przerwy nie wchodził do pomiaru pojedynczego
wywołania. Skaner próbował co 10 ms, znacznie częściej niż zwykłe ponowienia
kontrolera. Wyniki zawierają również słabszy wariant uruchomiony w wątku.

| Próba | Wariant | Pary | Mediana ilorazów czasu B/A | Przedział 95% | Skany zakończone / odroczone | Pary ze skanem wewnątrz pomiaru |
|---|---|---:|---:|---:|---:|---:|
| `a88c33ea2d574174` | Wątek w tym samym procesie | 30 | 1,0957 | 1,0437–1,1327 | 44 / 334 | 21 |
| `ad70af85771f40c1` | Osobny proces, nice 19 | 30 | 1,0152 | 0,9616–1,0543 | 46 / 276 | 28 |
| `225b0fa3e08345d8` | Osobny proces, nice 19 | 120 | 1,0068 | 0,9676–1,0365 | 239 / 978 | 109 |
| `baff6d67090249c3` | Osobny proces, nice 19 | 120 | 1,0003 | 0,9857–1,0125 | 335 / 683 | 120 |
| `84168b42a9804ab9` | Osobny proces, nice 19 | 120 | 1,0027 | 0,9939–1,0139 | 347 / 652 | 120 |

W ostatniej próbie mediany czasów wyniosły 1,803 ms i 1,827 ms.
Wskaźnik liczono z ilorazu median w każdej parze. Przedział pochodzi
z 20 000 losowań par ze zwracaniem. Wariant z osobnym procesem używa
priorytetu workera DEV. Wynik nie wyznacza p95 API, czasu HMR ani szybkości Solve.

Odtworzenie wymaga już przygotowanego, odrębnego magazynu z dwoma obrazami.
Zmienne wskazują sprawdzone gniazdo, identyfikator magazynu i lokalne ID obrazów.

```sh
export FULLMAG_CONTAINER_ENGINE=podman FULLMAG_PODMAN_SOCKET="$QA_SOCKET"
python3 -B scripts/qualify_podman_storage.py --store "$QA_STORE" --image "$CURRENT" --old-image "$PREVIOUS"
python3 -B scripts/qualify_podman_storage.py --store "$QA_STORE" --image "$CURRENT" --old-image "$PREVIOUS" --cycles
```

### Przegląd poprawek 30 grudnia 2026

W WSL sprawdzono odczyt wolumenu Windows zawierającego plik `docker_data.vhdx`
z niestandardowej lokalizacji Docker Desktop. Kontroler porównuje identyfikatory
silnika z obu stron. Przed pierwszym pobraniem obrazu stosuje próg 32 GiB,
a przy ocenie dostępnego miejsca korzysta z mniejszej z wartości zmierzonych
w maszynie wirtualnej i na dysku Windows. Pomiar nie rezerwuje miejsca.

Testy na plikach i z atrapami obejmują zmianę zawartości po zapisie manifestu,
odrzucenie spisu przed usuwaniem, wznowienie przed wysłaniem żądania usunięcia
tagu oraz zachowanie blokady przy nieznanym wyniku. Sprawdzają też wybór
jednego silnika dla obu etapów budowania i montowania po odtworzeniu grupy.
Pomiar magazynów współdzielonych nie pozwala wnioskować o zawartości całego
wolumenu kontrolnego z widoku pojedynczej przestrzeni nazw.

Przegląd do `f8fda6997095db3b5d052c283bae1a1b62f98cda` wykrył podwójny
flock dla kontroli frontendu, lukę w bezpośrednim prepare oraz pominięte
przypadki rezerwacji i GC. Obecnie odczyty generacji są współdzielone,
a zamknięcie wymaga wyłączności. Kontrola frontendu rezerwuje 12 GiB
przed pierwszym exec. Nieznany wynik zachowuje przydział i blokadę.
Kolejna operacja może rozliczyć zweryfikowany wynik po awarii między
zwolnieniem blokady a zapisem w dzienniku przydziałów.

Przy wznowieniu GC porównuje także nieopublikowany plik `.pending` z oryginalnym
katalogiem i spisem. Uszkodzenie lub podmiana pozostawia dane. Podczas
zwykłego GC ponowne odczytanie całego pliku pod blokadą wyłączną jest wymagane
po zmianie ctime. Przy odtwarzaniu przerwanego wycofania weryfikacja SHA
pozostaje obowiązkowa. Na hoście wykonano 182 polecenia kontraktowe z atrapami,
łącznie 3930 testów w tym 6 pominiętych. Osobny test instalatora Make wykonał
się wewnątrz Podmana. Dodatkowy test odczytu archiwum przeszedł później.

### Uzupełnienie rezerwacji i testów 30 grudnia 2026

Klasyfikacja 83 faz obejmuje teraz odtwarzanie pakietu, promocję oraz
kopie namespace i sesji. Kopia sesji rezerwuje rozmiar trzech drzew
wejściowych z dodatkowym 1 GiB. Nowa, niesklasyfikowana faza otrzymuje
odmowę. Rezerwacja obejmuje też interpretowane testy w backendzie i
w pomocniku offline. Identyfikator uruchomienia i kod wyjścia muszą zgodzić
się z potwierdzeniem od gościa. Odłączenie klienta pozostawia rezerwację.
Weryfikacja montowań przeglądarkowego QA wymaga zgodności interfejsu
natywnego Podmana z widokiem zgodności. Odczyt zatrzymanej usługi tego
zadania potwierdził podkatalogi frontendu, control i pnpm.

W serii `370c4c7d99314925` przeszły 203 testy. Próba `79ee24449bec4bfe`
ujawniła pięć błędów inicjalizacji testów na Pythonie 3.10. Po zmianie na
`ExitStack` seria `ba87f63873b2408d` zakończyła się wynikiem 208 testów
bez błędów i pominięć, w tym 49 dla T09. Drzewo
`e0c896c81fd4b52a2642c4632c2220629340cd03` odpowiada tej próbie.
Lokalna bramka z atrapami została przerwana po pierwszej partii.
Potwierdzono osobno pozycje 1–50, 51–110 oraz 111–182. W sumie
3944 testy, 6 pominiętych, bez zgłoszonych błędów. Test instalatora Make
wykonano osobno w kontenerze. Po dodaniu zakresów P0–P4 wykonano
dodatkowo 94 testy wyboru zakresów i rejestru zapisów. Wyniki lokalne
i kontenerowe częściowo pokrywają te same przypadki.

### Przerwanie budowy obrazu i przywrócenie w drugim magazynie

W pierwszym magazynie 30 grudnia o 21:05:44 UTC proces sterujący
budową zakończył się kodem 143. Próba `9333b31f399443489d88baaf9b0bbfdb`
była w trakcie przygotowania Pythona. Obraz docelowy nie powstał.
Kontroler zachował blokadę i rezerwację 80 GiB. Tego testu nie wolno
zaliczać do udanych zimnych buildów.

Podman zarejestrował jedno zdarzenie końca budowania o czasie
`1798664752613954345` ns. Samo zdarzenie nie zawierało ID obrazu.
Dwie obserwacje wykazały brak klienta na sockecie, procesu, cgroup
i użytkowników jedynego zewnętrznego kontenera Buildah
`84b2e649b765e94fbfb14dfb8c86e362826ecac61b567a7f3200dbd4fa62345c`.
Po zwykłym odmontowaniu przez Podman pozostało tylko montowanie
właściciela blokady. Nie usunięto zawartości warstwy.

Sprawdzono numer próby, polecenie i pełny identyfikator oryginalnego
kontrolera, jego PID, czas startu, wolumen, dokładny skład Compose,
log o wielkości 938 949 B oraz brak poprzedniego wyniku i obrazu.
Wczesna wersja rezerwacji z tej próby używała generacji `v1`.
Potwierdzono jej niezmienny token, rewizję 2, rozmiar i skrót
właściciela wyprowadzony z ID magazynu i kontrolera. To jednostkowa
procedura dla przypiętej próby w wyłącznym magazynie. Nie dodano
ogólnej zgody na zwalnianie dawnych rezerwacji.

| Dowód | SHA-256 |
|---|---|
| Oryginał zachowany jako `unknown-receipt.json` | `eb333d215e62459949379ffbcaef7423484ed7604d2674723213da3f80bd2256` |
| Zamknięty log | `3d87ae3058cfe71549d3602866b54c0825efe34ebb6f6c115b4b15d359bd1724` |
| Powtórnie zweryfikowany plan | `9f2095af72e71971a572b474117fb6c4e34ea2151831bb5e09ac56e39d3e2b8d` |
| Końcowy wynik `failed-confirmed`, kwalifikacja `NOT VERIFIED` | `1920338f03615481a46ae1acfed98e6cf2d748e9093cfc9ffb19402ce3d5aa73` |

Publikacja warunkowa zachowała oryginał. Kontroler sam zakończył
operację po zaobserwowaniu pliku końcowego. Powtórny odczyt potwierdził
zgodność zapisów, brak kontrolera i brak aktywnej blokady. Po rozliczeniu
pozostało 0 B przydziałów. Nie przypisano kompilatorowi nieznanego kodu
wyjścia. Nie uruchomiono ponownie przerwanej operacji.

Drugi rootless Podman korzysta z osobnego graph root,
sieci i socketu. ID magazynu to
`865c66c29985d1f4ad509a000f676809e1de64563db0ccd473277c3fa1d1518d`.
Ta sama partycja ext4 i dysk nadrzędny oznaczają jeden wspólny budżet.
Przydział 64 GiB na odtworzenie obrazu rozliczono po potwierdzeniu
zakończenia obu końców strumienia i porównaniu pełnego ID.

- Przez strumień przeniesiono obraz grupy o wielkości 15 707 766 420 B,
  `sha256:49d61f46b7709d3e7e20c524ff99f4feee76edbecc5c3527f73a9d5edfb9c2ed`. Tag jest przypisany
  do tej samej grupy i tych samych wejść.
- W pustym wolumenie przywrócono sześć dokumentów próby
  `429e3e4627834a6bb0803dae6cd9220b` z głównego magazynu. Weryfikacja
  i odczyt zwrotny odbyły się w ramach próby
  `5dd1ba584e3f41fd9d056e5dbb21ab9f`. Oryginalny wynik ma SHA-256
  `dbbf40142e2f15a8f707305184a578a4dc43e8ddce30b364c63641f82ffb4890`.
  Zakres kopii obejmował konfigurację, potwierdzenia obrazu i manifest
  zależności. Nie obejmował sesji użytkowników ani całego wolumenu.
- Zarządzane próby `f91b1a67ff4343ab9f31b071ddd02393` oraz
  `130e164177e94e54bf0dbf0e9cb8697b` ponownie sprawdziły zależności
  i zwróciły `cache_hit=true`. Dla próby mieszanej przywrócono również
  obraz `sha256:9890a96e48f0e9c2d4453b5c4c23eb2689df96bc2b11de6a9a13ec5303f4d892`.
- Przy starcie DEV odczyt wspólnego dziennika pokazał 60 129 542 144 B
  zobowiązań. Z 730 467 295 232 B wolnej przestrzeni fizycznej kolejne
  operacje widziały 670 337 753 088 B przed odjęciem rezerwy systemowej.
  W czasie równoległego uruchomienia testu i DEV obserwowano 88 GiB.
- W magazynie A test `ace5df97423d4a7f` zakończył się wynikiem 212/212.
  Dla zatrzymanego backendu i frontendu z próby
  `0e4295d8f9b94bcfa0333c6f5229ebed` potwierdzono wszystkie 11
  montowań wolumenów. Próbny kontroler w magazynie B potwierdził
  efektywny podkatalog `private/ledger` w libpod pomimo braku pola
  w widoku zgodności. Kontroler `bc502ae62cab` zakończył się kodem 0
  bez publikowania danych odzyskiwania.

### Pomiary w trakcie budowy aplikacji w magazynie B

W próbie `7e74a35bd13447c1988ee91a39e59aa9` portem frontendu był 3374.
Backend korzystał z obrazu `sha256:89090565af174cbf4372f057206abad8a2cffdd5181c346f556be7595f9ad809`,
architektury `89-real` i dostępu GPU w trybie `required`. Kompilacja rozpoczęła
się z rewizją `0870fbf604d2eac78cb880205efa99f7e6630bad`. Późniejsze
poprawki dotyczące uruchamiania na hoście sprawdzano niezależnie.
Wynik kompilacji musi zachować rzeczywistą wersję źródeł. Tych samych
wyników nie należy automatycznie przypisywać innym rewizjom.

| Usługa | ID kontenera | Uruchomienie UTC |
|---|---|---|
| Backend | `a9ade97a76fc7ffb53555ce9aad448ed9cac32db2fc9e52a2577c8622431d827` | 21:23:31.504767394 |
| Frontend | `4bebbae1a0f6d3e774a174c36740cde157a33a5edfb5b64a7ea37eb3a0456c8b` | 21:23:31.664881659 |

Kontrola deklaracji Compose dla nowego startu potwierdziła `userns_mode=host`
oraz `65532:65532`. Działające usługi powstały przed dodaniem jawnej
deklaracji. Ich mapy UID odczytane w WSL prowadziły do tego samego
użytkownika hosta 165531. Dostęp sprawdzano w wybranym podkatalogu,
z zachowaniem efektywnych uprawnień użytkowników sąsiedniego pliku.

Podczas zimnej kompilacji `fullmag-api` limit grupy wyniósł 8 CPU oraz
10 GiB RAM. Swap WSL był pełny. Między 21:38:17 a 21:39:00 UTC
licznik odczytów `rustc` wzrósł z 266 992 726 016 do 312 075 628 544 B.
W tym czasie licznik zapisu nie zmienił się i wynosił 1 044 205 568 B.
Tych odczytów nie wolno dodawać do trwałej alokacji. Szczyt pamięci
wyniósł 10 737 418 240 B. Do chwili pomiaru licznik `oom_kill` wynosił 0.

W podglądzie `increase-resources` potwierdzono poprawną obsługę stanu
`starting-services`, wersji 3 rezerwacji i PID kontrolera. Plan dla
dotychczasowego budżetu zwrócił `planned`. Plan zwiększenia do 12 GiB
został odrzucony, ponieważ nie pozostawiłby 16 GiB dostępnego RAM.
Sprawdzono brak zmian limitów w operacji podglądu.

**T15 w czasie kompilacji.** Próba `265dc8929c3d492f` na Next.js 16.4.6
z webpackiem objęła 30 par z przemienną kolejnością wariantów. Test
łączył się z `/_next/hmr`, zmieniał wyłącznie swój plik i po każdym
zdarzeniu sprawdzał w HTTP nowy znacznik strony. Oddzielny proces
z priorytetem nice 19 w sąsiedniej grupie wykonywał ograniczony podgląd
GC trzech wpisów syntetycznych z odstępem 10 ms w aktywnym wariancie.
Potwierdzono 1700 skanów, 60 nowych odpowiedzi, zachowanie ID i czasu
startu obu usług oraz usunięcie próbnej trasy. Przedziały 95% wyznaczono
z 4000 losowań całych par ze zwracaniem i ziarnem 1031.

| Miara | Mediana bez pracy GC [ms] | Mediana z GC [ms] | Stosunek | Przedział 95% |
|---|---:|---:|---:|---:|
| Pierwsze zdarzenie końca przeładowania | 582,29 | 626,37 | 1,0757 | 0,9023–1,2019 |
| Potwierdzona nowa treść po przeładowaniu | 919,13 | 939,82 | 1,0225 | 0,8765–1,1145 |

Zdarzenia `built` i `serverComponentChanges` mają różną semantykę,
dlatego ważniejszy jest odczyt treści. Przedział dla tego odczytu
obejmuje wartości powyżej granicy 1,05. Ten pomiar nie zamyka bramki
wydajności, nie obejmuje WebGL i nie stanowi pomiaru solvera.

### Powtórzenie T02–T16 w magazynie B

W przebiegu `ae0dfa25b16443f5` użyto kodu
`d500291c95e038120d1c143bdf3b133b7f14c566` i dwóch obrazów.
Nowy miał ID `sha256:89090565af174cbf4372f057206abad8a2cffdd5181c346f556be7595f9ad809`,
poprzedni `sha256:9890a96e48f0e9c2d4453b5c4c23eb2689df96bc2b11de6a9a13ec5303f4d892`.
Oba czytniki zwróciły `verified-restore` na tym samym pakiecie. W próbie
`78ae2f7d553b411d` na tych obrazach porównano wersje i SHA-256 plików
rustc, cargo, gcc, g++, nvcc, cmake, ld oraz bibliotek LLVM i rustc_driver.
Wszystkie były identyczne. Wersja Rust to `1.103.0-nightly` z commita
`087137af9877bea8fb2762d1d50d3930e220acb5`, LLVM 23.1.8.
Sama zgodność tych plików nie wystarcza do ponownego użycia pakietu.

- 214 testów kontraktów zakończyło się pomyślnie, bez pominięć.
  T02 na portach 36151, 46269 i 34661 dał jednego producenta,
  dwa odtworzenia i ten sam inode 2356067. W T03 trzy niezależne
  publikacje miały wspólny przedział 397,44 ms.
- Przy równoległym QA w T10 GC wycofał dwa wpisy. Sąsiad zachował
  identyfikator i czas startu 21:59:13.174839593 UTC. W T07 wykryto dwa
  działające kontenery i jeden zatrzymany. W T16 trzy grupy przetrwały
  dwa cykle usunięcia i przywrócenia testowego aliasu obrazu.
- W T13 odtworzono pięć rekordów o skrócie
  `10f522597fb63854b7ed28e9181737ebb7ddbd6f202a0a3496a16780ec461094`.
  Odczyt syntetycznego Zarr dał ten sam SHA-256 jak w A.
  Zgoda na usuwanie pozostaje wyłączona.
- W T14 `c2ee10ece70846e1` po każdym z 50 cykli odnotowano
  16 384 B przypiętych danych i 0 B niesklasyfikowanych pakietów.
  W cyklach 10, 25 i 50 archiwum zajęło odpowiednio 40, 100 i 200 KiB,
  a liczba inode blokad i plików wyniosła 4, 14 i 39.
  Wcześniejszy przebieg `58a9133c5b20492f` miał błąd T09. Atrapa
  konfiguracji sięgała do niezamontowanego katalogu Git gospodarza.
  Naprawiono dane testowe i powtórzono serię.
- W T15 dla 120 par mediana ilorazów czasu weryfikacji pakietu
  wyniosła 1,0045 z przedziałem 95% od 0,9971 do 1,0089.
  418 skanów zakończyło się, 532 odłożono. To pomiar lokalnego
  czytnika plików. Nie obejmuje API ani kroków solvera.

W rozszerzonym zestawie 34 modułów błędy ujawniły założenia o prawach
roota, dostępie do Git oraz rozłączności UID operatora i UID 65532.
Po zmianie danych testowych próba `c29461211d8d4e3a` przeszła jako
UID 65532 w 110,18 s. Z 556 testów 555 przeszło, jeden wymagał zmiany
UID. Próbę inicjalizacji oraz zmianę UID potwierdzono oddzielnie
w `675d6a76a7104376` w przestrzeni użytkownika rootless Podmana,
bez sieci i z osobnym wolumenem, bez podniesienia praw usług aplikacji.
Zestaw na WSL obejmujący ACL i tożsamość silnika dał 48/48.

### OOM i odzyskanie rezerwacji w B

Próba `7e74a35bd13447c1988ee91a39e59aa9` zakończyła się błędem.
O 22:02:56 UTC odczyty rustc osiągnęły 1 707 470 286 848 B przy
niezmienionym liczniku zapisu. Cgroup dysponowała 10 GiB i niemal
w całości wypełniała ją pamięć anonimowa. 30 grudnia o 22:05:19 UTC
Podman zarejestrował `OOMKilled=true`, rustc zakończył się sygnałem 9,
Cargo kodem 101, Make i backend kodem 2. Czas Make wyniósł 2477,221 s.
To realna awaria przy presji innych grup. Nie można traktować tej próby
jako poprawnego startu. Nie zmieniano limitu w czasie jej działania.

Pierwotny zapis miał stan `outcome-unknown-resources-retained`.
Wykonano jednostkowe rozliczenie izolowanego eksperymentu, korzystając
z transakcji `active_helper_transaction_script` i natywnego potwierdzenia
oryginalnego kontrolera. Powtórzono sprawdzenie pełnego ID, polecenia,
czasu startu, obrazu, mountów, obu usług, treści logu i stanu hosta.
Poza certyfikatem, znacznikiem właściciela i plikiem kontrolnym
katalog sesji nie zawierał plików. Nie wykryto handoff, API ani Solve.
Zachowano oryginał. Po ponownym sprawdzeniu planu pod blokadą zapisano
`failed-confirmed`. Po wyjściu oryginalnego helpera oraz porównaniu
terminala z bieżącym i historycznym wpisem próby rozliczono wyłącznie
56 GiB z rewizji 3. Suma otwartych zobowiązań spadła wtedy do zera.
Odzyskanie nastąpiło w wydzielonym magazynie. Odtworzenie po utracie
klienta nadal wymaga ustalenia wyniku i tożsamości producenta.

| Dowód | SHA-256 |
|---|---|
| Oryginał | `9af391ca4ca3a90b4c3bbe5aac7139649441cb98dac6d73e5a9c4fe7d5779ad0` |
| Plan | `21cb8df33add32945fcfb2c2e8a2f30eb9e862ded6d759e46bae99b51dd34ead` |
| Log błędu | `111afc24124b23d5e8821f5532bcfb750bb1786f6dbb5f2034431eb02e07bc6e` |
| Terminal błędu | `a3d6c8faa11db7d61db4c4f6a10114e253df111f8ff1f2f9f2c4706aa6eade7f` |

W kolejnym starcie użyto `docker-dev-recreate-volume` z nowym stanem.
Zachowano stary katalog sesji i wolumeny. Odtworzenie
`37a004dc29af4737b46d7a4a0f061cd5` poprzedziło próbę
`c394c31d10a44390bf185f6718d55c4c` z kodem
`63255ed0736f2a2c957b0a51e6eda977b8c23737`. W środowisku tej jednej
próby ustawiono 2 CPU i dotychczasowe 10 GiB. Budżet frontendu to 3 CPU
i 8 GiB. Zachowano wymaganie GPU i port 3374. Oba obrazy odczytano z cache.
Wyniki należy porównywać przy zgodnym budżecie CPU.

| Dowód | Wartość |
|---|---|
| Compose SHA-256 | `cbd1a58c7d18c72fcefb5992d3542c6a5a816a794eca48a4c052db069723dbd7` |
| Backend od 22:12:40.218494833 UTC | `bdb97e365da865d5e35951adcbec1391c2192da43671c75a23c553ecda799d2c` |
| Frontend od 22:12:40.392329254 UTC | `9aae3385349cee0da51bfe6281614bc9c744ed8b387863accb3891bc702e5cad` |

Po awarii dodano w `d4bdd907bb8ddbe4c85c7b00470544541daa687c`
obsługę przyszłych błędów Make w uruchomieniach GUI Podmana. Wymaga
ona działającego oryginalnego kontrolera, rezerwacji i rozpoznanej
końcówki logu przed handoff. Pod blokadą zasobów trzeba potwierdzić
wyjście procesu, brak restartu i gotowość frontendu po instalacji.
Po sprawdzeniu obu inkarnacji kontroler może zapisać błąd. Samo
zakończenie klienta, zmiana inkarnacji lub nieudany healthcheck
nie wystarczą do zwolnienia rezerwacji. Nie dodano automatycznego
ponowienia kompilacji ani zmiany globalnych limitów.

Na hoście przeszło 211 testów. W próbie `379c9fe72e874a12`
Python 3.10 odrzucił czas z dziewięcioma cyframi ułamkowymi.
W `2bb5a070c9f643a0` sprawdzono przyczynę na rzeczywistym obrazie.
Po użyciu istniejącego parsera czasu Podmana próba `d546e92b9af24516`
dała 221/221, w tym 62 testy T09. Przegląd statyczny nie wykazał
blokerów. Doświadczenie z OOM poprzedzało poprawkę. Po zmianie
nie wymuszano kolejnego wyczerpania pamięci na hoście.

### Podman B po drugim OOM i testach przerwań

W próbie `c394c31d10a44390bf185f6718d55c4c` dwa zadania Cargo przy 10 GiB
również nie wystarczyły. Backend wystartował o 22:12:40 UTC. Podman
potwierdził `OOMKilled=true`, SIGKILL w `fullmag-api`, kod Cargo 101,
Make 2 i PID 0 o 22:36:53 UTC. Czas Make wyniósł 1 440 278 ms.
Pierwotny kontroler wystartował przed zmianą `d4bdd907b`. Nie potwierdzono
działania automatycznej obsługi awarii na podstawie tej próby.

| Dowód rozliczenia wyłącznie w B | SHA-256 |
|---|---|
| Pierwotny zapis z wynikiem nieznanym | `d21eed61b1d4c6b4c69fa31ce7a1022490f24db9de8a3ac3dab0a9b7f5ec6188` |
| Poprzedni terminal zachowany w historii | `a3d6c8faa11db7d61db4c4f6a10114e253df111f8ff1f2f9f2c4706aa6eade7f` |
| Plan po potwierdzeniu stanu obu usług i właściciela | `aa23b1e9c73dd263c534032339b89fd4ab616726285d098b0901bfe8a4f783b8` |
| Terminal błędu po ponowieniu kontroli pod blokadą | `7ec9214ec56dedcae2d3214962318beb99eb27c1ece2ff3e77f82e94a23ce277` |
| Odtworzenie `3307c80698864026bc86006b79de076d` | `e841d3cb79e8b111f5ed7ecdaf5bd0bae0409ac38e4acd3179b939c06b8ee861` |

Po zwolnieniu właściciela rezerwacja 56 GiB wróciła do puli.
Liczba oczekujących i aktywnych zobowiązań tej próby spadła do zera.
Podgląd zmiany RAM ujawnił, że po odtworzeniu ledgeru pomocnik startuje
z `image-dev`. Narzędzie oczekiwało obrazu bazowego CUDA. Poprawka
weryfikuje zapis archiwum, zgodność terminali obu obrazów z aktywnym
projektem oraz obraz nadrzędny. Podgląd w kolejnej próbie poprawnie
rozpoznał inkarnację i wyliczył 17 GiB. Nie zastosowano tej zmiany.

Po odtworzeniu start zatrzymał się na kontenerze próbnym
`068451f55290`. Przyczyną była odziedziczona z obrazu etykieta
`org.fullmag.compose.project`. Po korekcie próbnik ma własną nazwę
w obu etykietach Compose. Odtworzenie było już potwierdzone. Po wykazaniu
braku pozostałych kontenerów i aktywnej operacji wykonano zwykły start
przez `just docker-dev` bez ponawiania usuwania. Wymagano GPU,
`89-real`, portu 3374, 4 CPU i 16 GiB dla backendu wyłącznie w tej próbie.

| Dowód dla drzewa `3a8612789040265bad50cec3ebe380aaa8bd938d` | Wartość |
|---|---|
| Commit lokalny | `eb20ee4f5e37f23caf1776e1a2653b88aba42950` |
| Próba | `707b6d487b434467b60814452bb10251` |
| SHA-256 Compose | `88bca2ba0fce9113623c696eb9710e70df131689530c2d3fdc18978d81630e66` |
| Obraz nowy | `sha256:b45b0fb1cabb2f5c184460d7d64d4b3146bdbf8d21bc3da3a5561c8a20e537db` |
| Obraz poprzedniego czytnika | `sha256:9890a96e48f0e9c2d4453b5c4c23eb2689df96bc2b11de6a9a13ec5303f4d892` |
| Backend od 22:52:42.653262293 UTC | `def641cfd23ef7ff1753161e6ebc468a4faa1f2fd7cc6e4c1648981adba11f71` |
| Frontend od 22:52:42.894884402 UTC | `bcf8275e50e18909ecbe4a79ef431074acd72c0d52d420954137980249bbaa99` |

#### T08 · granice publikacji i retencji

Recepta do powtórzenia na własnych wolumenach kwalifikacyjnych po potwierdzeniu
oddzielnego endpointu. Parametry oznaczają odciski tego magazynu i obrazów
odczytane przed próbą. Polecenie nie tworzy obrazów aplikacji.

```bash
python3 -B scripts/qualify_podman_storage.py --store "$STORE" --image "$IMAGE" --fault-matrix
```

Wynik `94093ccfcd3446c9` uzyskano z plików checkoutu zamontowanych
tylko do odczytu. Każdy punkt oznacza odrębny proces potomny i nowy
zestaw danych. Rodzic wymaga kodu 73 po dokładnie oznaczonej operacji,
potem powtarza odzyskiwanie i sprawdza skutki. Python 3.10 zachowuje
część wywołań wewnątrz `pathlib`, więc przechwytywanie samego `os`
zaniżało liczbę punktów. Przerwania procesu nie symulują utraty zasilania.

| Ścieżka | Zaliczone punkty | Sprawdzenie |
|---|---:|---|
| Zamykanie katalogu pakietów | 16 | Zachowany dowód i inode drugiej grupy |
| Publikacja producenta | 19 | Dwa pliki, ponowienie z tej samej generacji, brak blokady GC |
| Rotacja z pełną kontrolą startową | 36 | Zweryfikowany bieżący pakiet i bezpośredni rollback |
| GC wpisu | 17 | Zachowana prywatna kopia i pusty staging |
| Retencja kopii | 250 | Zachowane D i C |
| Razem | 338 | Brak odchyleń w pojedynczych przerwaniach |

Przed naprawą proces ginący po pierwszym dowiązaniu pozostawiał
nierozpoznany katalog, a GC blokował wszystkie klucze. Obecna nazwa
wiąże operację z kluczem, treścią manifestu i tożsamością plików.
Manifest jest zapisywany przez `O_TMPFILE` i udostępniany przez
dowiązanie po synchronizacji. Wymaga to obsługi tej operacji w wolumenie
Linux. Obcy kandydat nie może dokończyć publikacji, a dodatkowy plik
nie zostanie usunięty podczas obsługi błędu. Analogicznie zamknięcie
grupy nie nadpisuje rekordu wycofania. Pliki tymczasowe dziennika
rotacji podlegają kontroli właściciela, treści i zgodności z obiema
generacjami. Zmiana numeru inode, dodatkowy plik, duplikat albo symlink
blokują odzyskiwanie.

Dodatkowa próba `6e87f75f92314db3` wykazała błąd przy kolejnym
przerwaniu już w trakcie odzyskiwania. Rekurencyjne usuwanie
kandydata przed zamknięciem dziennika uniemożliwiało kontynuację
w 39 z 41 przypadków. W wariancie ze zwrotem kompletnego kandydata
do standardowego odzyskiwania, sprawdzonym w pamięci w
`ecbba309e66f4d89`, zaliczono 4, 8 i 15 punktów odpowiednio przed
pierwszym przeniesieniem, po przeniesieniu części starej generacji
i po przeniesieniu części nowej generacji.

#### Dodatkowe kontrole wielogrupowe

- W `09d9f55e0ac4467b` trzy grupy z portami 34985, 40697 i 39661
  uzyskały jednego producenta i dwa trafienia. Trzy odrębne publikacje
  nakładały się przez 354,7 ms. Przeszło 227 testów kontraktów.
  W 120 parach pomiarów weryfikacji plików mediana stosunku czasu
  z podglądem do czasu bez niego wyniosła 1,0160. Przedział 95%
  wyniósł 0,9997–1,0292. Próbę przeprowadzono w trakcie kompilacji.
- W T07 `3374c68c6d5a4ca8` zmiana endpointu B na A w procesie
  przerwała odczyt przed zmianą danych. W `67afaef8a4314f5d`
  sprawdzono ID z inspekcji rzeczywistych próbników. Kontrola odrzuciła
  niepotwierdzonego pomocnika, dwóch zatrzymanych konsumentów oraz
  niewłaściwy pin wolumenu. Poprawne piny zostały przyjęte.
- W T09 `6846c4f3a3614092` kontroler odmówił przywrócenia praw zapisu
  bez czynnego właściciela. W `0e247ac84a6b4334` trzy grupy korzystały
  z tego samego dziennika na osobnym wolumenie. Przy symulowanej
  pojemności 100 GiB wyjście producenta zachowało rezerwację 55 GiB.
  Żądanie 30 GiB czekało, a żądanie 1 GiB nie wyprzedziło go.
  Po potwierdzeniu wyjścia procesu i rozliczeniu obu oczekujących
  pozostało 0 B, 0 aktywnych i 0 oczekujących. Nie zapełniano hosta.
- W T12 `e9909f58333a4e6c` stary i nowy obraz korzystały wyłącznie
  ze swoich czytników w `/opt/fullmag`. Oba opublikowały po pakiecie,
  odczytały pakiet drugiej wersji i wykonały własny GC. Sprawdzono
  ponowny odczyt po wycofaniu wpisów z głównego indeksu. Zachowano
  źródłowe manifesty, bajty, mtime, tryby oraz numery inode 2348536
  i 2348304. Identyfikatory są lokalne dla tej próby.
- W T14 `c179576c65bf4b36` powtórzono 50 cykli przy równoległym
  wykonaniu 227 testów. W ostatnim pomiarze archiwum zawierało
  204 800 B, przypięte pliki 16 384 B, a dane niewyjaśnione 0 B.
  Podczas tej serii działała jedna rzeczywista kompilacja.
- Lokalna bramka cyklu życia w trzech partiach po 63, 60 i 59 poleceń
  zgłosiła odpowiednio 1475, 1251 i 1244 testy, łącznie 3970
  z 6 pominięciami. Sprawdzenie z atrapą Make wykonano oddzielnie
  w kontenerze. W `434b9da80df44487` przeszło 177 testów z UID 65532.

W T11 dla istniejącego katalogu `05a6446a7ab2142769c44a483fad74891f3db81886fe82a74bcef19fafbc0650`
kontroler wykazał `namespace-present`. Dla nieistniejącego checkoutu
`qualification-missing-0f0f0660` uzyskano `absent` bez zgody na kasowanie.
Pierwsze okno pomiarowe objęło zakończenie próby QA. Po jej zakończeniu
powtórzono kontrolę. Wykaz wolumenów przed i po był identyczny. Nie powstał
dodatkowy wolumen kontrolny.

W T04 odczytano rzeczywisty indeks Git z osobnego katalogu próbnego.
Użyto czytnika z bieżącego obrazu. Hash plików porównano z zapisem
w manifeście po edycji UI, dokumentacji i kodu Rust, po zmianach indeksu,
po commicie oraz przy zmianie zadeklarowanego celu CUDA i obrazu toolchaina.
Projekt testowy miał tylko trzy pliki. Parametry CUDA i obrazu były wejściami
do obliczenia klucza. Test nie kompilował kodu na inne architektury.


#### Start i aktywacja w magazynie B

| Pole | Wynik |
|---|---|
| Próba | `707b6d487b434467b60814452bb10251` |
| Commit z terminala | `eb20ee4f5e37f23caf1776e1a2653b88aba42950` |
| Konfiguracja | `88bca2ba0fce9113623c696eb9710e70df131689530c2d3fdc18978d81630e66` |
| Obraz | `sha256:b45b0fb1cabb2f5c184460d7d64d4b3146bdbf8d21bc3da3a5561c8a20e537db` |
| Backend | `def641cfd23ef7ff1753161e6ebc468a4faa1f2fd7cc6e4c1648981adba11f71` |
| Frontend | `bcf8275e50e18909ecbe4a79ef431074acd72c0d52d420954137980249bbaa99` |
| Koniec startu | 30 grudnia 2026, 23:18 UTC, po 28 min 3 s. Usługi zdrowe, wynik zweryfikowany, kod 0 |
| Szczyt RAM grupy | 16 948 498 432 B, około 15,78 GiB. Bez OOM |
| Próba kontrolna API | 50 odpowiedzi HTTP 200 przez frontend, p50 2,40 ms, p95 3,61 ms |

Dwa wcześniejsze OOM przy 10 GiB i ten wynik dotyczą tego checkoutu oraz
jednej konfiguracji hosta. Brakuje marginesu do uznania 16 GiB za uniwersalny
budżet dla wielu jednoczesnych kompilacji.

Pierwsza aktywacja zwróciła `group_admission_failed` przed wysłaniem Solve.
Interfejs zgodności pomijał `SubPath` dla `/opt/fullmag/runtime-control`.
Aktywacja i uruchomienie skryptu używają teraz przypiętego silnika
i tego samego porównania natywnego i zgodnego API co restart.
Testy obejmują odmowę przy ścieżce wychodzącej poza wolumen.
Skrypty testowe utworzono w osobnym podkatalogu bieżącego worktree,
z prawem zapisu wyłącznie do tego katalogu. Konfiguracji gospodarza nie zmieniono.
Późniejsze poprawki skryptów hosta oraz testowanego z checkoutu kodu rotacji
nie zmieniają identyfikatora wcześniej zbudowanego obrazu.

W rewizji 250 globalny dziennik wskazał trzy równoległe próby weryfikacji,
łącznie 103 079 215 104 B zobowiązań. Odczyt wolnego miejsca systemu plików
wynosił 718 283 264 000 B, a dodatkowy odczyt nadrzędnego dysku WSL
1 453 752 713 216 B. Wartości z obu poziomów nie sumują się.

#### Rozszerzenie macierzy w B

Próba `7b1b30396e6c4fc1` zaliczyła wszystkie 365 punktów przerwania.
Było to 16 dla zamknięcia katalogu, 17 dla wycofania wpisu, 19 dla
publikacji, 250 dla retencji, 36 dla rotacji i 27 dla ponownego
przerwania odzyskiwania. Sprawdzono rzeczywiste pliki, procesy i blokady
na wydzielonym wolumenie. Granica tych testów nie obejmuje wszystkich
kroków Git, Compose i właściciela aplikacji. Nie badano zaniku zasilania.

W przebiegu `59a3cf1965524459` przeszło 228 testów kontraktów bez pominięć.
Trzy porty 41547, 40029 i 38335 używały jednego producenta przy wspólnym
kluczu. Przy trzech różnych kluczach jednoczesna część publikacji trwała
408,1 ms. W T05 po kolejnym starcie kompletne E przeszło przez kontrolę
dowodu Make, manifestu i archiwizację nieaktualnego kandydata.
Nadal działały D i jego bezpośrednia kopia C. Poprzedni przebieg
`6828bd7056dd4fb7` przerwał się na historycznej asercji natychmiastowego
usunięcia E. Test rozszerzono o rozliczenie E do końca.
W `58625e739fc94667` na UID 65532 przeszło 177 testów pakietu i publikacji.
Osobna próba `6df7ada31c544886` potwierdziła 13 testów ścieżki DEV
w obrazie z biblioteką kompatybilności CUDA. Test hostowej identyfikacji
Git wymaga hosta z podłączonym wspólnym katalogiem Git. W oddzielnym
kontenerze w `ff9253e495694067` odrzucono brak tego katalogu.
Zestaw na hoście dla silnika, domyślnych ustawień i skryptów przeszedł
121 testów.

W T09 kolejność liczby przydziałów, liczby oczekujących i zarezerwowanych
GiB wyniosła `1/0/55 → 1/1/55 → 1/2/55 → 0/2/0 → 0/1/0 → 0/0/0`.
Trzy grupy na oddzielnym magazynie wykonywały kroki w kontrolowanej
kolejności. Śmierć procesu była rzeczywista, pojemność podstawiona.

W T12 przypięto czytniki o skrótach
`2d9271cd739ddf1963db7521faab1b1998bb8612207a5e748baf541f2456e55c`
i `a075c6f78997b40a301c0a5242a406f5963342e70d78ee2bc00f3fda91e7a276`.
Kod wymaga dwóch różnych obrazów i wersji modułu. Przy wycofaniu dwóch
wpisów z indeksu oryginalne odwołania zachowały bajty i inode.
Nie uruchamiano migracji starszych wolumenów użytkownika.

#### Pomiary frontendu podczas pracy solvera

W próbach `fd1c6dea70f54831` i `bdcfbda1b03244c3` zarejestrowano 90
par w zmiennej kolejności, 180 zmian tymczasowej trasy i 1800 żądań
zdrowia API. Potwierdzono zdarzenia HMR przez WebSocket, nową treść HTTP
i niezmienność obu kontenerów. W sąsiedniej grupie wykonano 6338
ograniczonych skanów testowego magazynu w trybie podglądu przy obniżonym
priorytecie. Dane poniżej obejmują pierwsze 30 par oraz rozszerzenie o 60.
Przedziały utworzono przez 4000 losowań ze zwracaniem całych par, ziarno 1031.

| Metryka | Bez skanu [ms] | Ze skanem [ms] | Iloraz | Przedział 95% |
|---|---:|---:|---:|---:|
| Mediana do zdarzenia HMR | 931,44 | 977,48 | 1,0494 | 0,9932–1,0952 |
| Mediana do nowej treści HTTP | 1306,96 | 1294,15 | 0,9902 | 0,9546–1,0380 |
| p50 API | 2,6700 | 2,7184 | 1,0181 | 0,9725–1,0581 |
| p95 API | 4,4946 | 4,5314 | 1,0082 | 0,9356–1,1061 |

Górne granice HMR i p95 API przekraczają próg 1,05. Nie uzyskano podstaw
do włączenia automatycznego GC w konfiguracji użytkownika. Nie potwierdzono
też regresji z dolną granicą powyżej jedności.

#### Powtórzenie po integracji i rzeczywisty Solve

Po włączeniu zmian z równoległej gałęzi zachowano ochronę pustej kopii
przez `rmdir`. Pojawienie się nowego pliku między spisem i usunięciem
przerywa operację. Nie wprowadzono alternatywnej ścieżki kasowania plików
kandydata dopuszczającej nowe wpisy o opcjonalnych nazwach.

Dla drzewa `052fff55a94fae0fedb81de62f79fde827278e36` powtórzono
T08 w `03d6fb62f81f41bd`. Przeszło 365 z 365 punktów. Przebieg
`3f270bec813b46a2` zaliczył 229 testów bez pominięć wraz z ponownym
sprawdzeniem różnych wersji czytników. W `8a63d3460a254e9a` przeszło
178 testów w obrazie B. Połączenie zakresów CUDA i storage przeszło
181 testów przy dostępności Node. Lokalna bramka cyklu życia obejmowała 182
polecenia z wynikiem 1479, 1251 i 1252 testy w trzech partiach, łącznie
3982 z sześcioma pominięciami. Test wymagający Make przeprowadzono w obrazie B.

W T10 `5c5629b90f58419b` uruchomiono rzeczywiste
`permalloy_box_relax_300x1000x10nm_fdm.py` z wybranym FDM CPU.
Identyfikator `run-live-6ef511c6ce9ce78ad3bec399c3a270857f9a523ed61ad8c195819c96e3fb33e8`
pozostał stały. Odczyty zegara monotonicznego w nanosekundach pochodzą z jednego jądra Linux.

| Obserwacja | Czas [ns] |
|---|---:|
| Solve w kroku 23 | 119291577454207 |
| Początek GC w sąsiedniej grupie przy aktywnym QA | 119291915767298 |
| Koniec GC po wycofaniu dwóch wpisów testowych | 119291928868273 |
| Solve w kroku 25 | 119293419086975 |
| Zakończenie po 1000 krokach | 120122526197896 |

Launcher zwrócił kod 0. Zebrano 400 obserwacji stanu wykonywania,
wynik `completed` oraz identyczne pełne ID, obrazy i czasy startu usług po
zakończeniu. Wymuszony FDM CPU pozostał na CPU. Katalog wyniku miał 11
plików i 42 397 466 B. Sumę ścieżek względnych i skrótów plików
`f6244714321f5ce271a3e06aa6d27158dd3fe31f5ced2e7a2ef5e8174ac5bdea`
zebrano niezależnie od procedury usuwania. Standardowy spis historii odrzuca
`m_final.json` o długości 42 394 559 B ze względu na limit dokumentów.
Nie zmieniono limitu ani uprawnień do usunięcia. Dane pozostają chronione.

#### Odbiór konsumentów, rezerwacji i ponowień w B

Kolejna seria odbyła się na rootless Podmanie 6.1.3, w magazynie
`865c66c29985d1f4ad509a000f676809e1de64563db0ccd473277c3fa1d1518d`.
Obraz bieżący to `sha256:b45b0fb1cabb2f5c184460d7d64d4b3146bdbf8d21bc3da3a5561c8a20e537db`,
poprzedni to `sha256:9890a96e48f0e9c2d4453b5c4c23eb2689df96bc2b11de6a9a13ec5303f4d892`.
Działające API nadal miało kod skompilowany z
`eb20ee4f5e37f23caf1776e1a2653b88aba42950`. Sondy uruchamiały skrypty
ze źródeł worktree przypiętych tylko do odczytu. Poprawki Pythona w sondach
nie zmieniają już uruchomionego obrazu.

W próbie `ec1d25d450ed465c` na kodzie `ec116e1420d57d73b79550f51276d1cec8a5360d` było 230 testów bez pominięć. Trzy projekty
słuchały na portach 35667, 38465 i 44049. Jeden producent i dwa odtworzenia
użyły tego samego inode, z trzema prywatnymi katalogami zapisu. Dla trzech
różnych kluczy wspólny przedział publikacji wyniósł 399 695 164 ns.
To pomiar magazynu z testowym ładunkiem. Od uruchomienia trzech kompilatorów
na zimno zależy odbiór pracy całych grup.

W T07 powtórzono kontrolę w `4463133b3042411f`, `a121b6086edf4fb2`
i następnie w serii z trzema grupami. Wydzielone projekty Compose wykonały
instrukcje właściwego inicjalizatora i oryginalny skrypt inwentaryzacji
TestLaba na nowym zestawie wolumenów. Kontrola żądała zgodności pełnego ID,
etykiet, obrazu, polecenia, użytkownika, trybu odczytu i montowań według
obu interfejsów Podmana. Wykonano skrypt skanera z modułu JS bez uruchamiania
całej usługi TestLab.

| Rola | ID ostatniej próby z trzema grupami | SHA-256 treści |
|---|---|---|
| Inicjalizator | `752c7d756ec5d87aed3179825c755cae9d339f50caeb068ac313cd31ecb82f07` | `c97673e1fb19ffe2893064fadf0cc2ed63a4c65a456fcced8e507064c8e8ab21` |
| Skaner tylko do odczytu | `6a63af200a89006a3aa60d1b4a4d0988f61aac4431653be074061638bc6fbd57` | `77a90a9f2b990080e7cea75ce5b370f89db14b2f473d458734c34d2ae4e18543` |

Inicjalizator utworzył prawidłowy układ katalogów, skaner zwrócił pustą
listę pakietów. Obie role po wyjściu miały nadal podłączony wolumen.
Każda blokowała wycofanie do odłączenia, gdyż nie posiadała dzierżawy
tej operacji. Po odłączeniu ponowny spis przepuszczał kontrolę. Pozytywną
ścieżkę potwierdzono też dla własnej sondy po sprawdzeniu jej ID, startu,
obrazu, pełnej listy mountów oraz odpowiedzi z jednorazowym identyfikatorem.
Odrzucono obcy kontener, zatrzymaną usługę i zmianę wolumenu. Próba
`3374c68c6d5a4ca8` obejmuje zmianę gniazda w trakcie operacji.
Dodatkowa regresja po recenzji dotyczy błędu tworzenia grupy. Same etykiety
właściciela i projektu nie uprawniają do usunięcia kontenera.

W trakcie równoległych operacji rewizja 412 głównego dziennika pokazała
jednocześnie 56 GiB dla aktywacji i dwa razy 32 GiB dla weryfikacji.
Łącznie 128 849 018 880 B pozostawało zarezerwowanych, przy wolnych
705 260 343 296 B na ext4 i 1 454 087 688 192 B na nośniku nadrzędnym.
Rezerwacja zmniejsza pulę dostępną dla następnych zgłoszeń. Nie alokuje
z góry fizycznych bloków i nie powstrzyma starego klienta bez protokołu.

#### T08 po dodatkowej recenzji

Próby `210fdd03adb24756` i `f48ee4a420c745fe` wykonały po 451
przerwań na wolumenie jednorazowym w B. Druga na kodzie `140034cc38a42137fba3ddef821887fac4bc87bd` obejmuje ponowne użycie
tego samego PID przy odtwarzaniu pochodzenia. Każdy punkt wymagał
nagłego wyjścia dziecka, odtworzenia oraz ponowienia odczytu.

| Operacja | Poprawne wznowienia / przerwania |
|---|---:|
| Wycofanie katalogu grupy | 16 / 16 |
| Publikacja w puli | 19 / 19 |
| Rotacja | 36 / 36 |
| Ponowne przerwanie rollbacku przed przenoszeniem, przy przenoszeniu starej i nowej generacji | 4 / 4, 8 / 8, 15 / 15 |
| GC wpisu puli i retencja starszych wersji | 17 / 17, 250 / 250 |
| Wycofanie kandydata i promocja z odtworzeniem pochodzenia | 66 / 66, 20 / 20 |

Kontrola budżetu i rozmiaru rekordu odbywa się także przy
wznowieniu. Wcześniejszy kod pozwalał rozpocząć wycofanie bez miejsca
na zapis końcowy. Przed decyzją o usunięciu wyceniany jest pełny spis
plików i potwierdzenie, a przed promocją również historyczny rekord
z dwoma skrótami. Zamiana dowodu pochodzenia po awarii wymaga, aby
osierocony plik danego PID miał jeden link, bezpieczne prawa i treść
identyczną z oczekiwaną na podstawie zweryfikowanej generacji.
Plik niezgodny lub z dodatkowym dowiązaniem zatrzymuje odzyskanie.

Osobna próba `9b3a5bbfbf8b414c` z kodu
`a44ad78688aec94c75538735ccc3ff8e27637f42` obejmowała 276 testów
bez pominięć. Przy 14 przerwaniach zamykania pary usług zapisano stan
atrapy silnika i control przed zakończeniem procesu. W 12 przypadkach
wznowienie kończyło się bez podwójnego usuwania. W dwóch stanach
`started` nadal obecny kontener wymagał wyjaśnienia. Obie próby
odmówiły ponownego usunięcia i publikacji sukcesu. Osiem dalszych
przerwań procesu obejmowało rzeczywiste tymczasowe repozytorium Git,
rejestr, sprzątanie i usunięcie worktree oraz gałęzi. Potwierdzono
zachowanie generacji, dowodu wycofania i kontrolnego wyniku.
Po usunięciu checkoutu pozostała gałąź wymaga oddzielnej kontroli
pełnego SHA i scalenia. Operacje na usługach oraz sieci w tym teście
wykonywała atrapa. Nie przerywano wspólnego serwera Podmana.

Próba `7a99a7cb3fcc4680b43379260ab9bb6c` na stałym backendzie B,
przed dołożeniem powyższych regresji, objęła 587 testów w 71,112 s.
Jeden pominięto. Wcześniejsza lokalna seria po integracji obejmowała
182 polecenia i 3982 testy, w tym 6 pominiętych. Test wymagający
Make przeszedł w B. Na hoście nie było tego programu.

#### T14 i trwały koszt śladu operacji

Powtórzenie `2d00f41e15fb478e` łączyło 50 jednorazowych cykli Git
i Compose z 229 testami. Wielkości podano w bajtach fizycznych.

| Cykl | Przypięte | Niesklasyfikowane | Archiwum | Inode plików i blokad |
|---:|---:|---:|---:|---:|
| 1 | 16384 | 0 | 4096 | 4 |
| 10 | 16384 | 0 | 40960 | 4 |
| 25 | 16384 | 0 | 102400 | 14 |
| 50 | 16384 | 0 | 204800 | 39 |

Przyrost archiwum wynosi 4096 B na cykl. Kolejne klucze zostawiają
pliki blokad. Zastąpienie lub skasowanie inode używanego przez innego klienta
grozi równoczesnym wejściem dwóch producentów. Test nie daje podstaw
do usuwania tych plików. Wyniki dotyczą puli pakietów i nie obejmują
50 pełnych kompilacji, logów wszystkich klientów i kosztu całego graphroot.

### Przekazanie kompletnego pakietu w trzech grupach B

W T02 powtórzono publikację w pustym indeksie na pełnym pakiecie
z uprzedniego buildu B. Próba weryfikacji
`7ecefd221a694a0d802d2247aa0e97d5` użyła trzech grup
`fullmag-qualification-42124badf7d047a9`, portów 33061, 33349 i 44671,
trzech prywatnych wolumenów i wspólnej jednorazowej puli. Wszystkie
grupy używały czytnika z tego samego obrazu B.

* SHA-256 dokumentu producenta wynosi
  `b5c3a1691a09189c4a29c31234a15b397c5bfe6ab9d127f31de17bba5e898730`.
  Manifest źródeł liczy 4 748 469 B i ma SHA-256
  `43b5cdf5c32e0113d5b9c759a3af077d6de1df1a61c4b8bb6406b503c163448a`.
* Czytnik przeliczył klucz
  `c8abba7bc1914ef156bbb59b725918982897044586408dd57b49f1cb0567b5f6`
  z manifestu, tożsamości toolchaina, helperów obrazu i celu `89-real`.
  Wymagano zgodności wszystkich wejść i 25 plików o łącznym rozmiarze
  6 426 558 412 B. Źródło skontrolowano pod blokadą klucza. Strumień do
  wydzielonej puli trwał 57,016 s. Kopia służy wyłącznie izolacji próby.
* Po wspólnej barierze trzy żądania weszły w ciągu 9 ms. Różne wartości
  inode katalogów zapisu i dowodów potwierdziły rozdzielenie wyników.
  W każdej grupie sprawdzono pakiet funkcją `_validated_package`,
  zgodność z manifestem i tożsamość każdego pliku z wpisem producenta.
  Wspólny SHA-256 uporządkowanych par urządzenie i inode wyniósł
  `46030dbda4eb82022226c11bac55c9be22fb6104cee0d6cdb9239c2e9720aaaa`.

| Grupa | Rola | Wejście do blokady od początku serii [ms] | Koniec [ms] | Inode dowodu | Inode katalogu zapisu |
|---|---|---:|---:|---:|---:|
| 2 | Publikacja | 0 | 14 146 | 2385256 | 2407255 |
| 0 | Odtworzenie | 14 282 | 26 775 | 2407263 | 2407254 |
| 1 | Odtworzenie | 26 909 | 40 387 | 2407273 | 2407253 |

Wynik T02 dotyczy jednego producenta przy pustym indeksie i dwóch
niezależnych odtworzeń przez dowiązania. W pomiarze nie uruchamiano
kompilatora. Oczekiwanie na ten sam klucz obejmowało weryfikację dużych
plików poprzedniego odbiorcy. Nie należy traktować 40,387 s jako
pomiaru pełnego buildu ani jako dowodu nieograniczonej skalowalności.
W `package-readback.json` zapisano dane potrzebne do kontroli wyników.
Wycofano trzy kontenery testowe i ich cztery tymczasowe wolumeny.
W pełnym zestawie `e11c7139fb3b49f5` w B wykonano 281 testów kontraktów
bez pominięć. Dla niezależnych kluczy T03 wspólny przedział trwał
319,6 ms. Ponowienie po zmianach odzyskiwania `9496c09912a84f46`
również ukończyło 281 testów kontraktów.

#### Warunek użycia indeksu odwołań

Domyślną decyzję opisuje [procedura współdzielenia](../guides/shared-build-storage.md#dodatkowy-indeks-odwołań-do-pakietów).
Dodatkowy indeks P2.2 wymaga jawnego dopuszczenia. Operacja odzyskiwania
przypina ten sam tryb i niezależne ustawienie podglądu GC przed wymianą
usług. Producent odzyskany po przerwaniu musi być widoczny dla kolejnego
zwykłego odczytu. Przetestowano przeniesienie dowodu do indeksu przez inną
grupę oraz powrót do domyślnego trybu v1. Rozszerzenie dopasowania
wejść P2.3 nadal nie może samodzielnie autoryzować trafienia.

### Próby rzeczywistych danych T13 i pomiary Solve T15

[Surowe pary pomiarowe](fullmag-dev-storage-solve-pairs.csv) obejmują
46 wywołań. Identyfikator `run_id` oznacza run API. Wewnętrzny manifest
próby ma sufiks `-1`. Zestaw zawiera 40 wyników w 20 parach, osobną
parę interaktywną FDM GPU i cztery odmowy w dwóch innych przykładach.
Zachowano skróty skryptu, manifestu oraz dla udanych wyników także
inwentarza i pliku `m_final.json`. Każdy odczyt sprawdzał żądany oraz
rzeczywisty backend i urządzenie, tryb `strict` i precyzję `double`.
Pole `git_commit` w plikach `m_final.json` wskazuje rzeczywisty build
`eb20ee4f5e37f23caf1776e1a2653b88aba42950`.

#### Dane i wznowienie

1. Publiczny projekt `public_docs/site/_static/tutorials/skyrmion-fege/fege-pulse.fms`
   otwarto przez `/v2/persistence/projects/open`, a potem otwarto ponownie
   zwrócone bajty. Oba odczyty w trybie `memory_only` wskazały
   `project-9ed6a61e26c44bb7b13ce6cd0054a28b`. Zgadzały się wszystkie
   sześć plików oraz 9426 B archiwum o SHA-256
   `1ef7537d53ff6851eeb4d6b4017ae51088142a02e989e080899ed8fbe1e324de`.
   Pomiar HTTP wyniósł 118,7 i 5,3 ms. ID instancji, epoka i run pozostały
   bez zmian.
2. [Czytnik odtwarzający inwentarz](../../scripts/podman_storage_readback.py)
   odczytał ponownie 42 udane wyniki wraz z sąsiednimi skryptami. Zgadzały
   się skróty z chwili zakończenia. Oddzielny przebieg FDM CPU o długości
   1000 kroków zachował 11 plików, 42 397 466 B i skrót inwentarza
   `f6244714321f5ce271a3e06aa6d27158dd3fe31f5ced2e7a2ef5e8174ac5bdea`.
3. Dla każdej próby odpowiedzi FEM CPU sprawdzono rekordy metadanych,
   `response/field_payloads.zarr`, 2420 wartości f64 dla 242 węzłów,
   część rzeczywistą i urojoną oraz próbkę skalarów. Porównano długości
   i skończoność liczb. Osobny skrypt
   `verify_fem_frequency_domain_runtime_artifacts.py` zatrzymał się, gdy
   pola `response_sweep_resource_key`, `response_diagnostics_resource_key`
   i `response_progress_resource_key` miały wartość `null` w utrwalonym
   wyniku. Nie pomijano tego wymagania w bramce runtime. Sam odczyt plików
   nie kwalifikuje fizyki.
4. Próba zapisu checkpointu przez API dla końcowego FDM GPU z kroku 10
   dała HTTP 400 i komunikat `checkpoint capture requires live state`.
   Metoda `LiveCheckpointProvider::from_snapshot` wymaga obecności
   bieżącego wektora solvera. Lista checkpointów w tej sesji była pusta
   przed i po próbie. Nie dodano sztucznego stanu ani nie powtórzono Solve.
   Ponowne otwarcie obserwacji zakończonego runu i odtworzenie checkpointu
   solvera mają różne wymagania.

#### Jak odtworzyć porównanie czasów

Wiersze `series=paired` łączy się według przykładu i numeru pary.
Próba `base` ma zero dodatkowych skanów, `gc` uruchamia w sąsiedniej
grupie podgląd GC z `nice 19` i odstępem 10 ms. Łącznie wykonano 97 028
skanów. To obciążenie testowe ponad zwykły harmonogram. Test nie usuwa
wyników ani aktywnego pakietu. W FDM GPU do serii automatycznej wyłączono
interakcję oraz oczekiwanie na Solve w obu kopiach skryptu. W obrębie
każdej pary wymagano identycznych skrótów skryptu. Czas przebiegu jest
różnicą znaczników końca i początku z manifestu zaokrągloną do ms.
`launcher_ms` obejmuje także aktywację. Stosunek przepustowości dla
identycznej pracy to czas bazowy podzielony przez czas z dodatkowym GC.
Dla każdej metryki zastosowano medianę stosunków z pięciu par,
4000 próbek bootstrap ze zwracaniem i ziarno 1031. Przedziały 95%
są orientacyjne przy tak małej próbie.

| Realizacja i przypadek | GC jako pierwsze | Mediana przebiegu baza / GC [ms] | Czas GC / baza [95%] | Przepustowość GC / baza [95%] | Mediana z uruchomieniem baza / GC [ms] |
|---|---:|---:|---:|---:|---:|
| FDM CPU, relaksacja | 2/5 | 1483 / 1451 | 1,003 [0,849–1,059] | 0,997 [0,944–1,178] | 79 987 / 80 669 |
| FDM GPU, wizualizacja pola | 2/5 | 1374 / 986 | 0,656 [0,622–1,279] | 1,524 [0,782–1,608] | 75 363 / 76 341 |
| FEM CPU, odpowiedź częstotliwościowa | 2/5 | 787 / 908 | 1,082 [0,950–1,884] | 0,924 [0,531–1,053] | 75 108 / 74 084 |
| FEM GPU, relaksacja | 3/5 | 1218 / 1374 | 1,144 [0,617–1,574] | 0,874 [0,635–1,621] | 84 479 / 83 585 |

Identyczne były układ danych, czas modelu, krok integratora, skróty
plików `.bin` i `scalars.csv` w parach. Maksymalna różnica pojedynczej
składowej `m_final` wyniosła 0 dla FDM CPU, FDM GPU i FEM CPU oraz
3,33 × 10⁻¹⁶ dla FEM GPU. We wszystkich czterech przedziałach dolna
granica przepustowości jest poniżej 0,98. **Brak podstaw do włączenia
nowego domyślnego profilu GC lub kompresji**. Przebiegi trwają około
sekundy przy ponad minucie kosztu uruchomienia. Nie są miarą
granicznej przepustowości długich symulacji.

W obu wariantach `fdm_gpu_charge_public.py` zakończył się błędem
`total_energy output requires a final runner step`.
W obu wariantach `fem_frequency_response_gpu_free_smoke.py` nie
potwierdził odpowiedzi produkcyjnego solvera MFEM. Cztery wpisy
`negative` pozostają w CSV. Nie zmieniano żądań GPU na CPU ani
kryteriów akceptacji wyniku.

### Weryfikacja kontrolera oraz obsługa błędu Browser QA

Pierwszy przebieg zakresu `all` ujawnił 133 błędy i 25 niespełnionych
asercji. Między innymi atrapy próbowały rozwiązać metadane hostowego Git
z bind mountu i odczytywały domyślną ścieżkę dowodu procesu działającego
API. Zakresy interpretera dostały izolowane ustawienia domyślne.
Jawne ścieżki i testy odmowy nadal korzystają z właściwych walidatorów.
Dostosowano testy do wersji Pythona w obrazie, obsługę adresu bez parametrów
i kontrolę niezmienności pochodzenia po nieudanym zapisie porównania.
Do 12 testów referencyjnych przekazano przez control plik
`mpmath-1.3.0-py3-none-any.whl` o rozmiarze 536 198 B ze sprawdzonym
skrótem z repozytorium. Próba zapisu `18cc95dbfa4c40b999ddc4e1ea781247`
odbyła się pod własną rezerwacją bez instalacji na hoście.

* Lokalnie przeszło 201 testów interpretera z dostępem do loopback.
  Odrębny zakres 126 kontroli przeglądarki, odbudowy i rezerwacji miał
  dwa pominięcia. Siedem testów wymagających Node było niedostępnych
  w samym Pythonie hosta. Włączono je do próby w obrazie.
* Zakres `all` w stałym backendzie B z przypiętym pakietem mpmath
  zakończył się kodem 0. Próba `f8e1d0609acf42819c250e7098a6ab8d`
  liczyła 2453 testy i 26 pominięć. Po zmianie obsługi Podmana próba
  `72aa2893ddd94c4581271190720bc721` liczyła 2457 testów, 2431
  zaliczonych i 26 pominiętych. Oba przebiegi obejmują test przechwytywania
  źródeł. Testy interpretera ładowały skrypty z wybranego checkoutu.
  Aplikacja używała wcześniej zbudowanego pakietu B.
* Podczas zimnej kompilacji trasy aplikacji pierwsze sprawdzenie
  `/workspace` przekroczyło 30 s. Po rozgrzaniu uzyskano HTTP 200.
  Próba przeglądarkowa `0d9d2ad98d0a4c46a37e9cb96dd89e75` ujawniła
  Playwright 1.65.2 w wolumenie przy wymaganym 1.66.1. Zachowano
  `runner-output.json` ze skrótem
  `77bdb52202b6ac099a6314fc7bfee94e814e30fcd9f6cba7bf2622b49c19f454`.
* Natywny Podman rozwija `cap_drop: ALL` do listy, zwraca pusty zbiór
  uprawnień efektywnych i granicznych oraz inaczej przedstawia brak
  entrypointu. Odbiór wymaga zgodności obu inwentarzy, jawnego braku
  dodatkowych uprawnień, poprawnego obrazu, ID, kodu wyjścia i mountów.
  Wznowienie wykorzystuje trwały dowód po odłączeniu pomocnika.
  Przy nieobecnym pełnym ID konieczne są dwa potwierdzenia, gdyż
  ogólne `inspect` potrafi szukać obrazu o tej nazwie.
* Po automatycznym wycofaniu pomocnika zabrakło odpowiedzi `wait`.
  Odczyt i powtórzenie potwierdziły brak aktywnej blokady, zgodność
  pliku końcowego o SHA-256
  `b690fb8505dd400be56ba31702c622598774f829188b0e0b7b7f87490db770f9`
  i stan `failed-confirmed` z `output_lost=false`. Następna weryfikacja
  rozliczyła 16 GiB tej próby w dzienniku. Odtworzenie blokady nie
  zmienia wyniku testu przeglądarkowego na pozytywny.

### Przerwanie odłączania rzeczywistych zasobów Podmana w T08

W magazynie B przeprowadzono dodatkową próbę
`5afe8c7b08df407aa2ed12c28e5163b1`. Każdy wariant utworzył
trzy osobne grupy sond. Dwie sondy o potwierdzonym zakończeniu z kodem 0
przejęły role usług w planie `docker_group_close.execute_close`.
Trzecia usługa zapisywała potwierdzenia na swoim wolumenie z synchronizacją
pliku i katalogu. Zawsze sprawdzano jej niezmienione ID i odpowiedź.
Dziecko kończyło się kodem 73 natychmiast po wybranym kroku. Po wznowieniu
wykonano jeszcze jedno powtórzenie. Wynik nie obejmuje przerwania
serwera Podmana ani zatrzymania działającego solvera.

| Grupa | Granica przerwania | Oba ponowienia | SHA-256 planu |
|---|---|---|---|
| `fullmag-qualification-356c6105a0b2450c` | Frontend, trwały zamiar | Odmowa ponownego usuwania | `8408c87f86e2f31cd2670a213a7dc58afabacb6ef190083ec8e37b31e95420ad` |
| `fullmag-qualification-6147f8d716d24b68` | Frontend, po usunięciu ID | Zgodne potwierdzenie zamknięcia | `a072eae3cda73526ed6c4265c03b1153e0a31dc225d6ef4a2f597fa962631ca5` |
| `fullmag-qualification-7904167b75954b38` | Frontend, potwierdzenie braku | Zgodne potwierdzenie zamknięcia | `9122e7c5fdb6ec1a8cc25dfe09cc34d9cafaa704402d3e03962dc486c257eb3e` |
| `fullmag-qualification-f546abe9dd7e478d` | Backend, trwały zamiar | Odmowa ponownego usuwania | `45d31b88bcecaa26e6f401f85b9f24c2ef30bfd50ecaf540e4a542b683a54940` |
| `fullmag-qualification-f66029fb7c54429e` | Backend, po usunięciu ID | Zgodne potwierdzenie zamknięcia | `ff3ab86958db3c5d1be919c0bd20cd2b54b30276d24942341707cf465b0b24f0` |
| `fullmag-qualification-8dbf385ccd084965` | Backend, potwierdzenie braku | Zgodne potwierdzenie zamknięcia | `c198dbb8d82c062aa9f5a59b80bf09948805453891045b058c3167a971aae46a` |

Osobno przy kompilacji w B użyto próby `2b339ed6ecc4444ca0b9d3f067978fc5`
i kodu `1a2d99f96b103ca260c235a2c8a49099478ab149`. Dla pustej sieci
`693a76f7ea561a2a1ceac5b6720977fae50d700b4912fcdc70a3d23c85f8d24f`
zakończenie procesu nastąpiło przed poleceniem usunięcia, dla sieci
`7b63ee3b036a05ef08f9ec21153ccabeef03f8f4e3ea4634db6b57e88ceeb8ca`
bezpośrednio po nim. Po wznowieniu funkcja `_retire_network` usunęła
tylko pierwszy cel. Kolejne wywołanie nie miało już celu w żadnym wariancie.
Sprawdzono ID, etykiety, brak podłączeń, niezmienioną sieć grupy B oraz ID
i czasy startu jej backendu i frontendu. Przydział weryfikacji rozliczono.
Zatrzymane cele, wycofanie sieci i część Git są oddzielnymi próbami.

### Rozliczenie całego graphroot w magazynie A po T14

Dodatkowy przebieg `2cc07f2c28a3493d938c90b3a195a559` z serią
`22788578ade84d15` na kodzie `1a2d99f96b103ca260c235a2c8a49099478ab149`
użył obrazów `sha256:ee72aed386e2f2f7a29c36f40305f20e0c40bff3fa12f4745561b83f3ed4ed7b`
i `sha256:9890a96e48f0e9c2d4453b5c4c23eb2689df96bc2b11de6a9a13ec5303f4d892`. Równocześnie w B
kompilował się backend. W A przed próbą był tylko jeden techniczny wolumen
control i nieczynny kontener Buildah `84b2e649b765e94fbfb14dfb8c86e362826ecac61b567a7f3200dbd4fa62345c`.
Zarejestrowano niezmienne ID obrazów i sprawdzono stan zasobów przed
próbą i po niej. Pomiary `du -x -B1` wykonano w przestrzeni Podmana
z niskim priorytetem dyskowym. Podano bajty zajętych bloków.
Dla wszystkich 41 punktów 10–50 zmierzono wolumeny, pliki głównego
katalogu i metadane. Pełny pomiar łącznie z warstwami wykonano w pięciu
punktach tabeli.

| Moment | Cały graphroot | Wolumeny | Archiwum prób | Niesklasyfikowane pliki puli |
|---|---:|---:|---:|---:|
| Przed | 23 394 795 520 | 1 028 096 | 0 | — |
| 10 | 23 395 139 584 | 1 372 160 | 40 960 | 0 |
| 25 | 23 395 201 024 | 1 433 600 | 102 400 | 0 |
| 50 | 23 395 303 424 | 1 536 000 | 204 800 | 0 |
| Po wycofaniu wyłącznie sztucznej grupy kontrolnej i jej puli | 23 394 795 520 | 1 028 096 | 0 | — |

Od cyklu 10 do 50 każdy przyrost wyniósł dokładnie 4096 B,
łącznie 163 840 B. To całość przyrostu archiwum. Po jego odjęciu
i uwzględnieniu stałych 303 104 B środowiska próby saldo w każdym
z tych punktów wynosiło 0 B. Sam katalog warstw miał stale
23 359 729 664 B. Zakończyły się 282 testy bez pominięć.
Ponowione GC nie wycofało żadnych dodatkowych danych.
W grupie odniesienia zachowano 16 384 B przypiętych plików. Powtórzenie
korzystało z zerowego limitu niezwiązanych wpisów. Po próbie zniknęły
tylko zasoby jednorazowe z właściwą etykietą, po sprawdzeniu braku
konsumentów. Pierwotne zasoby A zostały na miejscu.

Wcześniejsza próba `f7fb28a1cce34501ab531b6d9e2f2719` napotkała
jeszcze działające testy w punkcie 10. Po wyjściu procesu dwukrotnie
potwierdzono brak jego kontenerów i wolumenów. Przydział 32 GiB rozliczono
ze stanem `failed`. Powtórzenie czekało na zakończenie równoległych testów
przed pomiarem. Budżet B w wysokości 56 GiB pozostał zabezpieczony.

Wynik dotyczy 50 cykli rzeczywistych worktree Git i jednorazowych
grup Compose z kontrolowanym ładunkiem. Blokadom nowych kluczy
nadal odpowiadają dodatkowe inode. Wynik nie wyznacza długookresowego
kosztu utrzymywania historycznych wolumenów control i ledgerów pełnej
aplikacji. Nie usuwano żadnego takiego wolumenu.

### Odtwarzanie po odmowie dostępu do zachowanych wyników GPU

Po wykonaniu `just docker-dev-capture-terminal` próba
`80f97a7b59c441529aacc3bccc128040` zachowała wynik FDM GPU
`run-live-9f08b5ac921aba92070f90f37a6a281eab4815b75924f3c3088bec0d6080adcf`
oraz dowód zakończenia o SHA-256
`82d87174cb43fcf1331a6b77e25e45db2248843f3764c5e28c013b72e2f77b64`.
Obie usługi zakończyły się kodem 0. Podczas `just docker-dev-restore-terminal`
operacja `2eaca5d8a3ee455eb846b70602a0adf3` potwierdziła usunięcie tylko
dwóch wskazanych ID. Zapisano decyzję o zachowaniu sesji, control
i prywatnych wolumenów. Kontroler nie uruchamiał ponownie skryptu.

Próba `ccd3dd304ab04e51bafb96b5bb29d3fc` zaktualizowała certyfikat wstępny,
ale nie opublikowała Compose. Otwieranie zachowanych katalogów
`.fullmag-tmp/fullmag-*` kończyło się `EACCES`. Cztery katalogi
o prawach 0700 należały do UID 65532 w przestrzeni Podmana.
Każdy miał znacznik właściciela i katalog danych. Dwa zawierały
częściowe wyniki. Nie wykonano chmod, chown ani usunięcia.
Poprawiona kontrola potwierdziła 512 katalogów bez zmiany ACL.
Używa mapy UID silnika i niezależnej kontroli w lokalnej przestrzeni
Podmana. Porównuje identyfikatory montowań również na tym samym
urządzeniu, tożsamość korzenia i kompletność istniejących ACL.

Przy odmowie przed publikacją Compose najpierw sprawdzić, czy
`development/verified.json` odpowiada oryginalnemu zakończonemu
startowi. Wymagane są jego identyfikator i suma konfiguracji,
potwierdzona operacja usunięcia, jej dokładny `terminal.json`
oraz `terminal.json` nieudanego startu zgodny z `development/current.json`.
Skróty liczy się z całych zachowanych bajtów łącznie z końcowym LF.
Kolejność argumentów polecenia w tym samym worktree jest następująca.

```bash
just docker-dev-continue-terminal "$original_attempt" "$config_sha256" "$PWD" \
  "$removal_attempt" "$removal_sha256" "$failed_start_sha256" "$port"
```

Dla tej próby skróty usunięcia i nieudanego startu to odpowiednio
`4fd249be317ba52ae29a79ee21b02910b2bcb6ebcd3305c3952e70144a952a84`
i `94da7e0c7403b4bea03825ab7f29302e307b7f77aa30625ce295e9bfa4510892`.
Konieczna jest zgodność markera z certyfikatem, oryginalnego
katalogu wyników, poprzedniego obrazu, potwierdzeń usunięcia,
tożsamości grupy i dowodów przebiegu. Kontroler odtwarza grant
przekazany poprzednio przez proces. Konflikt z nowym adresem,
zmieniona zawartość dowodu albo istniejąca publikacja przerywa operację.
Przed rozpoczęciem zapisu sprawdzenie odbywa się ponownie pod blokadą.
Odmowa przydziału przy ponowieniu zachowuje własny dokument końcowy
oraz dotychczasowe przypięcie. W przypadku następnej odmowy ACL
sprawdzany jest łańcuch poprzednich prób, maksymalnie 16 przejść.

### Rozliczenie diagnostyki odtworzenia T13

Kontynuacja `a3f8b5e3bdbd4d639958c9c4dbd5ff0a` po ponowieniu dostępu do zachowanych
wyników zbudowała pakiet ze źródeł `1a2d99f96b103ca260c235a2c8a49099478ab149`.
Przy uruchamianiu API składnia historycznego potwierdzenia nie przeszła
kontroli Rust. Python zapisuje opcjonalne `api_instance_id`. Rust odrzucał
to pole jako nieznane. Nowy czytnik wymaga zgodności z historycznym
preflightem, kanonicznego UUID i wartości innej niż zerowa. Dawne dokumenty
bez pola nadal są czytelne, pozostałe nieznane pola pozostają błędem.
Procesy init Podmana i stan podkatalogów są weryfikowane na podstawie
natywnej obserwacji. Brak `HostConfig.Mounts` w interfejsie zgodności
wymaga ponownego potwierdzenia dokładnie tej samej usługi i ścieżki.
Odczyt nie może rozszerzyć montowania z `private/ledger` na cały wolumen.

Po uruchomieniu w trybie diagnostycznym wciąż istniała aktywna blokada
raportująca nieznany wynik. Potwierdzono PID i tożsamość pomocnika,
brak aktywnego klienta tej próby, oba ID usług, czas ich startu, stan
grupy cgroup, przejście od budowania do API, odpowiedzi HTTP 200 i 503,
brak sesji i aktywnego solvera oraz gotowość frontendu. Tuż przed zapisem
powtórzono kontrolę pod blokadą pierwotnego pomocnika. Zapisano błąd
według planu `c292371a6f76eae1b684c70f3b5b07f178d500f8decb9d5020efd2a1bf46c7fe`.
Archiwum oryginału ma SHA-256
`e4e6c5bff58723210d23db23130684150bf8ba60d3d9913fe8d0bcd5994471c8`,
wynik `failed-confirmed` ma SHA-256
`cfc3e4201b9e7271d7a0baaf1582b3f98de14e0f6087c30e9652d3234837d2aa`.
Zachowano `development/verified.json` o skrócie
`25adf50dd512f47236abad9d60fffb010d7f022e18d06746b22e5bc9f636cdb8`.
Po potwierdzeniu wyjścia pomocnika i braku aktywnej blokady rozliczono
56 GiB, globalny stan rezerwacji wyniósł 0 B. Nie jest to pomiar
uwolnionych bloków systemu plików.

Zarządzany podgląd `6083507301a748ddb1c44f79f22c8afa` potwierdził
brak aktywnych lease i wolną blokadę właściciela. Zatrzymanie
`c5054d92e55648c0a7c70ec9c947321b` sprawdziło ten sam plan i zapisało
dziennik `8ac3dd45c04585c88a1ef0966da40283271d174071419b7eec9c2e0214ef5b9a`.
Oczekiwane kody dla tej odmowy to 1 dla diagnostycznego backendu i 0
dla frontendu. Nie wykonywano drugiego drain. Poprzedni wynik rozliczono
jednorazową transakcją kontrolera. Osobna regresja launchera sprawdza,
że dla kolejnych takich prób stabilny dowód diagnostyczny umożliwia
normalne zapisanie błędu i rozliczenie budżetu. Zmiana procesów, brak
świeżego przekazania sterowania lub niegotowy frontend utrzymują blokadę.

### Koszt globalnej rezerwacji na Podmanie

[Odczyty przed i po zmianie](fullmag-dev-storage-admission-pairs.csv)
mierzą czas rozpoznania koordynatora na rozgrzanym dzienniku.
W każdej parze porównano kod sekwencyjny z wersją wykonującą równolegle
odczyt wersji i natywnego `info` oraz, przy dwóch gniazdach, odczyt obu
magazynów. Połączenie wyników poprzedza zapis. Podmiana gniazda lub
magazynu przerywa operację także przy braku wolumenu koordynatora.

| Magazyn | Liczba par | Mediana przed i po [ms] | p95 przed i po [ms] | Mediana ilorazów po/przed i przedział 95% |
|---|---|---|---|---|
| Główny | 30 | 731,66 i 544,39 | 810,63 i 608,29 | 0,752 [0,730–0,771] |
| B | 30 | 926,18 i 545,97 | 1016,92 i 573,57 | 0,581 [0,563–0,603] |

W 60 parach wariant równoległy był szybszy. Użyto 4000 losowań
bootstrap ze zwracaniem dla mediany ilorazów. W kolejnej kontroli B
po wdrożeniu zmiany w checkoutcie mediany z pięciu obserwacji wyniosły
520,02 ms dla inicjalizacji, 0,67 ms dla pojemności i 1,25 ms dla
odczytu rejestru. Nie wyprowadza się z tego czasu startu aplikacji
ani gwarancji wydajności Solve.

### P2.1 przyrostowa warstwa FFTW

Po integracji z `master` porównano wszystkie wejścia recepty zależności.
Różnił się tylko końcowy krok instalacji FFTW w `docker/fem-gpu/Dockerfile`.
Do testu w B ustawiono `FULLMAG_DEV_TOOLCHAIN_PARENT_ATTEMPT` na
`3a7f20b67fea4712b93892987f07051a` przy `just docker-dev-toolchain`.
Wartość musi wskazywać aktualny zweryfikowany terminal prywatny tej
grupy. Funkcja działa wyłącznie na żądanie na Podmanie bez katalogu
współdzielonych obrazów. Nie wpisywać tego identyfikatora do konfiguracji
innej grupy. Zwykła recepta pozostaje dostępna bez tego parametru.

[Walidator](../../scripts/docker_toolchain_extension.py) porównuje
bajty końcowej instrukcji z [przyrostową receptą](../../docker/all-in-one/Dockerfile.toolchain-fftw),
odtwarza skrót poprzedniego Dockerfile, sprawdza pełną listę pozostałych
wejść, argumenty, cel CUDA i lokalny alias przypięty do ID rodzica.
Sprawdza je ponownie po buildzie, wymaga całego łańcucha warstw,
dodatkowej warstwy, właściwej etykiety i wersji czterech pakietów.
Niezgodność zatrzymuje tę ścieżkę. Aktualna recepta obsługuje
tylko ten konkretny krok FFTW.

Próba `48b0b77bdb5b445d88f0d72c4f473d61` na Podmanie B trwała
18,12 s według czasów kontrolera. Oznaczono ją jako build,
`cache_hit=false`. Rodzic
`sha256:49d61f46b7709d3e7e20c524ff99f4feee76edbecc5c3527f73a9d5edfb9c2ed`
miał 37 warstw. Obraz
`sha256:51d07b4c4bc53c9ee06fc7bdd0c5829224dcd03676b5385ce78538ac0739f088`
ma tych samych 37 i jedną dodatkową. Różnica rozmiaru z inspekcji
wyniosła 27 564 120 B. Manifest
`f660865116283a62cc7296260f450972333f716a41eb57fd4e8172223aa2e80d`
potwierdził wersję `3.3.8-2ubuntu8` dla `libfftw3-dev`,
`libfftw3-mpi-dev`, `libfftw3-double3` i `libfftw3-mpi3`.
Sprawdzono odrębnie zgodność dokumentu zweryfikowanego z końcowym.
Wynik nie zastępuje testu zimnego buildu całego toolchaina.

### Powrót do zapisanego wyniku FDM GPU

Operacja `d145063d74a74da4b07da4bab87f1c54` zweryfikowała
potwierdzenie pre-owner i oryginalny dowód
`f23379fccdf2bbc8dfa6b063f430a079f735e342cdf7fbf710be2be8e2617979`.
Wybrano zarządzane odtworzenie bez `fresh-state` i bez skryptu.
Próba toolchaina `305cd0d88a674d5ca3d19a51f0c1797a` nastąpiła już
bez zmiennej wyboru rodzica i potwierdziła trafienie w ten sam obraz. Następne dwie operacje to
`cfc2eac77a764b32806995f45fbad3fb` i `bcfa959896224492bb4710dbd03a543a`.
Wynikowy obraz backendu ma ID
`sha256:10181449b1b13a7866d0ad7eabdf3f28adb08cb455c1ed9068cc3f9418048b83`.
Próba `7998ebe8baa247668f26d996e6d9129a` na kodzie
`6aeeb1a618602ddd6bb30b8a18f6579d60379667` użyła zachowanego
katalogu i wcześniejszych dowodów. Po wymianie kontenerów, jeszcze
podczas kompilacji, niezależny odczyt potwierdził zgodność 42 zakończonych
wyników i inwentarzy 47 katalogów z pomiarem przed wymianą usług.

Po kompilacji zakończonej kodem 0 w 1 147 547 ms kontroler
zapisał `succeeded` i `backend_package_cache_hit=false`.
Zgodność próby, konfiguracji i commita potwierdzono w `receipt.json`,
`terminal.json` i `development/verified.json`. Skrót konfiguracji to
`4a17b2dd47a422ad13462810866c5b3d56953a5927b322732e80267478e2d332`.
Nowe ID usług to `c6c4ebfda66cacc254ca2792610d6317b9a263d4d4f81e3ed362926d90160d04`
i `2795fa6bd4db335d202e945fd30e8c70fd04d18a6aa1fff9b1bb38a6983518ab`.

Zapytania GET do bieżącej sesji i listy checkpointów potwierdziły
nową instancję API `328e841e-5dc7-4c60-adec-86ebcce5224a` przy
niezmienionym runie
`run-live-9f08b5ac921aba92070f90f37a6a281eab4815b75924f3c3088bec0d6080adcf`.
Pozostały ten sam skrypt, 10 kroków, stan `completed`, żądanie
`strict` z FDM GPU i wykonanie na GPU. Solver był w stanie
`awaiting_command`. Nie było checkpointu do odtworzenia. Niezależny
czytnik po starcie potwierdził 42 wyniki i ponownie porównał
47 drzew o łącznym rozmiarze 51 494 066 B i 1039 plikach. Zgodne
pozostały dane, metadane, numery inode, tryby i czasy ostatniej
modyfikacji z wcześniejszego inwentarza.

Przy pierwszym wejściu do `/workspace` inicjalizacja Next.js trwała
71,69 s. W tym czasie kontrola strony głównej
`866c5e8003a649d392e0686b587b1714` zwróciła HTTP 502. Po
potwierdzeniu odpowiedzi 200 powtórzenie Browser QA
`2c6db0e1c14d4fb8893ff3ca7e368291` zakończyło się kodem 0.
Skrót `result.json` wynosi
`75e686f598312b506a7faea41f66b083fa1923d01ebd73ce64d1e27e24ac74db`.
Dwa odczyty potwierdziły widoczny canvas, bufor 673 × 468 oraz brak
utraty kontekstu. Liczba błędów strony i konsoli wyniosła 0.
Zakres `--canvas-only` używa SwiftShader i nie mierzy szybkości
renderowania sprzętowego ani wszystkich interakcji interfejsu.

### T03 i T04 z uruchamialnymi programami Rust

[Trzy raporty z prób](fullmag-dev-storage-compiler-probes.json)
dotyczą trybu `--compilers` w
[recepturze kwalifikacji](../../scripts/qualify_podman_storage.py).
Pierwszy obejmuje klucz produkcyjny. Drugi zawiera także wyniki
porównania v2. Trzeci dodaje przejście między obrazami. W każdej próbie T03 uruchomiono trzy kontrolowane grupy
z limitem 1 GiB i 1 CPU na grupę, odrębnymi katalogami roboczymi
i jednym pustym magazynem testowym. Wykorzystano obraz
`sha256:10181449b1b13a7866d0ad7eabdf3f28adb08cb455c1ed9068cc3f9418048b83` i kompilator
`rustc 1.103.0-nightly (087137af9 2026-12-26)`.
Programy kontrolne nie zawierają kodu solvera.

| Seria | Porty | Wspólny czas procesów rustc | Dowód zakończenia jednej grupy |
|---|---|---|---|
| `eb84cd458a8e47fe` | 41959, 36073, 46087 | 342 365 847 ns | Grupy 1 i 2 zachowały ID, czasy startu i odpowiedzi na swoich portach |
| `6bec29b4ceb8446e` | 41479, 41321, 46261 | 77 071 249 ns | Ten sam warunek przed i po kontroli T04 |
| `117ccda891fc4dd8` | 32771, 44441, 38581 | 158 902 335 ns | Te same dwie usługi działały również po uruchomieniu i zatrzymaniu czwartej grupy |

Czas wspólny obliczono od najpóźniejszego powrotu z utworzenia
procesu do najwcześniejszej ostatniej obserwacji działającego dziecka.
Bariera wstępna, publikacja i odczyt leżą poza tym zakresem. Każdy
program miał odrębny klucz, położenie docelowe, inode i SHA-256.
Po publikacji wykonano program odtworzony z indeksu i sprawdzono
wbudowaną tożsamość. Nie wyciąga się z tego wniosku o przepustowości
trzech pełnych buildów Fullmaga. Limit pamięci tej maszyny po dwóch
wcześniejszych OOM przy 10 GiB i równoległym obciążeniu innych
użytkowników nie dawał bezpiecznego zapasu na trzy grupy po 16 GiB.

Dla T04 czytnik obrazu odczytał rzeczywisty roboczy Git. We wszystkich trzech próbach
wystąpiły cztery trafienia i sześć publikacji. Edycja UI, dokumentacji
i zapis tych zmian do indeksu dały trafienie. Zmiana treści Rust,
dodanie jej do indeksu, commit, zmiana parametru architektury CUDA
i zmiana ID obrazu dawały odrębne klucze. Te dwa ostatnie wejścia w macierzy dziesięciu zmian są symulowane. Powrót do wcześniejszego
klucza po commicie dał trafienie. Dla każdej operacji porównano wersję
z uruchomionego programu z bieżącym commitem, skrótem źródeł,
parametrem architektury, ID obrazu oraz wartością stałej ze źródeł.
Zmianę celu CUDA badano jako wejście do obliczenia klucza. Kodu
GPU na docelową architekturę innej karty nie kompilowano.

Samo `git add` pliku Rust zmieniło klucz v1, mimo że treść była taka
sama. W drugiej próbie skrót porównania v2 pozostał równy
`e76e320498633570f24e69b79cf3c600a9948cced5992b571c1f0a83687ce1d3`.
Skrót indeksu zmienił się z
`1d98eb6ff17671e9f189f8b13831034709b11f6ac5ce24d041ef0593414acd1a` na
`b6387ca5fd6e3b3e64066c80aef02f0ec4f8db5d4f81e7277d3531f152196fb8`.
Kontrola potwierdza różnicę w kosztach. Zasada z ADR 0097 nadal
wymaga odrębnych dowodów pochodzenia i kwalifikacji konsumentów
przed użyciem tej równoważności przy uruchamianiu Fullmaga.

#### Zmiana rzeczywistego obrazu

Przegląd wykazał, że podstawowa macierz kontroluje identyfikator obrazu na wejściu
do klucza. Dlatego w serii `117ccda891fc4dd8` przeprowadzono dodatkowo dwie zimne
kompilacje w osobnych kontenerach i ciepłe odtworzenie w pierwszym z nich.
Kontroler sprawdził ID, czas startu, etykiety, źródła i wolumeny przed każdym
wywołaniem i po nim. Obie grupy utworzyły identyczny commit testowego Git
`b618c8f1c04046cc832b5e904e4ef3ca5247ac96`. Skrót źródeł wykonawczych to
`370ead9be8c6f1779a0bf1fe2cafd1e1e1370d4c77a890ec0594fdfcc9a9030c`.

| Obraz | Kompilacja | SHA-256 uruchomionego programu |
|---|---|---|
| `10181449b1b1` | Tak | `1d12de8509d908cd44d8932f306013d18a3649369eb0e2a3c70eaa266a94a195` |
| `e3a0eb28242d` | Tak | `e74ae427eca90c61d38d9ed30a5b7b97e66ebc3f512a6de8f54570a02089e44f` |
| `10181449b1b1` | Trafienie | `1d12de8509d908cd44d8932f306013d18a3649369eb0e2a3c70eaa266a94a195` |

Pełne ID są w `T04_images` w JSON. Obrazy miały tę samą wersję rustc.
Nie przeprowadzono zmiany wersji kompilatora ani kwalifikacji zgodności
v2 przez wszystkie komponenty uruchomieniowe. Na tym etapie T04 było otwarte.

#### Zmiana środowiska przy tych samych źródłach

Przed poprawką zmiana `SOURCE_DATE_EPOCH` z 1767225600 na 1798761600
zostawiała ten sam klucz v1. Kontrola dopuszczała pakiet z datą pierwszej
kompilacji. Porównanie v2 widziało różnicę, ale nie rozstrzyga o użyciu
pakietu.

Dla profilu `backend-dev` pole `build.dev_environment_sha256` wiąże
klucz v1 i zapis po kompilacji z wybranymi ustawieniami wersji, RK45,
Cargo, kompilatorów i zależności natywnych. Wartość pusta różni się
od braku zmiennej. Brak skrótu w starszym zapisie oznacza konieczność
przebudowy przy następnym użyciu. Historyczne zapisy pozostają czytelne
dla kontroli retencji. Sam katalog z zewnętrzną biblioteką FDM, FEM lub
postprocess nie potwierdza jej zawartości. Budowanie pakietu DEV odrzuca
takie nadpisanie. Profil wydania zachowuje dotychczasowe zasady.

W `scripts/test_backend_dev_inputs.py` sprawdzono decyzje dla pakietu
prywatnego i współdzielonego oraz powrót do poprzedniego środowiska.
Testy Pythona nie obejmują wymiany narzędzia pod niezmienioną ścieżką
ani uruchomienia konsumentów na Podmanie. Późniejsze sprawdzenie na Podmanie
opisano w [wynikach T04](fullmag-dev-storage-qualification.md).

### Odzyskanie przydziału po przekroczeniu czasu obserwacji QA

W magazynie B kontroler przerwał oczekiwanie po 1800 s w próbie
`8297e813899d40d79bb6cbf86e257395`. Rust nadal kompilował API na
prywatnym targecie QA. Przez cały ten czas rezerwacja 32 GiB była aktywna.
Próba wejścia na zajętą blokadę zakończyła się prawidłową odmową.
Zakończenie Cargo nastąpiło samoczynnie. Oryginalny SHA-256 raportu to
`9b0ba74fddd0d93ee7c59e20b463503ef4a3fd1b68c945bd0bd9d218c7093562`.

Po potwierdzeniu sześciu niezmienionych procesów sprzed próby, pustej
kolejki, stanu oczekiwania, tego samego wyniku T13 i obu usług
jednorazowa transakcja weryfikacyjna zachowała poprzedni `current`,
oryginał i plan w `interrupted/`. Pod blokadą wykonania i przy nadal
działającym właścicielu zapisano wynik `failed-confirmed` dla błędu
obserwatora z `command_result=unknown`. Poprzedni `verified` pozostał
nienaruszony. Pomocnik sam zwolnił blokadę po odczycie `terminal.json`.
Podstawowy mechanizm słusznie odrzucił rozliczenie bez potwierdzenia
zakończenia polecenia. Nie dopisywano takiego potwierdzenia do raportu.

[Odrębny weryfikator](../../scripts/podman_verification_settlement.py)
działa jedynie po takiej archiwizacji. Wymaga pierwotnego magazynu,
tych samych usług, identyfikatorów i czasu uruchomienia, nieobecności
poprzedniego pomocnika, niezmienionych procesów oraz wolnych blokad
operacji i wykonania. Pod blokadami ponownie potwierdza stan gościa.
Domyślnie zwraca podgląd. Tylko parametr `--apply` może rozliczyć
konkretną rewizję przydziału jako nieudaną. Nie modyfikuje plików
kontrolnych i nie usuwa wolumenów. To narzędzie nie tworzy archiwum
i nie daje prawa do automatycznego rozliczenia innych przerwanych prób.

* SHA-256 planu wyniósł `211d509c582d7a04b50f9c4b61e346cd18153a4f13be259eea37888d604a99db`.
* SHA-256 raportu końcowego wyniósł `5b1eda1acf3d855c4f23d0def7772044a9a0779ac873521f720ab583109e9ebf`.
* Podgląd wykazał 34 359 738 368 B przydziału. Po rozliczeniu pozostało 0 B.
  Jest to zmiana zobowiązania. Nie oznacza zwolnienia bloków na dysku.
* Po przeglądzie dodano odczyt nieblokujący plików specjalnych oraz
  niezależny limit 180 s dla świadka blokad. Obie odmowy odtworzono
  w testach. Te dwa zabezpieczenia dodano już po rozliczeniu próby.

Dla Cargo w `storage-integrity` obowiązuje limit obserwacji 7200 s.
Pozostałe polecenia tej bramki zachowują 1800 s. Ponowienie
`c3416c3f309e4ac89f23595a908f42bf` na rozgrzanym targecie trwało
14,56 s. Przeszło 88 testów Python, 4 nazwane testy bibliotek FEM
i 5 nazwanych testów obserwacji sesji w API. Kontroler wymaga każdego
z tych dziewięciu wyników Rust. Zweryfikowano trzy kody 0 i identyczny
SHA-256 `fa799047fd684074f92261d32aa7a84a4b3b17282405f52358ad6160dd13c58b`
w raporcie próby, terminalu, `current` i `verified`. Saldo powróciło do zera.

### Weryfikacja po integracji zmian z PR

Zintegrowano kod PR `47d79dea9dcf2113aa2add92a0ac0a82761612e6`
z bazą `de2b921d52ded6321a3e49c098535eb2af475a60`.
Porównanie Git potwierdziło te same drzewa lokalnego i opublikowanego
punktu wyjścia. Po rozwiązaniu konfliktów uzyskano drzewo
`bbb67dedcef9a12fc3ce9e43a02ad14625382a61`. Zmienił się jeszcze
test uprawnień, omawiany poniżej. Drzewo z tą zmianą ma identyfikator
`ad4c3ed6eb3503c0f9af82a4198b16698fd8e478`.

Wśród 488 testów hosta osiem wymagało niedostępnego Node. Wykonanie
w kontenerze B miało Node. Dwa nowe testy konfiguracji tworzyły plik
z prawidłowym trybem, ale z GID zastrzeżonym dla usługi, więc walidator
poprawnie odmówił. W testach pozytywnych modelowana jest jedynie zwykła
grupa właściciela, jeśli plik ma GID usługi. Dołączono odmowy dla
GID 0 i 65532. Kod aplikacji nadal odrzuca oba.

| Zakres w B | Próba | Testy | Pominięte | SHA-256 potwierdzonego raportu |
|---|---|---|---|---|
| `all` | `3e285bca1655470887c02048a0b2046f` | 2495 | 26 | `33c52f5bd4c4d35d594d5fc4ea99da27d19a8bca808bfbf5d6fbf15fb1085ab1` |
| `storage-lifecycle` | `5012077781cd4cc5a3b5a1d4e801776c` | 616 | 1 | `dd10775c8ee30377f0be7827de37ec2c577ebbe81191474221ada6fb2b778cf7` |

W obu przypadkach kontroler zakończył polecenie kodem 0. Porównano
`receipt.json`, `terminal.json`, `current.json` i `verified.json`.
Zakresy mają wspólne testy. Wynik dotyczy źródeł. Backend nadal wykonuje
program z `6aeeb1a618602ddd6bb30b8a18f6579d60379667`.
Ponowna weryfikacja `development` po obu kontrolach potwierdziła skrót
`d21c95212b3ed0ce08a09c3ef46c7ef4353f0992a9443e4d2db52ffed81d3d9b`
i brak aktywnej operacji. Po integracji ponownie odczytano 42 wyniki i
47 inwentarzy bez różnic.

### Awaria frontendu podczas pracy na aktywnych źródłach

Po aktualizacji źródeł 31 grudnia o 03:38:37 UTC Podman zgłosił
`OOMKilled=true` i kod 1 kontenera frontendu B. Limit wynosił 8 GiB.
Next.js zakończył się z kodem 0 według opiekuna procesu. Podman zachował
historyczne `healthy` również przy stanie `exited`. Weryfikacja wykryła
brak procesu mimo tej etykiety. Przyczyną wyjścia według silnika był
brak pamięci. Samo następstwo zdarzeń nie dowodzi przyczyny wzrostu RAM.

Odzyskanie `e0678563fb5047cb8a8072ceff2e8553` objęło wyłącznie
wznowienie kontenera `2795fa6bd4db335d202e945fd30e8c70fd04d18a6aa1fff9b1bb38a6983518ab`.
Nowy proces wystartował o 03:48:16 UTC. Podczas wznowienia wywołano
kontrolę zdrowia przewidzianą w obrazie. Potwierdzono `succeeded`,
`native_build_executed=false` oraz ten sam czas startu backendu
02:24:32 UTC. API odpowiedziało przez frontend kodem 200. Nadal były
dostępne wynik T13, 10 kroków, ten sam identyfikator API, sesja oraz
epoka żądań. Nie uruchomiono ponownie Solve.

Po tym incydencie do launchera włączono wywołanie kontroli zdrowia
w trakcie oczekiwania na Podmana. Przegląd wykazał, że dwa jednakowe
odczyty mogły dotyczyć innego, już wcześniej wybranego wyniku.
Dodatkowa kontrola wiąże aktualne API, sesję, wynik, stan końcowy,
rewizję sceny i epokę z dokumentami `proof`, `launch` i `installed`
w rejestrze procesu. Potwierdzono ją odczytem w B i uruchomiono
209 testów na hoście. Odrębny przegląd statyczny nie wskazał kolejnych
blokerów P0 ani P1. Nie wymuszano kolejnego wyczerpania pamięci.

<a id="macierz-t01t16"></a>
### Macierz T01–T16

Status dotyczy kryterium i wskazanego ładunku z [rozdziału 10](fullmag-masterplan-storage-p0-p4.md#testy).
Środowiskiem odbioru jest Podman. Niezależny przegląd kodu do
`c584b22558621f9a34a2bce57f49e8c5df9a187d` wykazał problemy z odzyskiwaniem,
wyścigiem zamknięcia i wiarygodnością pomiarów. Poprawki mają testy regresji.
Po kolejnych zmianach przeprowadzono dodatkowe przeglądy i [próby na
Podmanie](fullmag-dev-storage-qualification.md). Wcześniejsze negatywne
próby pozostają w historii. Macierz uwzględnia późniejsze pomiary.
Stan wielodniowej obserwacji oraz kwalifikacja wydania są odrębne.

| Próba | Stan na Podmanie | Dowód i ograniczenie |
|---|---|---|
| T01 | PASS | [Próba C](#t01-na-podmanie-po-naprawie-inicjalizacji) przed wdrożeniem rezerwacji. Jedna publikacja, 10 trafień, bez zmiany ID i wzrostu bloków. |
| T02 | PASS | W B jeden producent udostępnił kwalifikowany pakiet 6 426 558 412 B. Dwie inne grupy odtworzyły go po wspólnej barierze. Sprawdzono osobne porty, dowody i miejsca zapisu. Pakiet utworzono przed próbą. |
| T03 | PASS | Trzy przebiegi z trzema niezależnymi kluczami i procesami rustc. Czas wspólny 342,37 ms, 77,07 ms i 158,90 ms. Odłączenie jednej grupy bez restartu pozostałych. Ograniczony ładunek testowy. |
| T04 | PASS | Dwa obrazy, dziesięć zmian wejść i rzeczywisty restart po pełnym `git add` bez ponownego make. ID, pochodzenie, wersja w API i bloki obu pakietów pozostały zgodne. Wyjątek tylko dla lokalnego DEV w obrębie tego samego commita. Obrazy miały tę samą wersję rustc. |
| T05 | PASS | Na testowych generacjach A–E po przerwaniu procesu pozostały D i rollback C. A i B wycofano. |
| T06 | PASS | Inna grupa odtworzyła pakiet z referencji po wycofaniu wpisu. Po ukryciu drugiego indeksu nastąpiło chybienie bez dowodu producenta. Po jego przywróceniu identyczny inode 1793271 i niezmienione SHA rollbacku. |
| T07 | PASS | W kontrolowanych grupach B potwierdzono obcą i zatrzymaną usługę, inicjalizator, skaner TestLaba, zmianę mountu i gniazda. Bez zwolnienia blokady przed odłączeniem. Test skanera nie obejmował serwera TestLab. |
| T08 | PASS | 451 przerwań na wolumenie, 14 granic zamknięcia, 8 przerwań Git, 6 przy rzeczywistych usługach testowych i 2 na sieciach. Dwie niejednoznaczne operacje nadal zablokowane zgodnie z kontraktem. |
| T09 | PASS | Trzy grupy na osobnym dzienniku. Rzeczywista śmierć producenta, odtworzenie i FIFO. Pojemność, ENOSPC oraz wyczerpanie inode symulowane. |
| T10 | PASS | Rzeczywisty Solve FDM CPU, kroki 23–25 obejmują GC i QA w odizolowanym magazynie. 1000 kroków, zakończenie, stałe ID i czasy startu. |
| T11 | PASS | Katalog pozostał zablokowany jako `namespace-present`, obca historia jako `unresolved-history`. Brak dodatkowego control. |
| T12 | PASS | Różne obrazy i czytniki otworzyły nawzajem swoje testowe generacje przed migracją i po powrocie. Oba GC wykonane w B. |
| T13 | PASS | Projekt, Zarr i zapisane wartości FEM odczytane. Po wymianie usług ta sama sesja zakończonego FDM GPU i 10 kroków bez Solve. Próba dotyczy wznowienia obserwacji. Odrębne ograniczenia checkpointu i kwalifikacji naukowej opisano wyżej. |
| T14 | PASS | W odizolowanym A wykonano 50 cykli z 282 testami równoległymi. Brak niewyjaśnionych bajtów w badanym magazynie. Osobno ujęto ślad blokad i archiwum. Użyto kontrolowanego ładunku. |
| T15 | PASS | 720 par na czterech realizacjach, 360 par HMR, 14 400 żądań API, 360 par pracy trzech agentów. Dodatkowe 240 par FEM CPU potwierdziło progi dla jednej kontroli na przebieg. Skan co 100 ms odrzucono. Oba wcześniejsze błędy GPU usunięto i sprawdzono z GC oraz bez. |
| T16 | PASS | Dwukrotne dodanie i wycofanie wyłącznie własnego testowego tagu przy trzech użytkownikach obrazu. Zachowane oryginalne tagi, ID i odpowiedzi usług. |

### Stan po ponownym badaniu T04 i T15

[Metoda i wyniki](fullmag-dev-storage-qualification.md) obejmują
próby odtworzenia błędów, kontrolę sugestii z przeglądu, wyniki GPU i CPU
oraz granice testu GC w trybie podglądu. Nie usuwano historycznych
danych, aby spełnić progi wydajności lub rozmiaru.

Dnia 31 grudnia uaktualniono czytnik do lokalnego commita
`b7f153e65dadb9287cd56defbe3745d67e4f798d`. Usługa działa z przypiętej
kopii poza checkoutem. Sprawdzenie po przeładowaniu zwróciło 0.
SHA-256 dnia 0 pozostał równy
`b49161fb0dc115ab9edede57ed70d64737213623188669a3095307a9d9d6a228`.
Nie przeliczamy wstecz nieznanych właścicieli. Bieżące obserwacje rozróżniają
bezpośrednie podmontowanie katalogu grupy i dostęp do całego wolumenu.
Niestabilny odczyt może zostać ponowiony po 5 s i 15 s w tej samej dobie.
Pierwsze ponowienie dotyczy niestabilności skanu, nie nieznanego właściciela.
Harmonogram pozostał aktywny. Koniec okna przypada 13 stycznia 2027
o 19.09.46 UTC. Do decyzji o wdrożeniu potrzebny jest jeszcze przegląd
jakości próbek i dwóch nieustalonych właścicieli.

## Jak powtórzyć odczyt

Z właściwego zarejestrowanego worktree z konfiguracją rootless Podman w
głównym checkoutcie należy najpierw sprawdzić wynik konfiguracji. Poniższe
odczyty nie inicjalizują brakującego wolumenu.

```sh
python3 -B scripts/setup_docker.py --check
just docker-storage-inventory fast control
just docker-storage-inventory deep packages
just docker-storage-inventory deep layers
just docker-storage-inventory deep pnpm
just docker-package-metrics "$COMPOSE_PROJECT"
just worktree-gc
just docker-cache-trim
```

`COMPOSE_PROJECT` oznacza sprawdzoną nazwę grupy. Nowa próba wymaga
własnego portu, właściwego celu CUDA i recept opisanych w
[przewodniku](../guides/docker-volume-development.md).
Przy rozbieżności ID, mountów, właściciela, konfiguracji lub stanów lease
należy zachować oba pokolenia oraz dowody i wyjaśnić przyczynę.
[Zasady retencji](../guides/shared-build-storage.md) rozdzielają inicjalizację
metadanych, próbę prywatną, retencję i wycofanie grupy.

Do kwalifikacji na współdzielonym Podmanie służy
[tryb podglądu wspólnego GC](../guides/shared-build-storage.md#próba-automatycznej-retencji-bez-odpinania-wspólnych-pakietów).
Steruje on wyłącznie wspólną częścią retencji. Prywatne operacje grupy
i jej publikacja nadal działają. Przy braku blokady lub katalogu sam
podgląd nie inicjalizuje magazynu.

## Punkty kontrolne implementacji

Lokalne commity powstały w izolowanym worktree. Publikacja przez interfejs GitHub
przy braku poświadczeń lokalnego push nadaje commitom nowe identyfikatory.
Przed aktualizacją gałęzi porównano identyfikatory drzew Git. Linki wskazują
odpowiadające zmiany w PR. Wiersze opisują zakres testu fragmentu.
Status całego etapu wynika z powyższej macierzy.

| Lokalny commit | GitHub | Zakres i kontrola |
|---|---|---|
| `c70932b33c9ea0ea8f26f7d0ed7c00f743cb7a13` | [`7c6ddb5f7db4`](https://github.com/MateuszZelent/fullmag/commit/7c6ddb5f7db446eb37e59e80530dfb76f56964d2) | P0–P4 · masterplan, przegląd tekstu i struktury |
| `0adca9c29674be327391c8eb68e499097311a013` | [`94933276ebb3`](https://github.com/MateuszZelent/fullmag/commit/94933276ebb3bd726e86b58043e4c7382345b31c) | P0.0 · blokady GC i ochrona control, testy cyklu worktree |
| `0e757b7d77ec21954fe2ee50ceb42acfe66c366e` | [`b74760ec31e5`](https://github.com/MateuszZelent/fullmag/commit/b74760ec31e58c12d3a108ee18df0bb0bb61ef0d) | P1.1 · metryki ELF i dowiązań, testy parsera |
| `4d37a807310e9eed41b8b4d2cc62d228854b0b3c` | [`5c3cc2c21d90`](https://github.com/MateuszZelent/fullmag/commit/5c3cc2c21d90c8983df3fbef25b6c793190298e3) | P0.0 · wyłączenie autonomicznego GC w TestLabie, testy provisionera |
| `d95c7a7068d2bfbb3d252491e33ece55874227b4` | [`a28bc30565d7`](https://github.com/MateuszZelent/fullmag/commit/a28bc30565d799e8ae519a076db830743f72b171) | P0.1 · przypięcie silnika, testy adaptera i deklaracji mountów |
| `62423afdc76ce5d45f545d3bf59cedbdaf338fc0` | [`c4aa1047ab04`](https://github.com/MateuszZelent/fullmag/commit/c4aa1047ab04ccb79be71fcbd91744964288915d) | P0.2 · spis fizyczny i pakiet, testy skanera i pomiar Podmana |
| `37b00d18ae2145d809c41ae3b037c756f3704bb3` | [`ccd2ee57d4d1`](https://github.com/MateuszZelent/fullmag/commit/ccd2ee57d4d1ef3015b36a7205d5f94c8968e55d) | P1.2 · profil linkera, testy bramki kwalifikacji |
| `b9a674fe212f5850a4a4dbb3fa3c8d3c67b8269c` | [`145f2192ab07`](https://github.com/MateuszZelent/fullmag/commit/145f2192ab07f107094ddb1f70a986417b98deb8) | P4.1 · rejestr zapisujących i testy lease |
| `2d873eaba3add4803a25329f8285512330e9cfd1` | [`d4f5706cd8a8`](https://github.com/MateuszZelent/fullmag/commit/d4f5706cd8a8b8f7bc866c7e45457b279a9bdbeb) | P0.4 · manifest wycofywania, testy awarii i wznowień |
| `5deec48a93fbc94854484ea52a204095b244b05f` | [`af72a11c3e61`](https://github.com/MateuszZelent/fullmag/commit/af72a11c3e613056998f713754feb4cce16eb123) | P0.1 · przygotowanie obrazu, rzeczywisty build Podmana |
| `cadca598a06b06bdc93fdddc470bcd6bf77ac1a7` | [`ab920c831c41`](https://github.com/MateuszZelent/fullmag/commit/ab920c831c41216094202e0523b4f64cd376d19c) | P3.5 · zamknięcie starych dróg czyszczenia w TestLabie, testy portalu |
| `e20dbf3074c5d06583fc381af053273f6a0ffa08` | [`e6967473d4f4`](https://github.com/MateuszZelent/fullmag/commit/e6967473d4f4898e7d52b764d2255ecefe3e6fe2) | P0.4 · historia rejestracji, testy resolvera |
| `9f483dd8b39200fc59ec4d9a34eff8cb6706f31d` | [`324396f235b2`](https://github.com/MateuszZelent/fullmag/commit/324396f235b2d5ae1345e54d18a17dfcdf686c7a) | P1.1 · eksperyment na prywatnej kopii, testy izolacji |
| `d684481752c0cf94eb9bbe87f5fdc0ad70f03f8f` | [`d72c09feb598`](https://github.com/MateuszZelent/fullmag/commit/d72c09feb598bb2d0b72ba18ec9c36133c19f453) | P0.1 · obsługa CDI, cgroups i mountów, testy hosta i start Podmana |
| `8effde06b6181b2f8cb9ca20d2bd6d9287b24e46` | [`e47a202da12c`](https://github.com/MateuszZelent/fullmag/commit/e47a202da12c2a3ffc2e5ed3462e3cdf35240d0e) | P4.2 · target QA, testy rozdzielenia środowisk Cargo |
| `022b129ea94ebc378bd168cc7b1f78518b217fa6` | [`8c4fd0b4316d`](https://github.com/MateuszZelent/fullmag/commit/8c4fd0b4316d39a6d3452ef47f112d79459a8648) | P0.3 · ID usług i wyciszenie, testy zamykania |
| `6d5f01e85ca7ba926836f663a0def07dfce432ea` | [`9cc780bdd825`](https://github.com/MateuszZelent/fullmag/commit/9cc780bdd825160c553bc4ce743cfad83097bf82) | P2.4 · pliki tylko do odczytu, testy zmian liczby dowiązań |
| `bdbf149175be35a68d35746011b6486bcd77ba06` | [`04037f0d6cbf`](https://github.com/MateuszZelent/fullmag/commit/04037f0d6cbf3ba066afcd7998ccbe681d4184d8) | P0.1 · walidacja mountów dla testów i generatora, testy kontrolera |
| `e825c7f5a94d78146a76b9a4274840b4bcf29d2c` | [`f3572287eeff`](https://github.com/MateuszZelent/fullmag/commit/f3572287eeff00b626768a81e0d657ae9a0dde3c) | P4.4 · generacje MTJ, testy zachowania dowodów |
| `eae5860d6bda58b66ee01c70457b9e762a92fb48` | [`81fe4048290d`](https://github.com/MateuszZelent/fullmag/commit/81fe4048290d5a0db8706dfda35959fdfe99e7ad) | P1.3 · aliasy bibliotek, testy SONAME i blokady publikacji |
| `c3dc1b13680af967be4ecfcfd83fd599ad662e38` | [`c1e72d9caf55`](https://github.com/MateuszZelent/fullmag/commit/c1e72d9caf55ba290acd8599823dc5edd0a7c2b9) | P3.1 · ponowienia i status pracy, testy workera oraz klienta |
| `f918cd6b378a3590db055c9df0e2508d32be25ef` | [`a3ed58b21a4d`](https://github.com/MateuszZelent/fullmag/commit/a3ed58b21a4dfdf1b6cffc0a6a4e504612da928f) | P2.2 i P3.2 · indeks i małe partie GC, testy równoległego dostępu |
| `e0e2a1544d6e47a116cba95bc3d9a496c62788d8` | [`634b35ea4da8`](https://github.com/MateuszZelent/fullmag/commit/634b35ea4da8c81803093b79522308f02ab1be9a) | P2.3 · porównanie wejść, testy pochodzenia i zapis obserwacji w Podmanie |
| `56da3a84d9874cc225ed3663ff7b4e764dbaae24` | [`86b256300074`](https://github.com/MateuszZelent/fullmag/commit/86b25630007404e61c2112eec62790d8c517add8) | P4.2 · RKKY i MTJ, testy izolacji zadań QA |
| `fcf870c271083ab01d306a50b84ba3421374f315` | [`43423bc7f325`](https://github.com/MateuszZelent/fullmag/commit/43423bc7f32509f724adc801d44c6691d93f1882) | P2.1 · opcjonalny katalog obrazów, testy producenta i odczyt starego obrazu |
| `4228cffb3a89529f4deec03a26f624127c58290b` | [`fa5d1bf5d2b9`](https://github.com/MateuszZelent/fullmag/commit/fa5d1bf5d2b9ad49ef690ad38325f3e8508b591e) | P3.5 · wtórne tagi i frontend, testy powiązań obrazu |
| `5d7c13464fe24bfdba5d96cefb25e8fdbc59f86f` | [`aaa640c58ded`](https://github.com/MateuszZelent/fullmag/commit/aaa640c58dedea5a67a72c0a30866c339351c168) | P3.3 · rezerwacje, test konkurencji trzech procesów |
| `ee6e15c7f09a4946e6c989a092a0087c4e7d36bb` | [`6d4ad4cee2d5`](https://github.com/MateuszZelent/fullmag/commit/6d4ad4cee2d5518aa8460cf32cdae4c7def561ed) | P3.5 · poprawki portalu i izolacji atrap po wynikach CI |
| `2c7f664b163f4ed857aea44753796861e685fce3` | [`c82fffa4bb45`](https://github.com/MateuszZelent/fullmag/commit/c82fffa4bb45d358bc95ea67661af0c191f12094) | P1.1 · identyfikacja pomiaru, testy kontrolera w zdrowym backendzie |
| `5fd7f45948ca915e4b1f14581fed5a76c1e75e4a` | [`33f3ca773b09`](https://github.com/MateuszZelent/fullmag/commit/33f3ca773b09530c26fa869fbbe3977e1ed58be2) | P4.4 · ochrona eksportów i testy pochodzenia wyników |
| `8e9664fa6d3cce81167ffcbc3df46630eadd6e7a` | [`a7961207085d`](https://github.com/MateuszZelent/fullmag/commit/a7961207085d0a9892dd0608ebc4297534c2a646) | P4.3 · dowody frontendu i potwierdzanie zakończenia, testy klienta QA |
| `bf504e902f0e551d7fd279f44551e874fb3182be` | [`15936bd91363`](https://github.com/MateuszZelent/fullmag/commit/15936bd9136344ce3f9f7937d180f5d66203bb43) | P4.3 · ponowne użycie zależności, testy klucza instalacji |
| `f62f66beabdbef134fd73fb7e821f91159c9421e` | [`1926382df69d`](https://github.com/MateuszZelent/fullmag/commit/1926382df69d38fff9dbd0c8489b5ea6aba7a01c) | P3.4 · obserwacja wolnego miejsca, testy liczników i zasięgu |
| `159a3a51b9c9c3b277affd914b53edc45ba0a9b3` | [`2c899b1ff3af`](https://github.com/MateuszZelent/fullmag/commit/2c899b1ff3afdbb2a9fe934f0b3eae81472eadf2) | P4.1 · dobór testów CI, weryfikacja skryptu i zmian objętych TestLabem |
| `79e957fa4582be5d21f43345a71e41f7a270f778` | [`9449cabf6ebf`](https://github.com/MateuszZelent/fullmag/commit/9449cabf6ebf93d70ccafd1554946d0660df85c4) | P0.5 · porównanie dowodów control i ledger, testy zachowania danych |
| `17a4ecdd5097072bc4f53ef4a3c0d508e22bdedd` | [`47ec0d62de30`](https://github.com/MateuszZelent/fullmag/commit/47ec0d62de30d48e766cf05f73e53c2cdb713e34) | P4.4 · izolacja generatora, testy podmiany katalogu |
| `3db1ef419876ff14dde9fb2eafbbddb532704544` | [`af872aec19d7`](https://github.com/MateuszZelent/fullmag/commit/af872aec19d78473163094f422d99bfcd8902514) | P4.4 · potwierdzenia GSG, testy integralności danych siatki |
| `c417c4cbdeba340e58cd9b3fbb2eef9f28aa4ed0` | [`078a7e1988a5`](https://github.com/MateuszZelent/fullmag/commit/078a7e1988a58bfb565e7727da34087a030c47b6) | P4.4 · ponowna kontrola dowodów przeglądarki, testy Node i Pythona |
| `b7106a01c6473ee6881881b04b6c72e6140b2369` | [`d6de2506e54f`](https://github.com/MateuszZelent/fullmag/commit/d6de2506e54fdcad74606ab2eae327d6a12d341c) | P4.4 · dowody BORIS, testy integralności potwierdzeń |
| `dfec086203181e493a26dca5b4914a4e4713b186` | [`ef9631befe2d`](https://github.com/MateuszZelent/fullmag/commit/ef9631befe2d083adb82cd1935a9df4d1415d33f) | P3.5 · spis tagów Podmana, testy i próba bez modyfikacji |
| `8168d6eb6275f588177162dce0c8bf947816a9e3` | [`c51b71b2876c`](https://github.com/MateuszZelent/fullmag/commit/c51b71b2876c0a6c0167e95d15d2e28f05c685db) | P2.4 i P4.2 · kontrola bibliotek FEM, 4 testy Rust w Podmanie |
| `bca7dfff4c28642f007bce553e957cfea898506f` | [`8d55808a23d3`](https://github.com/MateuszZelent/fullmag/commit/8d55808a23d36e135022729fa662b16aceefa0eb) | P1.1 · odczyt ścieżek przez readelf, testy eksperymentów |
| `1c36250868c7b6b92886bd18ca3ec8c9171fb6ae` | [`e4a421073538`](https://github.com/MateuszZelent/fullmag/commit/e4a421073538416b6cecd2ed1f244af4532b91da) | P0.1 · potwierdzenie podkatalogów, kontrolowane zatrzymanie Podmana |
| `f6f8228dc159096fa3ada0787db4bf52a01d9373` | [`544c26d00528`](https://github.com/MateuszZelent/fullmag/commit/544c26d0052806ef23d574a0dd39ff5c7ff90ab9) | P2.1 · zgodność wejść i CDI, testy oraz drugie uruchomienie usług |
| `f1766096dec59d9d76dd778ffb3a1e92a23039f8` | [`9d3ea11742a3`](https://github.com/MateuszZelent/fullmag/commit/9d3ea11742a3034778c5a5c1334317c3eca414ca) | P0.2 · spis pnpm, testy subpath i pomiar przez frontend |
| `8820b188077a43f681af5258b11e537591c8aa13` | [`ae16422fdc4c`](https://github.com/MateuszZelent/fullmag/commit/ae16422fdc4c4bab62d88be36937da614fed7110) | P4.1 · potwierdzenie kodu zakończenia gościa, testy utraty połączenia |
| `b518e4a540e8e9658f8c8787f6e18649c80158f6` | [`dacb20b979fd`](https://github.com/MateuszZelent/fullmag/commit/dacb20b979fd9a6fcfc2e7b032df2d82ebf03cb5) | P0.2 · koszt grup, testy dowiązań i spis na Podmanie |
| `2c641599460b44fad2c67c7f31598ecb70be0ffb` | [`dd19474fa8ff`](https://github.com/MateuszZelent/fullmag/commit/dd19474fa8ff30410c554c74bc9a7957d37c16f2) | P3.1 · właściciel maintenance-v1, testy współbieżności inicjalizatora |
| `7fd2338d12bc31b88cd2d7c0269e0e79bb23110f` | [`da1662b5030c`](https://github.com/MateuszZelent/fullmag/commit/da1662b5030c9a588df108aedb96e552306e7938) | P0.1 · przypięcie obserwatora, wznowienie prawdziwej próby po utracie klienta |
| `20dbba6b8a7eda5f1dc71b09836a5a907421a92d` | [`4eaee1b993d3`](https://github.com/MateuszZelent/fullmag/commit/4eaee1b993d35e572a4358249efd9d7163ce1e04) | P3.1 · przygotowanie katalogu działającej grupy, pomyślna ręczna retencja |
| `6740af5b5603333865f3d77f99243f8331f236eb` | [`823e578583c6`](https://github.com/MateuszZelent/fullmag/commit/823e578583c6a8cc5b191b87a16b3f7d62559b42) | P0.2 · status automatycznej retencji, testy sanitacji i pomiar na ośmiu wolumenach |
| `ca40c733d54d049e40049b70a840f5671270c558` | [`b7b5460014d3`](https://github.com/MateuszZelent/fullmag/commit/b7b5460014d34e08f997dbb506073c9e0f18a61f) | P3.2 · 50 syntetycznych cykli, test salda bloków i sąsiedniego konsumenta |
| `1fb077fd76b79891e596bc22cfd7548ac9ec9013` | [`d7e345327b9b`](https://github.com/MateuszZelent/fullmag/commit/d7e345327b9bd4201231c29e5c5a4ede618dc4b4) | P1.1 · kompletność DWARF na kopii, testy strumienia i osobne próby bazowa oraz zlib w Podmanie |
| `260bb80ca477a992faa08578fc0a60743e0c44ba` | [`d0872dbecb55`](https://github.com/MateuszZelent/fullmag/commit/d0872dbecb553301f90956db30aad6e143ec512a) | Dokumentacja pomiarów, przegląd odsyłaczy i recept |
| `127ac3edb89ea22662cdd2f4c41af282be4d4382` | [`d8634a83c212`](https://github.com/MateuszZelent/fullmag/commit/d8634a83c2120fdfeec6812ddf8f88ae28fc74c7) | P0.1 i P0.4 · wznowienie przed planem, testy kontrolera oraz odczyt na Podmanie |
| `31b5f5fbb62041b291713b113fdb8329f4daa7eb` | [`6830e04e53a9`](https://github.com/MateuszZelent/fullmag/commit/6830e04e53a998e2eaa5b58cda33564f2e2d47c0) | P0.2 · spis obrazów i SizeRw, testy i pomiar 12 usług Podmana |
| `b5223d33d6ca81f67ae46b2916fb664fec86e43e` | [`0214799b2e27`](https://github.com/MateuszZelent/fullmag/commit/0214799b2e27adcb0a9c650abbca10ddb2404e40) | P0.0 · reguły CI dla TestLaba i spisu, testy wyboru bramek |
| `4cc2f14c1d636979550a0d374603a3601bb1d581` | [`97d523434c87`](https://github.com/MateuszZelent/fullmag/commit/97d523434c87e9ddd2c67f12dd3cabf38118ef4f) | P0.2 · właściciele historyczni i konsumenci control, testy i zgodne odczyty pakietów Podmana |
| `243af90d6bee43e59f94d41e2c68c09ac65ad100` | [`3483d063523f`](https://github.com/MateuszZelent/fullmag/commit/3483d063523fbfa98aeac47934f422e857a24b9f) | P3.4 · miejsce i inode dla samego zatrzymania, 182 polecenia i odczyt potwierdzenia na Podmanie |
| `54417e82d9e7db64eff811d139cc723d0d83aa99` | [`2b1b60d9d4da`](https://github.com/MateuszZelent/fullmag/commit/2b1b60d9d4da205526a241562f13cf1b1bde8524) | P3.4 · pomiar graphRoot przed pobraniem i budowaniem, 192 testy i próby odczytu Podmana |
| `c104cf6e7af0cab14b268ad5afd467055d3efc63` | [`3a5a217fb681`](https://github.com/MateuszZelent/fullmag/commit/3a5a217fb681017573f2f1c5814ceb7f616d0fcf) | P3.5 · kontrola miejsca dla slotów TestLaba, 54 testy Python, 4 Node oraz odczyt na hoście |
| `9c86b5ee0640cc061d7d562f0a3dd8999ca738e1` | [`51f997a14486`](https://github.com/MateuszZelent/fullmag/commit/51f997a144862d82a68d1658654372e93a7bb4a6) | P0.1 i P3.5 · gniazdo i sesja spisu TestLaba, kontrola stanu silnika, 47 testów Python i 20 Node |
| `9966ceb120d1e3909d60489f8ae9eede343028cb` | [`cb2ec5b153f6`](https://github.com/MateuszZelent/fullmag/commit/cb2ec5b153f6fa47874aa6078e898d5bca30cb3b) | P0.1 · oddzielenie testów MicroLaba i odzyskiwania frontendu od wykrywania silnika, 29 testów |
| `f45bc7a75f632e8ad856155caa201ea7be1b37a3` | [`b17dd66ac6dd`](https://github.com/MateuszZelent/fullmag/commit/b17dd66ac6dde3edc4403cf29c31257d448060ab) | P3.2 · podgląd GC, 182 polecenia, kontrola ustawienia przed odtworzeniem, T01 na Podmanie |
| `8a3d462701c23bf32aa97e9e0025beb03f7d2ab4` | [`89dc97e5ade2`](https://github.com/MateuszZelent/fullmag/commit/89dc97e5ade27496f90e58f38cffcfa5f93bae51) | Przydziały na Podmanie, odczyt dziennika na dwóch magazynach. |
| `ec3cc15873841e6bc31444a4f74e0fbf2dbea710` | [`fd58a50fbf22`](https://github.com/MateuszZelent/fullmag/commit/fd58a50fbf227b491502ed5fc33dc732133cbff7) | Uruchomienie obserwacji i odczyt dnia 0. |
| `7b99ff673d5f8643c1d084427ff2a2162150a596` | [`737820936ce6`](https://github.com/MateuszZelent/fullmag/commit/737820936ce63f30dccde676f836ebb316cd419c) | Odzyskiwanie potwierdzonego terminala przez następcę. Test zgodności grupy i magazynu. |
| `d8aefeb220279f203cf0f97b7a86c74a78d033fa` | [`646669a36a6b`](https://github.com/MateuszZelent/fullmag/commit/646669a36a6b13c5994b58d99b54c8b9fab8289d) | Ponowna kontrola wolnego miejsca przed uruchomieniem usług. |
| `f50f06f5406ae6bb73d6fa228e7759bc9dca96c7` | [`35e1e0f75fbc`](https://github.com/MateuszZelent/fullmag/commit/35e1e0f75fbc18a0f5c1857fb522cd65d0334fe8) | Odrębne 16 GiB dla próby prywatnej kopii. Test niskiego stanu miejsca. |
| `6594d7df3351d3bc1bbd040052744e59ddbbeb9c` | [`af1919057490`](https://github.com/MateuszZelent/fullmag/commit/af19190574908edcdcbb15d62d6924f97f35b98e) | Pierwszy przebieg T02–T16 i seria 50 cykli na osobnym magazynie. |
| `c584b22558621f9a34a2bce57f49e8c5df9a187d` | [`f3222ff6cb2c`](https://github.com/MateuszZelent/fullmag/commit/f3222ff6cb2c0b51ed973be0a9475bba381a6477) | Wcześniejsze odroczenie podglądu przy aktywnym czytniku. Próba 30 par. |
| `93e45638894925e91b47bda1f92b1a0311695401` | [`a404662a93ea`](https://github.com/MateuszZelent/fullmag/commit/a404662a93eace090b8872d416357bc451e5cd75) | Testy zabicia oczekującego klienta, utraty odczytu i wejścia z QA. |
| `eb7ae11627a7c56e2fb669e6fcc8ddf6576f9edc` | [`3dba307dea4e`](https://github.com/MateuszZelent/fullmag/commit/3dba307dea4ed9efacd37d97258c61ca2bd35a80) | Dziennik odpięcia GC, 57 testów pakietów i odzyskiwania. |
| `a01e3a5e193a9ea29638c0ff36571ce54b8c7288` | [`e96c5c1d6afb`](https://github.com/MateuszZelent/fullmag/commit/e96c5c1d6afbe1c6e6a35faa6cff421fff6f25a2) | Utrata referencji po restore i zabezpieczenie dowodu pochodzenia. |
| `2541a290214cbefeeef23d3003f544ef63f407f7` | [`8e47424722e5`](https://github.com/MateuszZelent/fullmag/commit/8e47424722e5812d6fee6894770a7cbe35e03d02) | Testy wznowienia publikacji próbki i kontroli czasu. Próba usługi zakończona kodem 0. |
| `94bc4dbdca380e02314fe2b21dd4c1699c171fb5` | [`6d5cd3af594d`](https://github.com/MateuszZelent/fullmag/commit/6d5cd3af594dc60327632f1ceacfbf2cf3d80408) | Weryfikacja modułów helpera i ochrona Cargo. 187 zaliczonych, 1 pominięty. |
| `32172fbbd5968f57d89aab5f36d8b6ffe690d7bf` | [`ff3a64bc61d8`](https://github.com/MateuszZelent/fullmag/commit/ff3a64bc61d826be4c3165d5ccb4fdd46e78c2ce) | Wspólna blokada z zamknięciem i sygnały klienta. 138 zaliczonych, 1 pominięty. |
| `548deda9b3928d4fe8c4d0c42d88f18c01cf9e16` | [`4d42b6406c5b`](https://github.com/MateuszZelent/fullmag/commit/4d42b6406c5b65c1d6104afba9da0e0ca4d713f6) | Kontrola pobrania obrazu i utraty klienta. 77 testów oraz odczyt przypiętego digestu. |
| `8817130155a81e910ff1092edd2bc128aae444cc` | [`2b4c13cfbecf`](https://github.com/MateuszZelent/fullmag/commit/2b4c13cfbecf978feabaacf8c3c0594144ed9727) | Wymagany rzeczywisty skan w czasie QA. 190 testów w Podmanie. |
| `5b087a6406c4c7052fe2168475b5b0e878c4807c` | [`4b0cee4b7232`](https://github.com/MateuszZelent/fullmag/commit/4b0cee4b72324cc20dcba58d6fb66adcb0ad3354) | Wycena bloków QA i ochrona historii. 116 testów. |
| `2f3fd06b59a36a412af4c21d74f8a9706a3a33c5` | [`65f59fa59a99`](https://github.com/MateuszZelent/fullmag/commit/65f59fa59a990b13c38ebe9277c322369aba9951) | Osobny proces o priorytecie workera. Pomiar 30 par. |
| `ce2913908b7399b3634a53be5c68d17f8c80e448` | [`7780f52634fc`](https://github.com/MateuszZelent/fullmag/commit/7780f52634fcddce45233408dbf203a3ed2c2bfe) | Rozszerzony pomiar 120 par. 190 testów w Podmanie. |
| `f8fda6997095db3b5d052c283bae1a1b62f98cda` | [`5e77c14264a3`](https://github.com/MateuszZelent/fullmag/commit/5e77c14264a315a1b10ea3552924ec6a1c357d87) | Raport przydziałów, prób i początku obserwacji. Kontrola odsyłaczy i tabel. |
| `896437bd2aecaaa9707ec765337cdbcbb7c3e4ea` | [`811c88e14e5a`](https://github.com/MateuszZelent/fullmag/commit/811c88e14e5a67c30ff65f372c6723b5ca2bcdde) | Włączenie czterech równoległych commitów PR. Przeszły 264 testy. |
| `4083dcf8e4cd32f4c45aee0d4455af8380032023` | [`bb66b05ebdea`](https://github.com/MateuszZelent/fullmag/commit/bb66b05ebdeaf61c652c6a5507ef670f76fa3744) | Wspólny odczyt blokady przez frontend i backend. Test z rzeczywistym flock. |
| `39fcd7cbaff5ecdf3ae68213939c4a78952cd7a9` | [`324370ec8644`](https://github.com/MateuszZelent/fullmag/commit/324370ec8644060aeb6dae9daaa919f5d6c4c71d) | Rezerwacje frontendu i odzyskanie po zapisie wyniku. 97 testów. |
| `957b32a4f27c5f53ddd17e10e2c9ee8d5be5239d` | [`1d1c9406c00f`](https://github.com/MateuszZelent/fullmag/commit/1d1c9406c00fd41c293cdaf096f42beff0f4260a) | Weryfikacja potwierdzeń przy wznawianiu. 62 testy z przypadkiem starej rewizji. |
| `6ea2b4ab7857d4b1cea4078cdec77e8ff3327a54` | [`3e344b77b7ae`](https://github.com/MateuszZelent/fullmag/commit/3e344b77b7ae9af1b32a9c1365e109e12f657353) | Wznowienie przed publikacją dziennika GC, dowód producenta i kontrola ctime. 74 testy. |
| `5393870f5fd77c2685e83e5f07fb7716ff2e0634` | [`25d45fc25ccf`](https://github.com/MateuszZelent/fullmag/commit/25d45fc25ccfe5b55f46f61c2aa422a2cacbaeb4) | Odmowa bez dowodu producenta i potwierdzony rollback. 200 testów oraz 50 cykli. |
| `b4c5822b771d25c83333b7effd903dd9b80786fa` | [`6fcd096a2142`](https://github.com/MateuszZelent/fullmag/commit/6fcd096a21420da33ff9ad465cef36e4be9d6d8c) | Odczyt pięciu rekordów i danych FEM między grupami. 201 testów w Podmanie. |
| `12a22f97036ddaad8255c41e64ef4c7d85ad5ba3` | [`5d3e92d0117a`](https://github.com/MateuszZelent/fullmag/commit/5d3e92d0117a48e4ca2f576511a25b4aa378a224) | Druga seria testów Podmana, bilans i macierz wyników. Zweryfikowane odnośniki i tabele. |
| `d2bd02655ab0557063e19f1a6991ca44c696c235` | [`7dc0c83953d1`](https://github.com/MateuszZelent/fullmag/commit/7dc0c83953d1e9de0a2be877756c306595807a3b) | Odzyskiwanie rezerwacji i rozpoznawanie stałego ID instalacji Podmana. 121 testów i odczyt na hoście. |
| `156e7b769dd608d6f484949ddb25fef0e052e03e` | [`29cbd23516bb`](https://github.com/MateuszZelent/fullmag/commit/29cbd23516bbaf29dc948f939c5bba137642d035) | Uwzględnienie zmian z PR dla natywnego Linuxa i przydziału przed uruchomieniem frontendu. 128 testów. |
| `c3e86a3d77c2c45d1f31daecc933dd201233ef8d` | [`c99ed4eec80f`](https://github.com/MateuszZelent/fullmag/commit/c99ed4eec80f61b133ffe2fcb7d016dfc5d4a140) | Jawna klasyfikacja 83 faz i szacunek wielkości kopii sesji. 203 testy Podmana. |
| `18fb0ab27a0b604ae3170beb0cf215d4070fe74d` | [`9126fce9186d`](https://github.com/MateuszZelent/fullmag/commit/9126fce9186dcde6e50d14efc67a7460225c6bf9) | Sprawdzenie podkatalogów przeglądarkowej grupy QA w obu interfejsach silnika. 104 testy i kontrola mountów. |
| `bb43c566e841453aff7fec7428ac696aed1c4bc1` | [`5bd5f9cac755`](https://github.com/MateuszZelent/fullmag/commit/5bd5f9cac755af64471dfd50b0251c824e27e22a) | Rezerwacja 32 GiB i dowód zakończenia gościa dla testów w backendzie i offline. 208 testów Podmana. |
| `05b7a1f10a9ec001a692f97812e8aced134285df` | [`dc01ff064719`](https://github.com/MateuszZelent/fullmag/commit/dc01ff06471944d517ec98a4a491b35bfa3ba64a) | Zarządzane zakresy storage-p0 do storage-p4 i storage-lifecycle. 94 testy uruchamiania i rejestru zapisów. |
| `ccd833498a2ad6e12485995154f83b1f277379d2` | [`3ab64a58166e`](https://github.com/MateuszZelent/fullmag/commit/3ab64a58166e126c4647a63338a85a5957e61070) | Druga seria macierzy T01–T16 i opis kontroli rezerwacji. Sprawdzono odnośniki i tabele. |
| `fb1e7c06d40a8ea600cd056b58f087dce1c3a8a3` | [`e07478e8f159`](https://github.com/MateuszZelent/fullmag/commit/e07478e8f15919fa67bd28d5b9e9317807870f47) | Spis Buildah i wspólny budżet w CLI. 104 testy, odczyt 82 kontenerów Buildah w trakcie budowy. |
| `34e982e61396470cdfabf022f86ddabaeeb3f9ea` | [`2fe725e705f7`](https://github.com/MateuszZelent/fullmag/commit/2fe725e705f706cc9c4537e1c4676b956480a16a) | Hostowy odpowiednik UID 65532 w rootless Podmanie. 139 testów i odczyt ACL na ext4. |
| `f41c94c462cb646087dcdcea584532859117c4b5` | [`fc54d165c6db`](https://github.com/MateuszZelent/fullmag/commit/fc54d165c6db9ab4c2c54b7fde2c19dc3cc1085d) | Odrębny zapis odmowy przydziału frontendu i podwójna walidacja pomocnika. 202 testy i próba w B. |
| `0870fbf604d2eac78cb880205efa99f7e6630bad` | [`f6b34efed5ed`](https://github.com/MateuszZelent/fullmag/commit/f6b34efed5edb4703de74f5e0e72df46833a27a6) | Odtworzenie dokładnego przydziału producenta obrazu. 101 testów oraz odrzucenie starej generacji. |
| `61af87703e5ad5a0c6131c46aa25bf8a9f782209` | [`05cc463a7a51`](https://github.com/MateuszZelent/fullmag/commit/05cc463a7a514b0af29e912f22034b4c3686ec74) | Spójny odczyt zatrzymanej pary usług przed odzyskaniem. 181 testów i potwierdzony odczyt montowań. |
| `3d07d5718d3454cf2f1ba3aa032db02d170a6c89` | [`5b477b3ab10c`](https://github.com/MateuszZelent/fullmag/commit/5b477b3ab10c84d5f18f4a693d9f05ec2297f2d9) | Połączenie dwóch równoległych zmian z PR. 240 testów, ponowna próba poza ext4 i kontrola Compose. |
| `fc9258c5e119c637b16f473346342ef7364facc6` | [`f8ced2b3f4fa`](https://github.com/MateuszZelent/fullmag/commit/f8ced2b3f4faa74898af799c46223fae9c4a1ed5) | Kontrola rewizji, tożsamości i pamięci przy zmianie budżetu startującej grupy. 205 testów i podgląd w B. |
| `6c5dc660898ac1a53006b56a0cb1b64463040294` | [`cd5220a9fdb6`](https://github.com/MateuszZelent/fullmag/commit/cd5220a9fdb6f37ab16cea01518a3c984347a87c) | Stan kwalifikacji Podmana i pomiary HMR. Kontrola tabel i odsyłaczy. |
| `d500291c95e038120d1c143bdf3b133b7f14c566` | [`0923bd286b54`](https://github.com/MateuszZelent/fullmag/commit/0923bd286b54ceb916b500865f789c5bca1163e9) | Odseparowanie atrapy T09 od Git hosta. Dwie serie po 214 testów w B i 50 cykli. |
| `0dc577fb8c9808d6cb0ab1ab5e34ba444beb9b1b` | [`eccd3ac68909`](https://github.com/MateuszZelent/fullmag/commit/eccd3ac68909140842b7108c13ee87bfba6cb8c3) | Przenośne dane testów UID i ACL. 48 testów na WSL, zakres 556 w B z kontrolą inicjalizatora. |
| `63255ed0736f2a2c957b0a51e6eda977b8c23737` | [`71727d187a21`](https://github.com/MateuszZelent/fullmag/commit/71727d187a218fdeec598189977a2d0ec1604518) | Zmiany równoległej recenzji 0bfe4b70960af1edf12774d85abbfd31c3782973. Testy POSIX i handshaku, 155/155. |
| `d4bdd907bb8ddbe4c85c7b00470544541daa687c` | [`19d2f297afcc`](https://github.com/MateuszZelent/fullmag/commit/19d2f297afccc1600267d25129de87e0645594ae) | Rozliczenie potwierdzonego błędu Make pod oryginalną blokadą. 211 testów lokalnych oraz 221/221 w B. |
| `254c41d8b88004c32a2bca88469f36fd6fafedf7` | [`005077ec580d`](https://github.com/MateuszZelent/fullmag/commit/005077ec580dd36be57dd32a277fed4708db7bfc) | Stan powtórzeń B, awaria pierwszej kompilacji i odzyskanie przydziału. |
| `fe96025b7216bd89e7fe9c03e1082bb6524ba5c5` | [`b3ae1fac5da0`](https://github.com/MateuszZelent/fullmag/commit/b3ae1fac5da0982ba61b8a129efbec738f4412f3) | Testy Windows dla inwentaryzacji silnika i rozdzielenie kontroli ACL. |
| `58a6ee269e6cbaac7fe0f8747c659b4e513c23b9` | [`6c52675b1751`](https://github.com/MateuszZelent/fullmag/commit/6c52675b1751d123c931e745b20c5339590af85b) | Ochrona plików tymczasowych i pełnego drzewa pakietu przy odzyskiwaniu rotacji. |
| `5ab0c960a8180fa75ed3f3876cbeafd3d49d58fb` | [`8bbc463ba964`](https://github.com/MateuszZelent/fullmag/commit/8bbc463ba964713ad0bdb79de5c6973263c7935b) | Powtarzalny T08, sprawdzony w 222 punktach na początkowej macierzy. |
| `9fc95869e115f5319c79b2093e50bb204800c840` | [`c2cde913db0b`](https://github.com/MateuszZelent/fullmag/commit/c2cde913db0bb5c00e86831b7499dd3891145dc1) | Weryfikacja pomocnika z archiwum ledgeru. 45 testów i podgląd w B. |
| `395906d3fcaca1f7fbb779a5ba0035ea8faea1b4` | [`8d98b8562925`](https://github.com/MateuszZelent/fullmag/commit/8d98b856292583cb45d1906db6b7a48540cc16e6) | Odtwarzanie publikacji producenta, trwałe intencje zamknięcia i preflight. 177 testów w B. |
| `eb20ee4f5e37f23caf1776e1a2653b88aba42950` | [`76c4f56731d4`](https://github.com/MateuszZelent/fullmag/commit/76c4f56731d49c6e0bc7be1c753e9c0cf0b4b547) | Macierz T08 z kontrolą pathlib i oddzielne projekty QA. 338 przerwań, następnie 227 testów kontraktów. |
| `03e55cae8b15730dfcc84794c4c34c69572b0136` | [`03e5cdca715b`](https://github.com/MateuszZelent/fullmag/commit/03e5cdca715b806aa27d3b830c88fd33d4fd8128) | Przypięcie silnika, natywne podścieżki aktywacji i test odrzucenia rozbieżności. |
| `f6f29a513dbf94b1d31de30c5809317bc99080bc` | [`95625c6809cd`](https://github.com/MateuszZelent/fullmag/commit/95625c6809cdb24232354aff87f419fbe051a750) | Zablokowanie szybkiego zamknięcia przy pozostałym pomocniku. 25 testów. |
| `5802198c0a9aafb7b704d3cf35588e726f63a74a` | [`4f8f8cb246d4`](https://github.com/MateuszZelent/fullmag/commit/4f8f8cb246d44123f72b5f27771c2a8f18f19cec) | Ponowne przerwanie rollbacku i pełne rozliczenie E. 365 punktów. |
| `b4040001b66569ea8079c0537e9e55d7f1a82232` | [`fcad2ada9468`](https://github.com/MateuszZelent/fullmag/commit/fcad2ada9468c35b6d6e7fd5435d40d10975236c) | Git, dwie wersje GC i przydziały pod presją w B. 228 testów. |
| `9a792ff045c4bc970c093cefd275351a16816709` | [`2c6ce9a665af`](https://github.com/MateuszZelent/fullmag/commit/2c6ce9a665afd2d6c4ea4e174c43bde5882b8f47) | Utrata tożsamości przed aktywacją i podczas aktywacji. 121 testów. |
| `564afd8b7bf8f7013fa99b184d167427765f6df9` | [`610706d99c6f`](https://github.com/MateuszZelent/fullmag/commit/610706d99c6f70d593aa415ac2b627bfeb21f5c7) | Odrzucenie tych samych obrazów lub czytników w T12. 21 testów. |
| `73d4354f4051ed978136754f85a57f8f72597dd4` | [`5c5689ee5910`](https://github.com/MateuszZelent/fullmag/commit/5c5689ee5910cc269b9013f7afc4cd252107c864) | Integracja równoległych zmian CUDA i zabezpieczenie katalogu kopii. 181 testów, 365 punktów przerwania, 229 testów w B. |
| `03edc58bc4b991cbab46025de105e86a4db70b95` | [`3703dca87dc7`](https://github.com/MateuszZelent/fullmag/commit/3703dca87dc73b53f9992757763582fe234121c0) | Stan kwalifikacji po 365 przerwaniach, Solve 1000 kroków i 90 parach HMR. |
| `323a42a2d1c4adf6c835bc535cab6fed174ebe99` | [`d951c3e7121a`](https://github.com/MateuszZelent/fullmag/commit/d951c3e7121a4528966138181d894030c34e4739) | Niezależna kontrola odczytu wyników i metryk FEM bez wywołania solvera. |
| `87d8b1ce19d054cf3bc4e9d5919a5b0d66c10655` | [`ef17e0850c6e`](https://github.com/MateuszZelent/fullmag/commit/ef17e0850c6e10bf1bde6686356b5491572b8742) | Strumieniowy odczyt wektorów i zgodność liczby węzłów. 8 testów wraz z odrzuceniem błędnych metryk. |
| `941eb7d150d1fa32f7f849bc721553960b95ecc5` | [`e264490907f9`](https://github.com/MateuszZelent/fullmag/commit/e264490907f9fea0939f0ff4f1e4ccf4c28b3108) | Integracja poprawek z a8e097aebb290956121f8b7110d707748ec18a98. 39 testów wycofywania, 206 lokalnych i 229 w B. |
| `f8e6e72335b43e55e63729e17496170840967f39` | [`23382df3b6d0`](https://github.com/MateuszZelent/fullmag/commit/23382df3b6d01e51b4c93045ad7bd5c87cabcc31) | Budżet dowodu końcowego przed usunięciem i wznowieniem. 41 testów wycofywania. |
| `a14093c9c6610012537b7e436ba41cadcc894e89` | [`308f2c68163b`](https://github.com/MateuszZelent/fullmag/commit/308f2c68163bcf2f0590a0cc8e95c767a6a3fe86) | Dodatkowe 86 punktów awarii. 451/451 w B. |
| `ec116e1420d57d73b79550f51276d1cec8a5360d` | [`3d2400faeff8`](https://github.com/MateuszZelent/fullmag/commit/3d2400faeff8064cef22983417e130cdf5b7b98e) | Uwierzytelnienie sondy i dwie role T07 na żywym silniku. 22 testy lokalne i 230 w B. |
| `ebf17eb9628af02cbab2b0b297c0bb0623b532b6` | [`a67148a5476d`](https://github.com/MateuszZelent/fullmag/commit/a67148a5476dddd1965e5e626382c53ebf4b5d6e) | Blokada sprzątania obcej usługi po błędzie Compose. 23 testy. |
| `140034cc38a42137fba3ddef821887fac4bc87bd` | [`3d60046f2c71`](https://github.com/MateuszZelent/fullmag/commit/3d60046f2c71fdc217a02d3943c5d4245e06865b) | Rozmiar historii przed promocją i ponowne użycie PID. 43 testy, 206 kontroli lokalnych i 451/451 w B. |
| `90fa9f058a98680e528a41fdd6e8874cbdd0b717` | [`67c330adf009`](https://github.com/MateuszZelent/fullmag/commit/67c330adf009abc73ab7beb3eab2b400698b654f) | Przerwania zamykania i Git. 128 kontroli lokalnych i 276 w B. |
| `a44ad78688aec94c75538735ccc3ff8e27637f42` | [`7863d24fdbfd`](https://github.com/MateuszZelent/fullmag/commit/7863d24fdbfd0ef66275c189ff453b3bd30846ac) | Trwały zapis stanu atrapy i twarde przerwanie procesu. Ponowienie 276 testów w B. |
| `afde15a7760a87808d66bd54e179ef35313bd0c6` | [`b6a64306d3e2`](https://github.com/MateuszZelent/fullmag/commit/b6a64306d3e24b64bf7612484e3cb87c6ddeb82e) | Odbiór ról konsumentów, kosztu archiwum i 451 przerwań na Podmanie. |
| `f7541f162301bb0935c7e31a592af30177a37dec` | [`a648aa9e68c3`](https://github.com/MateuszZelent/fullmag/commit/a648aa9e68c36161f8945e316288d217d3584987) | Osobny przełącznik indeksu i odzyskiwanie, 304 testy. |
| `7d2781353660e3a048c8b58d363a8ad631e680da` | [`fa1f8ad86a68`](https://github.com/MateuszZelent/fullmag/commit/fa1f8ad86a68221043a4e8a64634dc6f2f94f199) | Integracja 6f91b4c8b479e743e23c45f814a38496c2c2f383 z odzyskiwaniem po trafieniu cache, 29 testów. |
| `6819ad0895f45d908da59d56e29c9c9537a3fb3d` | [`348c33adb839`](https://github.com/MateuszZelent/fullmag/commit/348c33adb839fd2f4f66999f4ea301411b6bad37) | Izolacja odczytów procesu API i konfiguracji Git, zestawy 2453 i 201 testów. |
| `2012944281a2689845f82181f6fb672f9059c37a` | [`9dd4ee0de34c`](https://github.com/MateuszZelent/fullmag/commit/9dd4ee0de34cd6271763373e3fd7b86dc4f0f91d) | Integracja cfd8bb90c4ac8e18032ec82bdaff74796b94c0ad, 12 testów. |
| `985ba4e1553a071aecc7913bb5086adab15176e7` | [`46d3fd014bf4`](https://github.com/MateuszZelent/fullmag/commit/46d3fd014bf45388610e5a8f3816bcbfb53245ef) | Odbiór odłączenia Browser QA i zachowanie błędu, 126 testów z 2 pominiętymi oraz 2457 z 26 pominiętymi. |
| `f8510cfccd38fa6918be780126fc5184b0121b1a` | [`8624a8a30ecc`](https://github.com/MateuszZelent/fullmag/commit/8624a8a30eccfbc1f7f1dc405486edc9fee5279b) | Weryfikacja uprawnień wyników, 25 testów ACL i 512 sprawdzonych katalogów. |
| `070348f33d49d6f6bd78400497f1a4e1db9d3ffb` | [`ad5e865f4e85`](https://github.com/MateuszZelent/fullmag/commit/ad5e865f4e85e0ebd1fc4bd12667d4c1c94388d9) | Ponowienie odtwarzania na podstawie zachowanych uprawnień, 413 testów. |
| `1a2d99f96b103ca260c235a2c8a49099478ab149` | [`4cb4c33f0350`](https://github.com/MateuszZelent/fullmag/commit/4cb4c33f03507e6c43ef860f2aa64cdb3c23881a) | Zachowanie przypięcia po odmowie przydziału, 176 testów rezerwacji i powłoki. |
| `681bf83aa4eb8ad252646506daefee62ca2740ba` | [`b1ad0603a2e1`](https://github.com/MateuszZelent/fullmag/commit/b1ad0603a2e1f19d7fa8a7adf73de64192041f6a) | Integracja 3974b41a63f0095474f9f8b4dd854fe6c0b7e832 i zachowanie obu zakresów kontroli po 150 testach. |
| `d42111dd358dbdb3e92e3abacdec982576c17e6b` | [`60b8b7095e55`](https://github.com/MateuszZelent/fullmag/commit/60b8b7095e553300b0a40b98d12bf9f9c9daa08b) | Zgodność tożsamości API w Pythonie i Rust. 114 testów Python i odczyt działającego procesu diagnostycznego. |
| `1b665735550dbd74373c89153da742321dfff2de` | [`358a90a48cef`](https://github.com/MateuszZelent/fullmag/commit/358a90a48cef09ff31db67abb68114bf6d82ccf7) | Równoległe odczyty Podmana, 184 testy i 60 par pomiarowych. |
| `cf8e154b47af4e9e857f4d90dd3974b0f86b0b0b` | [`cf27d371ffdd`](https://github.com/MateuszZelent/fullmag/commit/cf27d371ffdde306f2ae786b9f3fb4547a2f8f7c) | Ponowna kontrola przed utworzeniem wolumenu i przy jego braku, 203 testy. |
| `9f8c48cfb0724882655af96046cea290b842f62f` | [`21f4df47efd0`](https://github.com/MateuszZelent/fullmag/commit/21f4df47efd02aa2e547aaafc08a4feadb2acbc2) | Uwierzytelnienie podkatalogów z inspekcji natywnej, 247 testów i potwierdzony stop diagnostyczny. |
| `6d6caeac8e963bc063447213bbd0ad6bb2e98cf4` | [`de5df9d04550`](https://github.com/MateuszZelent/fullmag/commit/de5df9d04550a938663f118228e3caacaa933111) | Dodatkowa warstwa FFTW. 193 testy, zweryfikowany rodzic i niezależna kontrola manifestu wynikowego w B. |
| `6aeeb1a618602ddd6bb30b8a18f6579d60379667` | [`0693fb341cc5`](https://github.com/MateuszZelent/fullmag/commit/0693fb341cc5c9eb754c8af15273c80ce9bc4d3f) | Rozliczenie po potwierdzonym przejściu w tryb diagnostyczny, 278 testów. |
| `4a1edb75c47f6fa017b1cd7a3f7b5acd634a7a98` | [`24f3978d3328`](https://github.com/MateuszZelent/fullmag/commit/24f3978d33283971d3d83336742a90ce6214c2cf) | Dwie próby kompilacji, wspólne przedziały rustc, weryfikacja metadanych i odczyt binarny. 313 testów. |
| `d3345d38ad96c2847aef61f4957b55a176da4ff7` | [`fd37695e41f0`](https://github.com/MateuszZelent/fullmag/commit/fd37695e41f03015a2e0c94dbf21614b73e342bb) | Czas obserwacji i wymagane nazwy testów. 109 testów na hoście oraz ponowienie storage-integrity w B. |
| `0f97ab4af26cfcb659a6ac609a15eb9073163637` | [`a2ff0f207809`](https://github.com/MateuszZelent/fullmag/commit/a2ff0f207809340f19f3a20d685e22e5a59fa674) | Rozliczenie rezerwacji po utracie obserwatora. 196 testów, podgląd i rozliczenie w B. |
| `d9dfaf2e96f41c394b8f671eb298c26df1d6848a` | [`0b3ff5db4c7a`](https://github.com/MateuszZelent/fullmag/commit/0b3ff5db4c7a1ac309a16dcdf37980868ac8f6e7) | Zimna kompilacja w dwóch obrazach i ciepły powrót. 26 testów i próba 117ccda891fc4dd8. |
| `57b280134a9a8dd3e6f07b65b6b7ae699ff1e76f` | [`4959a3ba412d`](https://github.com/MateuszZelent/fullmag/commit/4959a3ba412d40ca375ae942157f4c7baaa76226) | Integracja 47d79dea9dcf2113aa2add92a0ac0a82761612e6 wraz z poprawką testów grup hosta. W B zakresy all i storage-lifecycle. |
| `57b03bea84c71209b9eefaf47f48bde12d9a5f9d` | [`8216bf82d63d`](https://github.com/MateuszZelent/fullmag/commit/8216bf82d63dcf33e0cca276288d4647ae088d95) | Wznowienie frontendu po wyczerpaniu pamięci. 209 testów, kontrola stanu w B i dowodów instalacji. |
| `31cced35bd4e8f9c7df31aed9cdb1403bcd34270` | [`46acfd5ff1ea`](https://github.com/MateuszZelent/fullmag/commit/46acfd5ff1eaf07910e75c18596ae351109bbb1d) | Pierwsze wykonanie T02–T16, także przerwane operacje. Pierwotne ograniczenia T04 i T15 podano wyżej. |
| `5115d43dae8ef3d957e3c7caf9101980da927bd2` | [`056e394a8f0f`](https://github.com/MateuszZelent/fullmag/commit/056e394a8f0f462f424acbc08cf237175eb36045) | Integracja zmian z master i zachowanie rozliczenia zakończonych prób CPU. |
| `d84f476223b57e7679daa5b0f81ef1d143157ad0` | [`cebfe54a7ad9`](https://github.com/MateuszZelent/fullmag/commit/cebfe54a7ad91a3c04ba2651ddde90cb9b0b8cf9) | Połączenie prób Analyze z kontrolą wejść i rezerwacjami w izolowanym worktree. |
| `774a131c341fbed28bfd1591c73b90246010b51b` | [`6e2ac837425e`](https://github.com/MateuszZelent/fullmag/commit/6e2ac837425e348ee0545929fec2d77de10362a8) | Rozdzielenie alokacji, aliasów i grup. Trzy regresje odtworzone, 81 testów po poprawce. |
| `6d2a98a492de89bb22576a77210f312831cf4eba` | [`af138e69e4d7`](https://github.com/MateuszZelent/fullmag/commit/af138e69e4d743ea08c4c5098050245acad70a4b) | Osobne saldo dla nieprzypisanych bloków. Kontrola licznika w magazynie głównym i zachowania dnia 0. |
| `200e4d48b423a1d537e3b0b21d1a5329595e572a` | [`6dbad482681f`](https://github.com/MateuszZelent/fullmag/commit/6dbad482681f4d68db46081a9e3f4132fcb09236) | T04 z tym samym commitem. Restart i odczyt wersji po dwóch Solve. |
| `fd252bfced3e943792bc1e90007540deb10469c9` | [`87278bd29e57`](https://github.com/MateuszZelent/fullmag/commit/87278bd29e57acf62d831c745990f81ac28cc844) | Stacjonarny ładunek CUDA i odpowiedź cuDSS. Cztery Solve i ponowny odczyt. |
| `26ef3bce0fd9fd34e8d18206b7a851061d85cc64` | [`94d54de5682a`](https://github.com/MateuszZelent/fullmag/commit/94d54de5682ae406ae8fc94c7dfd52fb54b147d9) | Odmowa przed przyjęciem Solve. 17 testów i kontrolowane zatrzymanie obu usług. |
| `79282185cbd4e5f16b898725d137155cd064a4b7` | [`74e434c199a1`](https://github.com/MateuszZelent/fullmag/commit/74e434c199a12fe9f0e57ea8860502c7f248618d) | Periodyczny airbox. Test natywny, 209 przypadków walidatora, 24 testy recept i obie pełne ścieżki Solve. |
| `b7f153e65dadb9287cd56defbe3745d67e4f798d` | [`61aef0766bc7`](https://github.com/MateuszZelent/fullmag/commit/61aef0766bc76b9d38d55a37db0c87710292a9c3) | Podział konsumentów i odporność próbkowania. 165 testów i ponowna kontrola dnia 0. |
| `2a26ddf0d1da06b9dbf289347db38bd5a47f8fe1` | [`5660c0d693ca`](https://github.com/MateuszZelent/fullmag/commit/5660c0d693ca72989f6c4bc194bbd23f44edec71) | Odczyt wszystkich częstotliwości i statystyki T15. Odtworzenie czterech CSV i kontrola storage-lifecycle. |
