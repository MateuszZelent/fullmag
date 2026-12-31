# ADR 0096. Pomiar, przydział przestrzeni i wycofywanie zasobów DEV

Propozycja z 30 grudnia 2026 r. Rozszerza [ADR 0067](0067-docker-dev-group-isolation.md)
oraz [ADR 0076](0076-single-private-volume-per-dev-group.md). Stan kwalifikacji
opisuje [raport wdrożenia](../architecture/fullmag-dev-storage-progress.md).

## Kontekst

W jednym wolumenie pakietów występują katalogi wielu grup. Część plików
jest dowiązana do tego samego inode. Po usunięciu nazwy w indeksie v1
kolejny build może powielić wciąż potrzebny pakiet. Po przerwaniu zamykania
grupy mogą też pozostać niezależne, wielogigabajtowe dane w katalogu prywatnym.
Suma wyników wykonanych osobno dla katalogów zawyża fizyczny koszt.

## Decyzja

1. Jedna operacja przypina silnik, tożsamość jego magazynu i sesji oraz
   inkarnację kontenera. Dla rootless Podmana inspekcja natywna potwierdza
   podkatalogi efektywnych mountów zgodnego interfejsu Compose. Niespójność
   pozostawia zasób w stanie chronionym.
2. Dwa przebiegi skanera czytają metadane względem deskryptorów. Raport
   rozlicza bloki raz na parę urządzenie i inode w spójnym widoku. Każda
   dodatkowa nazwa, niezbadany widok i otwarty deskryptor ograniczają
   wnioski o odzysku. Zmiana wolnego miejsca w trakcie innych zapisów
   wymaga oddzielnej obserwacji.
3. Po stronie backendu obowiązuje kolejność blokad grupy, GC, klucza
   publikacji. Blokada współdzielona GC pozwala na równoległą pracę różnych
   producentów. Odpięcie następuje dopiero po osobnej, nieblokującej próbie
   wyłącznej i ponownym sprawdzeniu spisu. Nie zmieniamy inode blokad v1.
4. Wersjonowane dane techniczne trafiają do `maintenance-v1` obok `artifacts`
   i `groups`. Indeks referencji może zachować kompletny katalog producenta
   przez zmianę nazwy, jeśli wszystkie jego pliki mają inne dowiązania.
   Pozostaje maksymalnie 16 takich wpisów i 64 GiB logicznych artefaktów w
   tym indeksie. Wpisy bez pełnego współdzielenia wracają do kwalifikacji
   przy następnym przebiegu. Indeks ma własny limit obok limitu v1.
   Opóźnienie GC po odpięciu ostatniej grupy może chwilowo zatrzymać bloki.
5. Przydział przestrzeni wymaga świeżego odczytu, potwierdzonej domeny,
   rezerwy dla operacji ratunkowych i danych o wszystkich pozostałych
   zobowiązaniach. Zapisujący otrzymuje token i rewizję. Odłączenie klienta
   pozostawia zobowiązanie. Zwolnienie wymaga potwierdzenia terminalnego
   silnika, buildera i lease. Krótka blokada rejestru nie obejmuje budowania.
   Rejestr transakcji przestrzeni służy wyłącznie do rozliczania dysku.
   Każda grupa nadal samodzielnie zarządza solverami i pamięcią.
   Na rootless Podmanie launcher używa lokalnego wolumenu technicznego
   `fullmag-shared-disk-budget-v1-<id>` na gnieździe z konfiguracji głównego
   checkoutu. Katalog `maintenance-v1` ma wspólną blokadę także dla osobnego
   magazynu testów na tym samym urządzeniu. Pojemność musi być znana przed
   pobraniem obrazu i powstaniem pierwszego wolumenu pakietów. Dlatego
   dziennik jest niezależny od wersji pakietów. Tylko kontroler właściciela
   rootless otwiera pliki dziennika. Usługi nie montują tego wolumenu.
   Agent sprawdza gniazdo, tożsamość grafu, etykiety, katalog i inode.
   W WSL odczytuje też dostępne bajty dysku zawierającego VHDX dystrybucji.
   Błąd pomiaru zatrzymuje nowy duży zapis. Zwykłe zatrzymanie bezczynnej
   usługi zachowuje osobną ścieżkę awaryjną.

   Profil przyjmuje 80 GiB na budowę obrazu, 56 GiB na rozwój, 32 GiB na QA,
   24 GiB na pobranie obrazu bazowego oraz bufor 32 GiB. Kopia diagnostyczna
   pakietu otrzymuje 16 GiB. Pomiar dwóch reprezentacji po 6,43 GB mieści się
   w tym przydziale. Przy mniej niż 33 GiB wolnego miejsca tylko ograniczona
   obsługa metadanych i retencji może sięgnąć po 1 GiB z puli ratunkowej.
   Pozostałe wartości
   określa `podman_admission.PROFILES`. Są to szacunki przyrostu. Bez dowodu
   atrybucji przyrost nie pomniejsza zobowiązania. Do uruchomienia służy
   wyłącznie trwały przydział. Pomiar TestLaba odejmuje zobowiązania.
   Po 15 sekundach oczekiwania klient wycofuje własny wniosek bez przydziału.
   Awaria lub brak potwierdzenia po przydziale wymaga uzgodnienia z terminalem
   i dzierżawą. Po awarii między zapisem terminala a zwolnieniem przydziału
   kolejny posiadacz blokady tej grupy może potwierdzić dokładny zapis,
   brak poprzedniego pomocnika i zakończenie wysłanego polecenia. Nie
   odzyskuje niepotwierdzonego pobrania obrazu ani próby bez terminala.
   Upływ czasu nie zwalnia przydziału. Ta ochrona obejmuje
   współpracujących klientów w jednej domenie UID i urządzenia. Starsi klienci,
   zewnętrzne procesy, zapisy działającego solvera i nadmiar ponad szacunek
   pozostają poza gwarancją. Raport nie przyznaje uprawnień do usuwania.
6. Zamykanie wymaga potwierdzenia bezczynności i zakończenia runtime. Plan
   przypina prywatne zasoby, właściciela, generację, wybrane kontenery i sieć.
   Wycofanie cache, zachowanie control oraz faktycznie odzyskane miejsce są
   oddzielnymi wynikami. Nieznany konsument albo otwarta próba wstrzymuje
   operację. Nie usuwamy całego control ani ledgera, wspólnych wolumenów,
   wyników i starych raportów naukowych bez sprawdzonego eksportu.

## Migracja, wycofanie i walidacja

Nowa grupa może pracować obok starej. Starszy czytnik v1 może ponownie
zbudować wpis, który występuje jedynie w indeksie referencji. Zmiana obrazu
wymaga odrębnego sprawdzenia konkretnej grupy. Przy wycofaniu zachowujemy
obie wersje metadanych i wszystkie otwarte intencje. Grupy z otwartą
transakcją wymagają dokończenia przez zgodny kontroler. Nie wycofujemy
ich przez ręczne kasowanie blokad.

Testy `test_docker_engine_inventory`, `test_docker_storage_inventory`,
`test_backend_shared_store`, `test_docker_disk_budget`, `test_docker_group_close`
i `test_docker_group_preservation` sprawdzają te granice. Przed rozszerzeniem
pilotażu wymagane są [próby T01–T16](../architecture/fullmag-masterplan-storage-p0-p4.md)
na właściwym silniku i pomiar rzeczywistych bloków.
