# Magazyn DEV Fullmaga. Stan wdrożenia P0–P4

30 grudnia 2026 r. · [Masterplan i kryteria odbioru](fullmag-masterplan-storage-p0-p4.md) · [PR 1031](https://github.com/MateuszZelent/fullmag/pull/1031)

**Trwa wdrożenie.** Środowiskiem pomiarowym jest rootless Podman 6.1.3 w Linux/WSL.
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
| P0.0 | Domyślny podgląd GC i trim. Blokady szerokiego prune, usuwania control i starych zadań TestLaba. | T07, T11 i T16 z rzeczywistymi konsumentami. |
| P0.1 | `docker_engine_inventory.py`, weryfikacja podkatalogów, CDI, cgroups i wznowienie obserwacji bez ponawiania buildu. | Pozostałe przypadki odzyskiwania i niezależna kwalifikacja na Docker Engine. |
| P0.2 | `docker_storage_inventory.py` i `backend_storage_inventory.py`. Przebiegi po deskryptorach, rozdzielenie kosztu wyłącznego, współdzielonego i nieznanego, stan workera. | Brak czytnika zostawia `unknown`. Osobny pomiar obrazów i SizeRw nie ustala łącznej alokacji. Brak pomiaru buildera i dysku nadrzędnego. |
| P0.3 | `docker_group_close.py` wymaga potwierdzenia bezczynności i zakończenia, sprawdza dokładne ID usług, sieć oraz stan grupy. | Pełne zamknięcie po integracji. Brak automatycznej likwidacji niezakwalifikowanych rekordów przez GC. |
| P0.4 | Rejestr generacji i właścicieli, dziennik v2 na poziomie pliku, rozpoznanie historycznych namespace i przypadków zajętej blokady. | Dawne grupy bez pełnych dowodów pozostają zablokowane. Odtworzenie po awarii każdego kroku wymaga T08. |
| P0.5 | Osobne porównanie chronionych rekordów control i ledger przed i po wycofaniu cache. | Brak zweryfikowanego eksportu i odtworzenia całego control. Jego usunięcie pozostaje zablokowane. |
| P1.1 | Inwentaryzacja ELF, SHA i bloków, eksperymenty na odrębnej kopii pod blokadą w przypiętym backendzie. | Porównanie wariantu linkera, wydzielonych symboli, narzędzi i diagnostyki we wszystkich rolach. |
| P1.2–P1.3 | Profil `link-zlib-v1`, wersje narzędzi i zasady aliasów SONAME mają bramki kwalifikacji. | Brak zatwierdzonych dowodów dla produkcji. Domyślna publikacja pozostaje bazowa. |
| P2.1 | Opcjonalny katalog obrazów, pojedynczy producent na klucz. Stary obraz zachowuje status `legacy-private`. | Równoległe zimne wejścia i odtworzenie po awarii rzeczywistego producenta. |
| P2.2 | Przy wycofaniu nowy czytnik może zatrzymać zapieczętowany katalog producenta przez rename, gdy wszystkie pliki mają inne dowiązania. Limit 16 wpisów i 64 GiB logicznych w `maintenance-v1/references`. | Nie odzyskuje automatycznie pozbawionych manifestu historycznych wersji. Do potwierdzenia T06 i T12. |
| P2.3 | Porównanie pochodzenia v2 w trybie obserwacji. `authorizes_reuse=false`. | Przy zmianie commita, profilu lub obrazu pozostaje rygorystyczna decyzja v1. |
| P2.4 | Odczyt zapieczętowanych plików przez stały deskryptor i kontrola bibliotek FEM w Rust. | Potrzebne pomiary w trakcie pracy solvera i GC. |
| P3.1–P3.2 | Trwałe ponowienia przy zajętej blokadzie, kod 75, kontrola stanu zagnieżdżonego, wybór maksymalnie dwóch wpisów do wycofania w przebiegu, ponowne porównanie metadanych. | T01 potwierdził automatyczne próby w podglądzie wspólnego GC. Brak próby odpinania na silniku i pomiaru opóźnień pod obciążeniem. Koszt spisu metadanych zależy od liczby wpisów. |
| P3.3–P3.4 | Dziennik rezerwacji i rozliczenia w `docker_disk_budget.py`, pomiar wolnych bloków i inode w widoku czytnika. W próbie trzech procesów na 100 GiB z rezerwą 32 GiB przyznano dwa razy 30 GiB. Trzeciej próbie brakowało 22 GiB. Zwykłe zatrzymanie bezczynnej grupy ma odrębny próg i dwukrotną kontrolę wolnych inode. | Brak pełnego pokrycia starych klientów, obrazów i VM. W DEV obowiązuje obserwacja, `authorizes_writes=false`. Nie działa jeszcze globalna kolejka wymuszająca rezerwacje. |
| P3.5 | Usunięcie niezależnych ścieżek GC w TestLabie, spis tagów, bramka dla wtórnego aliasu obrazu. Sprawdzenie pojemności Podmana przed zajęciem slotu i dołączeniem frontendu. | Bez odrębnego dowodu buildera automatyczne przycinanie pozostaje wyłączone. |
| P4.1–P4.2 | Rejestr zapisujących control, odrębny target QA, protokół potwierdzenia wyjścia gościa, kontrole Cargo oraz MTJ i RKKY. | Do uzupełnienia pokrycie wszystkich zapisujących i limity każdego rodzaju testów. |
| P4.3–P4.4 | Klucz instalacji pnpm, limity prób i logów, zachowanie oraz kontrola materiałów BORIS, GSG, MTJ, eksportów i testów przeglądarki. | T13 z realnym projektem i świadome wycofanie historycznych pozostałości. |

Zasady i kolejność wdrażania opisują propozycje
[ADR 0096](../adr/0096-dev-storage-admission-and-retirement.md) i
[ADR 0097](../adr/0097-dev-package-origin-and-reuse.md).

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

### Macierz T01–T16

Status dotyczy pełnego kryterium z [rozdziału 10](fullmag-masterplan-storage-p0-p4.md#testy).
Dowody częściowe pochodzą z Podmana i opisanych testów kodu. Każdy punkt
osobnej macierzy Docker Engine ma stan `NOT VERIFIED`. Nie przypisano
niezależnego recenzenta ani potwierdzenia po 14 dniach.

| Próba | Stan pełnej próby na Podmanie | Co sprawdzono i czego brakuje |
|---|---|---|
| T01 | PASS | [Próba C](#t01-na-podmanie-po-naprawie-inicjalizacji). Jeden build, 10 trafień, te same kontenery i saldo bloków pakietów 0 B. Podgląd wspólnego GC. |
| T02 | NOT VERIFIED | Trzy procesy i jeden producent w teście magazynu. Brak trzech pustych grup Compose. |
| T03 | NOT VERIFIED | Niezależne blokady różnych kluczy w teście lokalnym. Brak porównania osi czasu trzech buildów. |
| T04 | NOT VERIFIED | Porównanie wejść w tle w B, bez pełnej macierzy zmian checkoutu. |
| T05 | NOT VERIFIED | Dwie wersje na grupie, przerwane generacje testowane na plikach. Brak serii A–E na silniku. |
| T06 | NOT VERIFIED | Dokładne odtworzenie i ponowne użycie inode w teście magazynu. Brak odtworzenia na odrębnym worktree. |
| T07 | NOT VERIFIED | Spisy i zatrzymanie A oraz negatywne testy podmiany silnika. Brak całej macierzy obcych konsumentów. |
| T08 | NOT VERIFIED | Realne rozłączenie klienta B i powrót obserwatora. Testy usterek manifestu na plikach. Brak pełnego zestawu przerwań. |
| T09 | NOT VERIFIED | Konkurencja procesów i błędy pojemności w testach. Kolejka przydziałów nie steruje jeszcze wszystkimi zapisami. |
| T10 | NOT VERIFIED | Własny backend i inne działające grupy podczas spisów. Bez ingerencji w obce Solve i bez kwalifikacji równoległego obciążenia. |
| T11 | NOT VERIFIED | Testy braku control i historycznych rekordów. Nie wycofano niepotwierdzonego historycznego namespace. |
| T12 | NOT VERIFIED | Różne obrazy działały obok siebie. Nie wykonano migracji wstecz istniejącego użytkownika. |
| T13 | NOT VERIFIED | Kontrola dowodów i ścieżek. Brak niezależnego wznowienia projektu po pełnym zamknięciu. |
| T14 | NOT VERIFIED | 50 cykli na plikach. Brak salda 50 pełnych środowisk, obrazów i dysku nadrzędnego. |
| T15 | NOT VERIFIED | Ręczna próba B i automatyczny podgląd C przy aktywnym API. Brak sparowanych pomiarów HMR i solverów. |
| T16 | NOT VERIFIED | Testy tagów i spis na żywo. Nie usuwano współdzielonych obrazów. |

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
