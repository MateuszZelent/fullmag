# Powłoka woodpile w Inspectorze i porównanie Ni-28

29 grudnia 2026 r. Uzupełnienie [rejestru prób P0–1…P1–3, 01–15, A–F i R0–R3](../superpowers/plans/2026-12-18-mesh-ui-woodpile.md) oraz [kwalifikacji reguł lokalnych](2026-12-19-woodpile-mesh-qualification.md). Wcześniejsze wyniki dla zwykłej geometrii CAD pozostają przypisane do swoich rewizji. Poniżej sprawdzamy osobno operacje powłoki z geometrią drugiego rzędu. Podział krawędzi elementu FEM w zadanym obszarze jest inną operacją niż wybranie krzywej CAD w narzędziu Edge.

## Zakres odbioru

W otwartym modelu N0 panel pokazywał zero zapisanych pól rozmiaru. Taka informacja pomijała operację `woodpile_shell`. W wariancie D100K dodatkowo brakowało listy ośmiu operacji `refine_region`. Druga regresja dotyczyła statystyk jakości. Jeśli 8 z 207 148 elementów nie spełnia progu, pozostałe 207 140 stanowią 99,9961%. Prezentacja 100% utrudniała znalezienie wad. Liczbę wyznaczoną z histogramu trzeba oznaczyć jako przybliżenie.

[Przykład dwóch prętów](../../examples/fem_woodpile_shell_editor.py) zawiera powłokę i wewnętrzne oraz zewnętrzne powietrze. [Instrukcja użytkownika](../../public_docs/site/frontend/meshing/woodpile.md) opisuje kolejność czynności. Przed próbą ustalono następujące kryteria.

- Tożsamość obiektu, rodzaj i kolejność operacji oraz budżet podziałów mają być zgodne dokładnie. Po konwersji nm na m dopuszczamy względną różnicę 10⁻¹² lub bezwzględną 10⁻²¹ m, aby objąć precyzję zapisu dziesiętnego.
- Wynik musi pochodzić z bieżącej generacji, rewizji i obiektu. Po edycji szkicu stary wynik nie może potwierdzać nowej wartości. Badamy zmianę podziałów przy stałej geometrii. Wymagamy dolnego ograniczenia względnego wyznacznika J powyżej 0,10.
- Na budowę dwóch prętów przeznaczamy 10 minut, na 28 prętów 25 minut. Grupa testowa ma 4 CPU i 14 GiB dla backendu oraz 2 CPU i 8 GiB dla frontendu. Nie jest przewidziana do pełnej odpowiedzi RF.
- D100K ma 14 500 podziałów na końcach oraz 480, 360, 270, 360, 480, 360 i 270 w siedmiu pasach połączeń. Oczekujemy łącznie 17 080. Każdy pas może przecinać kilka połączeń.

## Dane autorów i zasięg porównania

Źródłem jest [praca Guo, Lenza, Gołębiewskiego i współautorów](https://doi.org/10.1002/smll.202508983) i [archiwum danych autorów](https://zenodo.org/records/18552513). Powtórne sprawdzenie R0 dało zgodność metadanych 60 plików z manifestem. Dla czterech kluczowych plików ponownie policzono sumy MD5 z lokalnej zawartości.

| Plik | Bajty | MD5 z archiwum i lokalnego pliku |
|---|---:|---|
| `8_sublayers.stl` | 22 350 684 | `a5e3d052b4354f7976defc5272861817` |
| `woodpile_14GHz_FULL_ROT.mph` | 96 676 397 | `8e7c59c4b58795a38681d2b99c3916ac` |
| `woodpile_24GHz_FULL_ROT.mph` | 96 803 668 | `a0cd8a921d1986d4817daeeeec669c8c` |
| `14GHz_45deg_077T.gif` | 8 005 259 | `5955bc506259609474d69f17b9662b0c` |

### R2. Rozdzielczość na całej powłoce

W poprzedniej serii podano medianę i percentyl 95 najdłuższej krawędzi czworościanu Ni w nm. Dla C wykorzystano łączność z pliku MPH jako kontrolę. Fullmag budował pozostałe siatki z geometrii parametrycznej. Warianty D100 i D100K mają te same rozmiary docelowe 100 nm na trzonach i 78 nm na kapturkach, minimum 25 nm oraz przejście 160 nm. Zmieniono tylko liczbę podziałów na końcach z 3600 do 14 500.

| Wariant | Kapturki | Złącza do 60 nm | Trzony | Tet Ni | Tet łącznie |
|---|---:|---:|---:|---:|---:|
| C | 95,7 / 115,9 | 97,0 / 116,6 | 100,6 / 115,0 | 149 077 | 361 713 |
| N0 | 100,1 / 118,1 | 131,3 / 161,8 | 137,6 / 173,1 | 87 413 | 291 958 |
| N2 | 73,9 / 97,6 | 131,3 / 161,8 | 137,4 / 172,7 | 132 687 | 367 082 |
| N2J | 73,9 / 97,6 | 127,8 / 144,3 | 125,8 / 147,5 | 165 917 | 425 217 |
| D100 | 74,3 / 86,1 | 97,1 / 115,5 | 102,8 / 120,9 | 169 225 | 602 062 |
| D100K | 63,1 / 77,8 | 97,1 / 115,5 | 102,6 / 120,8 | 207 148 | 659 500 |

Mediana na końcach zmalała z 74,3 do 63,1 nm, na połączeniach pozostała równa 97,1 nm. Dla D100K dolna granica względnego det J wynosiła 0,10437, minimalne SICN w Ni 0,07442, a różnica objętości Ni względem CAD +0,078%. Na trzonach 98,90% elementów miało wierzchołki na obu powierzchniach powłoki. Wysoka gęstość wzdłuż pręta sama nie gwarantuje rozdzielczości przez grubość 30 nm.

### R3. Odpowiedź wymuszona i jej wizualizacja

Wcześniejszy bieg N2 `run-session-1798504151801-29598` przy 0,7734693876390623 T, 45° i 14,263 GHz osiągnął po 10 krokach Newtona 0,0001599 A/m. Względna reszta rozwiązania wymuszonego wyniosła 6,02 × 10⁻¹¹. Rozwiązanie zajęło 4726 s przy szczycie 26,65 GiB pamięci rezydentnej procesu. Powtórna analiza 28 widocznych końców na zakrzywionej powierzchni P2 dała średni bezwzględny błąd fazy względem filmu S6 równy 4,3133° i maksimum 21,99°. Kierunek zmiany fazy zgadzał się w 20 z 20 sąsiednich par. To jeden punkt odpowiedzi wymuszonej. Do potwierdzenia widma potrzeba osobnej serii.

W Analyze 3D sprawdzono zmianę fazy w trybie Phasor na polu z tego samego rozwiązania. Archiwum do wizualizacji zawiera 32 próbki w czterech okresach dla 43 200 wierzchołków. Etykieta 14,26 GHz jest zaokrąglona. Bufor WebGL 1039 × 892 był aktywny. Wartości węzłów krawędziowych uwzględniono w analizie ilościowej poza tym podglądem. Nie wykonano eigensolve w celu uzyskania tej animacji. Nie można też przypisać wyniku N2 siatce D100K.

### Czy drgania występują po obu stronach?

[Tabela punktów](woodpile-ni28-ends.csv) pochodzi z biegu N2 wskazanego wyżej. SHA-256 zespolonego pola o częstotliwości 14,263 GHz to `371c5cbfb76e59c9448edc081c5bbd05a58ba8f502c1752bc49c793c0f7409c5`. Oś i znak wskazują koniec pręta. Dwie wartości amplitudy dotyczą magnetyzacji znormalizowanej przez Ms.

- `max_abs_dm_z` to oszacowanie maksimum modułu zespolonej składowej z w strefie końca na zewnętrznej powierzchni. Współrzędna osiowa ma moduł powyżej 1900 nm. Odczyt wykorzystuje wszystkie sześć węzłów P2 każdej ściany, z wartościami przekazanymi do WebGL w FP32. Przy zmianie liczby podziałów boku trójkąta referencyjnego z 6 do 14 oszacowania maksimów zmieniały się najwyżej o 0,216%. To kontrola próbkowania tego samego pola.
- `lateral_nm` mierzy przesunięcie maksimum od osi w kierunku y dla pręta X i w kierunku x dla Y. `rms_abs_dm_z_60nm` mierzy pierwiastek średniej z kwadratów amplitudy na 113 punktach dysku wokół osi o promieniu 60 nm, na kwadratowej siatce z krokiem 10 nm. Każdy punkt rzutowano równolegle do osi na najbliższą zewnętrzną ścianę P2. Ten odczyt wykonano w FP64 na natywnych współczynnikach.
- `film_end` określa kolejność w obrazie S6. Kąty `phase_n2_deg` i `phase_s6_deg` dotyczą punktów widocznych w kamerze S6. Ich odniesieniem jest siódmy koniec w kolejności obrazu, więc jego błąd fazy jest z definicji zerowy. Dla każdego końca wzięto 81 pikseli dysku o promieniu 5 pikseli. Najpierw uśredniono wartości zespolone z trafień na powierzchni, potem wyznaczono argument. Dla filmu użyto pierwszej harmonicznej różnicy sygnału czerwonego i niebieskiego. Porównanie kierunku dotyczy znaku różnic fazy sąsiadów tej samej warstwy w kolejności obrazu po zawinięciu do przedziału od −180° do 180°. Puste komórki oznaczają końce niewidoczne z tej kamery.

| Mediana po 28 kapturkach | −X i −Y | +X i +Y |
|---|---:|---:|
| Maksimum amplitudy | 0,13721 | 0,13371 |
| Przesunięcie poprzeczne | −108,44 nm | +108,31 nm |
| Przestrzenne RMS na dysku | 0,00963 | 0,00955 |

Wszystkie końce mają sygnał. Po obrocie kamery o 90° widać końce −X i +Y. Najsilniejsze drgania przypadają wtedy blisko zarysu kapturków. Po obrocie o 180° w polu widzenia pojawiają się maksima z obu przeciwnych grup końców, +X i +Y. Kierunek maksymalnej odpowiedzi jest zgodny z opisem na rys. 3 i 4 [w publikacji](https://onlinelibrary.wiley.com/doi/full/10.1002/smll.202508983). Przy silnym polu obszar dużego pola odmagnesowania leży tam, gdzie normalna powierzchni jest równoległa do magnetyzacji. Dla promienia 155 nm i kąta 45° przewidywany rzut wynosi 109,6 nm. Poszczególne końce jednego pręta mogą się znacznie różnić. W warstwie pierwszej na pręcie pierwszym maksima wynoszą 0,2011 oraz 0,0800.

Kierunek ku kamerze w widoku S6 to (−0,57687, −0,72843, 0,36961). Przyjmując nominalne półosie 155, 155 i 380 nm, policzono w miejscach maksimów iloczyn skalarny jednostkowej normalnej i kierunku ku kamerze. Dla każdej orientacji wybrano 28 końców zwróconych ku obserwatorowi. Początkowo iloczyn wynosił od 0,919 do 0,925. Po 90° zakres zmalał do −0,114…0,124. Dla 14 maksimów powierzchnia była odwrócona od obserwatora. Po 180° zakres wyniósł 0,914…0,928. To przybliżenie geometryczne pomija zasłonięcie przez inne pręty.

Niezależnie od przybliżenia normalną sprawdzono przesłonięcie na 43 098 zakrzywionych trójkątach P2 zapisanych dla podglądu. Dla każdego z 28 końców skierowanych ku kamerze wyznaczono pierwsze przecięcie promienia przechodzącego przez maksimum z całą powierzchnią. Użyto rzutu równoległego i niezmienionego pochylenia kamery. Rozwiązanie w lokalnych współrzędnych trójkąta z dwóch siatek startowych o 3 i 7 podziałach dało te same głębokości do 10⁻⁵ nm. Za widoczne uznano maksimum odległe od pierwszego trafienia o mniej niż 10⁻⁴ nm. Liczby widocznych maksimów dla obrotów 0°, 90°, 180° i 270° wyniosły 28, 14, 28 i 14. Przy 90° pierwsze trafienie na 14 prętach Y wypadało 32,1–39,5 nm przed maksimum. Nadal widać część obszaru o dużej amplitudzie wzdłuż zarysu. Pomiar dotyczy tej kamery i zapisanych współrzędnych N2.

W obrębie każdego rzędu o długości n porównano ujemny koniec pręta o numerze i z dodatnim końcem tego samego pręta oraz osobno z dodatnim końcem pręta o numerze n+1−i. Drugie przyporządkowanie odpowiada odwróceniu kolejności prętów na obrazie po obrocie kamery o 180°. Średnia z 28 wartości 2|a−b|/(a+b) dla maksimów amplitudy a i b wyniosła odpowiednio 56,13% i 4,48%. Obie grupy pochodzą z N2. Film S6 nie pokazuje przeciwnej strony.

### Statyka na poziomie N0

Dodatkowo zbudowano w UI pełny model N0 z polem 0,2 T wzdłuż x. Budowa zajęła 5 min 33 s i dała 47 815 wierzchołków oraz 291 958 czworościanów, w tym 87 413 w Ni. W chwili oceny możliwości wykonania Compute na hoście pozostawało wolne 18,63 GiB. Poprzedni szacunek 22,49 GiB i założona rezerwa 12 GiB przekraczały ten zasób. Dla tej konfiguracji nie przeprowadzono ponownej relaksacji. Porównanie całej serii statycznej z rysunkiem 2 pozostaje otwarte.

### Odtworzenie widoku w Analyze

Identyfikator `analyze-1` odnosi się do zakładki w pamięci konkretnej karty przeglądarki. W nowej karcie bez zapisanej zakładki zgłoszony adres powrócił do Home. Sprawdzono wejście przez `/home/analyze` i **Open a source → Open in Analyze**. Po wczytaniu archiwum trajektorii i wybraniu zapisanej recepty aktywne były Coherent, składowa z, Mean, Rectangular oraz Zero-Pad 1×. Dopiero po **Run Pipeline**, wybraniu piku i przejściu do **Analyze 3D → Phasor** widoczna jest zmiana koloru. Odtworzenie harmoniczne obejmuje cztery okresy po osiem próbek. Różnica między współczynnikami odzyskanymi przez FFT w wierzchołkach a oryginalnym polem wyniosła maksymalnie 8,36 × 10⁻¹⁷. Pominięcie węzłów krawędziowych na tym podglądzie może zmieniać amplitudę.

## Wyniki budowy w Control Room

W przeglądarce Chrome uruchomiono osobne sesje FEM CPU double. Wybrano skrypt przez **Files**, po czym wykonano **Bind script**, **Apply to Scene** oraz **Mesh → Build All → Accept & Build**. Zarządzana grupa deweloperska korzystała z tego samego checkoutu dla backendu i frontendu. Próba `7e38d07f88b54e2c8b55da9010cbb030` ma stan `succeeded`. Osobne zadanie utrzymania pakietów zwróciło 0. Terminal launchera zakończył się kodem 130 już po publikacji. Usługi pozostały zdrowe. Sprawdzono okno w jasnym i ciemnym motywie, widoczny canvas, aktywny kontekst WebGL oraz niezerowe bufory 720 × 517 i 720 × 678.

### Dwa skrzyżowane pręty

Poniższe dane pochodzą z archiwów pobranych z menu **Save Workspace with Results**. We wszystkich trzech próbach pierwszy etap dał 35 835 czworościanów. Cztery podziały na końcach zwiększyły tę liczbę do 35 853. Drugi obszar to prostopadłościan od (−200, −200, −120) nm do (200, 200, 120) nm. Zmieniano tylko liczbę podziałów w tym obszarze.

| Podziały w połączeniu | Czas budowy | Elementy domeny | Elementy Ni | Wierzchołki Ni w strefie | Poza strefą | Dolna granica względnego det J |
|---:|---:|---:|---:|---:|---:|---:|
| 5 | do 231 s | 35 876 | 4 680 | 37 | 1 510 | 0,139342 |
| 25 | do 65 s | 35 976 | 4 737 | 57 | 1 510 | 0,139342 |
| 12 | 54 s w dzienniku | 35 905 | 4 701 | 44 | 1 510 | 0,139342 |

Czasy obejmują obserwację w przeglądarce. Nie służą do porównania wydajności. Współrzędne wierzchołków wyznaczono jako unikatowe pozycje węzłów elementów Tet4 ze znacznikiem niklu. Przejście od 5 do 25 podziałów dało 20 nowych pozycji i zero usuniętych. Największe moduły współrzędnych dodatkowych wierzchołków wyniosły 198,31, 193,45 i 110,90 nm. Wszystkie leżą w zadanym obszarze. Sprawdzono też dwie spójne części powietrza, jedną część niklu, geometrię drugiego rzędu i brak elementów odwróconych oraz zdegenerowanych.

Zero podziałów zablokowało **Apply**, a **Revert** przywróciło 5. Po zmianie na 25 UI oznaczył siatkę jako nieaktualną. Przed synchronizacją eksport zawierał 25 w obu kopiach sceny oraz 5 w skrypcie. Zakładka **Code** pokazywała **Unpatched drift**. Po wybraniu **Sync Script from Scene** eksport zawierał 25 w skrypcie i w scenie. Zweryfikowano parametry wszystkich trzech operacji w drzewie składniowym Pythona i odczytano te same tablice siatki. SHA-256 skryptu po synchronizacji to `bfb582b7760b94a6a98bda1744b9d02ddf64320b985596fdbc7d08ae3e90fff1`. Zmiana ręcznie napisanego Pythona wymaga decyzji użytkownika. **Review Python** otwiera widok kodu.

Po przejściu na generowany skrypt kolejna edycja 25 → 12 pokazała w oknie potwierdzenia jedną zmianę. Ręczne przywrócenie 25 wyłączyło **Apply** i przywróciło widoczność raportu. Przy 12 podziałach kod, obie reprezentacje sceny oraz archiwum pobrane po budowie były już zgodne bez kolejnej synchronizacji. Zbiór wierzchołków Ni zawiera wszystkie wierzchołki wariantu 5 oraz 7 nowych. Wszystkie występują też w wariancie 25. SHA-256 archiwum to `62c64bb5eeb5dc20f783df8423a192425985ac6d4b5044c86df6b5efa99feb47`.

### Przełączanie sesji

Po powrocie do D100K widok pozostał na wersji 1 mimo publikacji siatki 3. Odświeżenie strony przywróciło aktualne dane. Po dodaniu odświeżania na podstawie numeru opublikowanej wersji powtórzono przełączenie sesji podczas trzeciej budowy na dwóch prętach. Początkowa rewizja 7 zmieniła się bez przeładowania. **Operations → Mesh builds** pokazało równocześnie Published 9, Loaded 9 i Rendered 9, przy rewizji budowy 139. Raport obiektu i dziennik potwierdziły 4701 czworościanów Ni i 31 204 powietrza. Osobny test porównuje reakcję dwóch sesji na tę samą publikację i na powtórzone powiadomienia.

### Pełna powłoka D100K

Budowa zakończyła się po 14 min 50 s. W archiwum sprawdzono skrypt bajt po bajcie, wszystkie odwołania do tablic i osiem operacji. Po rozmiarowaniu kapturków domena zawierała 573 162 elementy. Po pierwszych 14 500 podziałach miała 647 761 elementów. Pominięto 127 kandydatów. Siedem pasów otrzymało kolejno 480, 360, 270, 360, 480, 360 i 270 podziałów. Ostatni krok dał 659 500 czworościanów, w tym 207 148 w niklu i 452 352 w powietrzu. Jest 110 723 wierzchołków domeny, w tym 61 986 wspólnych dla obu materiałów. Objętość Ni różni się od CAD o +0,07807%. Dolna granica względnego det J wynosi 0,104371.

W panelu **Quality** po przejściu na Airbox i z powrotem do obiektu sprawdzono 99,9961% elementów Ni powyżej granicy SICN. Osiem elementów pozostaje poniżej celu. Minimum SICN w Ni wynosi 0,07442, piąty percentyl 0,43886. Minimum gamma w Ni to 0,01208. Generator zgłosił ostrzeżenia dotyczące gamma oraz dużej rozpiętości objętości elementów domeny. Budowa nie stanowi dowodu zbieżności odpowiedzi RF.

## Zapis i odczyt

W archiwach z **Save Workspace with Results** znajdują się `manifest/session.json` i `project/current_live_snapshot.json`. Widok **Home → Import → Choose file → Check session archive** rozpoznał plik z 25 podziałami jako migawkę do oglądania. Dla niezapisanej sesji docelowej UI wymagało najpierw zapisu projektu. Gdy źródłowa sesja pozostawała aktywna, aplikacja odrzuciła próbę ponownego zarejestrowania jej identyfikatora w pustej sesji. Zrezygnowano z zastąpienia źródła. Odtworzenie tej migawki przez import do osobnej instancji pozostaje **NOT VERIFIED**. Zawartość samego archiwum sprawdzono niezależnie.

W nowej sesji FEM użyto dokładnego `project/main.py` z archiwum wariantu 25. Po **Files → Upload files → Bind script → Apply to Scene** kod miał status **In sync**. Wybrano **Mesh → Build All → Accept & Build** i przełączono sesję podczas budowy. UI wróciło do stanu **Mesh ready** bez ponownego ładowania, z rewizją siatki 3 i budowy 46. Dziennik wskazywał 48 s. Ponowny eksport dał ten sam skrypt bajt po bajcie. Porównano tablice obu archiwów po rozwiązaniu odwołań do obiektów i sprawdzeniu ich sum SHA-256. Dokładna równość obejmuje 5991 wierzchołków, 35 976 czworościanów, znaczniki domeny, 42 164 krawędzie i ich punkty geometrii P2, 3514 trójkątów granicy i ich znaczniki. Rewizja sceny wynosiła odpowiednio 2 i 1 w niezależnych sesjach.

| Archiwum sesji | SHA-256 |
|---|---|
| Po synchronizacji na 25 | `1fdc6e09f2bffcc58c1bc24abd8f8b5f1a61ad35bcdfcf5540bdb803a2f57c7c` |
| Po ponownym zbudowaniu ze skryptu | `54f2c354ec60d5be1eb9bac22177f53d9b6f23665d6d3cd0aeff39b6950b4c52` |

W tej próbie operacje wykonywał generator Fullmaga. Odczyt archiwów służy wyłącznie do porównania tablic. Nie zmieniano algorytmu, API v2, jednostek, pól ProblemIR ani wyboru urządzenia. Nowa kontrola dotyczy edycji istniejącego profilu w UI i przekazania parametrów do generatora. Nie kwalifikuje nowej ścieżki Solve ani GPU.

### Przekazanie siatki do Solve

Z tej samej sesji ze skryptem wariantu 25 wybrano **Compute**. Pierwsze kliknięcie zbiegło się z utratą potwierdzenia gotowości lokalnej usługi (`session_connectivity_degraded`). Po odzyskaniu gotowości drugie kliknięcie utworzyło jeden bieg `run-live-da882bf650c8a95cdcb71e19870010966363ead6be1e7c2c823b4004a8d0e0cd`. Nie zmieniano limitu zbieżności ani siatki.

- W potwierdzeniu przygotowania zadania `canonical_input_mesh_fingerprint` wynosi `sha256:15297e5eab1f46e1c218cdd666d4b80e87ca1e5195f4b4656c2e856dd79e2b76`. Odpowiada obu niezależnie zapisanym wariantom 25. Warianty 5 i 12 mają inne identyfikatory. Przestrzeń H1 rzędu 2 ma 48 155 stopni swobody na składową w całej domenie i 9428 w niklu. Sprawdzenie geometrii nie wykazało niepoprawnych elementów.
- Relaksację liczono metodą styczną Newtona, FEM CPU FP64, dwa wątki, P2 Lagrange z pełną masą, przy polu 0,8 T wzdłuż x. W sześciu krokach maksymalny moment zmalał z 231 060 A/m do 0,000060917 A/m przy wymaganych 0,001 A/m. Ostatni pomiar w UI to 7,655 × 10⁻¹¹ T. Średnia magnetyzacja znormalizowana wynosi (0,989402, 0,00000429, −0,00000391), a energia całkowita −4,85929 × 10⁻¹⁴ J. Bieg trwał 84,7 s. Największa z 85 próbek RSS procesu wyniosła 1,522 GiB.
- Po zakończeniu ponownie pobrano projekt. SHA-256 archiwum to `cf1700f7cc5a26a0209f4e910a57f3a6c621a978312af567dbbe56e4a2cbf59a`. Pomimo zmiany rewizji z 3 na 4 oraz generacji z `12314931315473262298` na `16465156689468325426` siedem tablic siatki i skrypt były identyczne z eksportem sprzed obliczenia. Tożsamość generacji i identyczność wartości tablic są odrębnymi własnościami.
- Jest to próba integracyjna małej geometrii. Nie obejmowała RF, urządzeń GPU ani kwalifikacji wydania. Nie rozstrzyga też zbieżności dla całego Ni-28.

### Raport po obliczeniu

Archiwum po Solve pozwoliło odtworzyć usterkę widoczną także po przeładowaniu karty. **Build All** publikuje operacje w zakresie identyfikatora obiektu `woodpile-ni`. Skrypt wykonany przez **Compute** zapisuje zakres geometrii `Ni`. W tym drugim przypadku rewizję sceny zawiera manifest. Ten sam obiekt ma w nim dwie części, objętość niklu i powierzchnię interfejsu. Inspector pomijał dane, mimo że wszystkie liczby były w archiwum.

Po zmianie o przypisaniu decyduje jednoznaczne powiązanie objętości magnetycznej z obiektem w tej samej generacji i rewizji siatki. Identyfikator geometrii może różnić się od identyfikatora obiektu. Nie ma wyszukiwania po nazwie widocznej w drzewie. Sprawdzana jest też aktualność wobec sceny. Brak lub konflikt dowodów skutkuje komunikatem w panelu. Test `binds a Compute report by the published mesh part, never by a matching name alone` odtwarza brak wyniku oraz kontroluje niezgodność właściciela, rewizji, generacji, przemieszanie powierzchni i objętości oraz nieaktualną politykę.

Po ponownym otwarciu widoku tej samej sesji w przeglądarce przy rewizji siatki 4 i rewizji budowy 47 kliknięto kolejno **Cap sizing**, **1. Caps** i **2. Box**. Dziennik UI i eksport wykazały odpowiednio 35 835, 35 853 i 35 976 elementów. W dwóch regionach zastosowano 4 i 25 podziałów. Oba raporty podawały 0 odrzuconych kandydatów i dolną granicę względnego det J równą 0,13934. Sprawdzenie wykorzystało istniejący wynik obliczeń bez ponownego Solve.

Po przejściu do sesji z 12 podziałami złącza panel pokazał 35 905 elementów przy rewizji siatki 9. Po powrocie do sesji z wynikiem Solve pokazał 35 976 i 25 podziałów przy rewizji siatki 4. Nie przeniósł liczb między sesjami.

## Kontrole zmian

Test regresji w próbie `ac36fb1fbca74930842fc25ffd335bc3` odtworzył brak liczby elementów w Inspectorze. Po poprawce kontrola `frontend-woodpile` w próbie `93800f715b874cb4bffeb4314503bf35` objęła 1359 zaliczonych testów w 64 plikach. Sprawdzenie typów i ESLint zakończyły się powodzeniem. React Doctor zakończył pracę z kodem 0 i zgłosił 60 ostrzeżeń w zbiorze 192 plików. W nowym edytorze wskazał złożoność trzech funkcji. Sprawdzono także architekturę, warstwę API, granice dokumentacji publicznej, przykłady Pythona i odnośniki do pomiarów. Osobno przeszły 63 testy narzędzi dokumentacji naukowej.
