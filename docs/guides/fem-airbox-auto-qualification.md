# Sprawdzenie automatycznej siatki FEM

Uruchom odpowiedni skrypt w grupie Docker DEV tego checkoutu. Przypnij próbę i
hash konfiguracji do pierwotnej próby DEV grupy. Każde uruchomienie
powinno mieć własny `request_id`.

```bash
just docker-dev-script-pinned "$attempt" "$config_sha256" "$PWD" examples/airbox_auto_qualification/airbox_bilayer_cpu.py "$request_id"
```

Wykonaj każdą parę skryptów na CPU i GPU. Każdy skrypt rozwiązuje jeden krok
relaksacji w podwójnej precyzji i zapisuje wektor `H_demag`. Parametry obu
urządzeń są identyczne poza wyborem urządzenia i nazwą badania.

| Geometria | Przekroje |
|---|---|
| Dwie warstwy o rozmiarze 24 × 12 × 4 nm i szczelinie 4 nm | Pionowe odcinki dla x = −8, 0 i 8 nm przy y = 0,37 nm, przez obie warstwy i szczelinę |
| Dwie współosiowe powłoki o wysokości 8 nm, promieniach 8–12 i 16–20 nm i szczelinie radialnej 4 nm | Odcinki radialne przy 29°, 73° i 137° na wysokości z = 0,37 nm |

Przy odbiorze potwierdź użyte urządzenie w receipcie wykonanego etapu. Porównaj
granice w raporcie `automatic_mesh.extent` z obwiednią gotowej siatki. W każdym
przekroju policz co najmniej cztery komórki w szczelinie i trzy w każdej warstwie.
Zmierz długość najdłuższego odcinka w komórce i sprawdź zachowanie markerów.
Dopuszczalne odcinki na nominalnych przekrojach to 1 nm w szczelinie i 4/3 nm
w materiale. Osobno porównaj wektory pola na wspólnych punktach fizycznych.

Tolerancje pilota to 3 kA/m i 4%, a budżet potencjału wynosi 480 000 DOF.
Jednokrokowa próba sprawdza wykonanie i geometrię. Zbieżność pola wymaga dodatkowego
porównania z niezależnie zagęszczonym wzorcem.

[Kontrakt naukowy](../physics/fem-field-guided-meshing.md)

## Dwa tryby w Inspectorze

W węźle **Airbox** wybierz **Estimate airbox size**, aby przeliczyć same
granice na podstawie zapisanej sceny. **Use dimensions** wpisuje rozmiar
i środek do szkicu **Manual Box**. Dostosuj wartości i wybierz **Apply**.
Ta operacja zachowuje parametry siatki powietrza i ustawienia obiektów.

**Preview automatic mesh** dodatkowo pokazuje proponowany rozmiar elementów
w dalszym powietrzu, lokalne zagęszczenia, współczynniki gradacji do sprawdzenia
i wyniki próbkowania pola. Włącz wcześniej **Automatic body sizing** dla każdej
warstwy, której wnętrze ma również podlegać optymalizacji.

Porównaj w oknie wymiary i środek **Universe** dla osi X, Y i Z oraz sprawdź,
jaki procent dopuszczalnego błędu wykorzystuje proponowana granica. Jeśli
granice się zmieniają lub bieżące wymiary są nieznane, potwierdź propozycję
przed jej użyciem. **Previous mesh** oznacza wymiary ze starszej siatki.
**Cancel** odrzuca propozycję. Zmiana rewizji sceny unieważnia podgląd.
Po przekroczeniu tolerancji okno blokuje zastosowanie wyniku.

**Apply automatic sizing** zapisuje zaakceptowane granice oraz włącza
automatyczny dobór siatki wewnątrz nich. Przygotowanie FEM dobiera gradację
i sprawdza lokalną rozdzielczość przy zachowaniu minimalnego marginesu
i dolnego limitu rozmiaru elementu. Odczytaj wynik w **Airbox → Mesh →
Parameters** oraz w **Mesh** odpowiedniego obiektu. **Edit manually**
umożliwia ręczną edycję parametrów z ostatniej udanej próby bieżącej rewizji.

## Otwór w górnym pasku i ponowna kontrola granicy

Wersja `fullmag.automatic-fem-mesh.v6` z commita
`3723e8dc236624b75b8ddcdae19a25c8c1c99bbe` rozróżnia ściany jednego
obiektu i powierzchnie różnych obiektów. Przykłady
[CPU](../../examples/airbox_auto_qualification/airbox_perforated_cpu.py)
i [GPU](../../examples/airbox_auto_qualification/airbox_perforated_gpu.py)
odejmują walec o średnicy 3 nm od górnego paska. Oś walca przebiega przez
x = 4 nm i y = 0. Dolny pasek jest pełny.

Pierwsza siatka miała 1 858 Tet4. Pięć sond znalazło przeciwległe ściany
tego samego paska. Najkrótszy prześwit miał 2,309 nm przy początkowym
`hmax` równym 4 nm. Po ograniczeniu współczynnika krzywizny do 0,60
siatka wstępna miała 3 883 Tet4, 13 takich sond i minimum 2,913 nm.
Najmniejszy lokalny cel w powietrzu wyniósł 0,215 nm.
Ostateczna siatka przeszła 130 kontroli geometrycznych, w tym osiem
ponownie wyznaczonych odcinków powietrza między ścianami górnego paska.
Otwór pominięty przez pierwszą siatkę lub wszystkie sondy może pozostać
niewykryty. Liczba sond zależy od triangulacji.

Poniższe wyniki pochodzą z przygotowania siatki dla obu żądań urządzenia
w każdej geometrii. W parach porównano współrzędne, łączność, znaczniki
i wyniki pomiarów. Wszystkie pary dały identyczne dane oraz status
`measured`. Natywne wykonanie kroku solvera dla tej wersji wymaga osobnej
kwalifikacji. Historyczne wyniki solvera dla pełnych pasków i powłok
podano w dalszej części.

| Geometria | Airbox [nm] | Tet4 | DOF P2 | Sondy geometrii | Wskaźnik pola | Wskaźnik granicy |
|---|---|---:|---:|---:|---:|---:|
| Pełne paski | 36 × 24 × 24 | 77 536 | 105 777 | 129/129 | 0,9040 | 0,9702 |
| Powłoki | 60 × 60 × 28 | 232 553 | 314 001 | 142/142 | 0,9415 | 0,4360 |
| Paski z otworem | 36 × 24 × 24 | 286 834 | 387 178 | 130/130 | 0,8847 | 0,8673 |

Każdy wskaźnik to największy stosunek odpowiedniego błędu do limitu.
Po korekcie sumowania strumieni na krawędziach i w narożnikach błąd
w płaskiej szczelinie wyniósł 9 956,30 A/m dla marginesu 3 nm oraz
2 323,83 A/m dla 6 nm przy limicie 2 395,09 A/m. Dla pasków z otworem
wskaźnik granicy zmalał z 3,274 do 0,867. Gradacja 1,50 spełniła wymagania
w pierwszej próbie dla otworu. Przy 1,30 pozostał wskaźnik pola 1,125
po dwóch poprawkach. Zachowano tolerancje 3 000 A/m i 4% oraz budżet
480 000 DOF P2.

### Niezależny pomiar wokół otworu

Wybierz komórki górnego paska o środkach w zakresie 2,5 < z < 5,5 nm.
Porównaj dwa pierścienie 1,5 ≤ r < 2,0 nm wokół osi otworu i wokół osi
kontrolnej przy x = −4 nm, y = 0. Rozmiar liniowy elementu definiujemy
jako pierwiastek sześcienny z objętości V. Mediana ∛V wyniosła 0,1452 nm
przy otworze (4 448 Tet4) i 0,1931 nm w kontroli (2 194 Tet4). Spadek
wyniósł 24,8%. Każdy z 12 sektorów po 30° przy otworze miał mniejszą medianę
niż cały pierścień kontrolny.

Przetnij tetraedry prostymi, ograniczając ich parametr do przedziału,
w którym wszystkie współrzędne barycentryczne są nieujemne. Posortuj
odcinki według początku, sprawdź ciągłość pokrycia i porównaj najdłuższą
cięciwę z limitem wyliczonym z rzeczywistej długości przekroju.

| Przekrój | Liczba linii | Tet4 na linię | Najdłuższa cięciwa | Limit |
|---|---:|---:|---:|---:|
| Średnice w powietrzu na z = 3,27, 4,17 i 4,86 nm, kąty od 7° co 15° | 36 | 32–41 | 0,359 nm | ¼ szerokości |
| Pionowo przez materiał przy r = 1,85 nm, kąty od 7° co 15° | 24 | 35–47 | 0,456 nm | ⅓ grubości |

Zmierzona średnica wyniosła 2,9935–2,9986 nm. Największa odchyłka końca
odcinka od powierzchni CAD wyniosła 0,0035 nm. Wszystkie 60 linii spełniło
kryteria długości i pokrycia. W tym przykładzie sprawdzono również dziewięć
przekrojów obu pasków i szczeliny zgodnie z tabelą na początku przewodnika.
Najdłuższe cięciwy wyniosły 0,607 nm w szczelinie i 0,760 nm w materiale.

## Kwalifikacja doboru gradacji z 10 grudnia 2026

Weryfikacja algorytmu gradacji dotyczy commita `852390207f5a648d4bfa5ec87bbf70c57ce12033`. Próby w grupie
`fullmag-worktree-fullmag-fe2e378714eb0b96` miały wspólną próbę DEV
`fa1baa1d2ca8483eb33f13f1c677a93d` i konfigurację
`f2442d0ca6c2f47353ee896f85d5c749ddd9e318353d309bc9d8820a22d3901e`.
Każda wykonała krok `1e-17 s` w podwójnej precyzji. Metadane wykonania i sond
potwierdziły urządzenia zamówione przez skrypty oraz silniki `fem_cpu_native`
i `fem_native_gpu`. Host zgłosił NVIDIA GeForce RTX 4080 SUPER (SM 8.9).

Wszystkie cztery raporty zwróciły `measured`. Wybór uwzględnia pełny koszt P2
i wymaga jednoczesnego spełnienia kryteriów pola i geometrii. Wskaźnik pola
w tabeli to maksymalny stosunek błędu interpolacji do lokalnej tolerancji.
Wartość dopuszczalna wynosi 1.

| Geometria | Airbox i margines na każdej ścianie | Gradacja | Tet4 | DOF P2 | Sondy geometrii | Wskaźnik pola |
|---|---|---:|---:|---:|---:|---:|
| Warstwy płaskie | 36 × 24 × 24 nm, 6 nm | 1,50 | 77 536 | 105 777 | 129/129 | 0,9040 |
| Powłoki zakrzywione | 60 × 60 × 28 nm, 10 nm | 1,50 | 232 553 | 314 001 | 142/142 | 0,9415 |

Dla warstw płaskich profil 1,50 przeszedł po dwóch poprawkach miejscowych.
Profil 1,30 wymagał 137 573 DOF P2 po jednej poprawce. Dla powłok profil 1,50
przeszedł od razu. Przy 1,30 pozostały naruszenia kryterium geometrycznego
po obu poprawkach. W tych przykładach wystarczyły dwa profile. Automat
uruchamia rezerwowy profil 1,15, gdy wcześniejsze próby nie wyłonią
akceptowalnej siatki w ramach budżetu i ograniczeń.

W teście granicy Robin w szczelinie płaskiej margines 3 nm dał błąd
odcięcia 10,15 kA/m, a 6 nm dało 2,36 kA/m przy dopuszczonych 2,40 kA/m.
Dla powłok margines 5 nm dał 5,44 kA/m, a 10 nm dało 1,08 kA/m.
Obliczenie pomocnicze zachowało budżet 100 000 niewiadomych, rozdzielczości
obu siatek i 30% tolerancji pola. Limit 480 000 DOF dotyczy potencjału FEM.

## Geometria i lokalne zagęszczenia

W każdej parze CPU i GPU dały identyczne bajty topologii FMMT. Obie geometrie
przeszły po dziewięć niezależnych odcinków kontrolnych. Wszystkie tetraedry
miały dodatnią objętość. Zakresy części objętościowych z manifestu tej samej
rewizji rozróżniają warstwy. Każdy zakres sprawdzono względem maski
powietrze–materiał i markerów raportu.

| Geometria | Najdłuższy odcinek w szczelinie | Najdłuższy odcinek w materiale | Mediana ∛V w szczelinie | Mediana ∛V w dalszym powietrzu | Stosunek krawędzi w powietrzu, P95 i maks. |
|---|---:|---:|---:|---:|---:|
| Warstwy płaskie | 0,760 nm | 0,962 nm | 0,392 nm | 0,946 nm | 1,309 i 2,616 |
| Powłoki zakrzywione | 0,587 nm | 1,022 nm | 0,388 nm | 1,041 nm | 1,291 i 2,071 |

Dalsze powietrze obejmuje środki komórek ponad 4 nm poza osiową obwiednią
ferromagnetyków. Dla każdej wspólnej ściany w powietrzu porównywano najdłuższe
krawędzie obu komórek. Współczynnik 1,50 steruje przestrzennym wzrostem
rozmiaru docelowego. Rzeczywiste ilorazy zależą też od kształtu tetraedrów.

W powłokach największa suma odchyłek końców przekroju od CAD wyniosła
0,0032 nm przy limicie 0,02 nm. Maksymalna strzałka cięciwy krawędzi na
cylindrach wyniosła 0,0552 nm przy limicie 0,2 nm. Odchyłka radialna środka
fasety trójkątnej wyniosła maksymalnie 0,0114 nm.

Wersja `0cbf2a89e1612b349218b03f9cbd52ff9120cc38` zwracała
`tolerance_unmet` dla obu geometrii. Dla warstw wskaźnik pola wynosił 1,30.
W wewnętrznej powłoce jeden odcinek mierzył 1,394 nm przy limicie 1,335 nm.
Ponowne przecięcie nowej siatki wzdłuż tej samej zapisanej normalnej dało
13 tetraedrów i maksymalny odcinek 0,840 nm. Przyjęto mniejszy z dwóch limitów
obliczonych dla pierwotnego i nowego przecięcia.

## Porównanie pola

| Geometria | Sondy wektorowe `H_demag` | Maks. różnica CPU–GPU [A/m] | Energia demag CPU [J] | Energia demag GPU [J] |
|---|---:|---:|---:|---:|
| Warstwy płaskie | 15 | 2,25 × 10⁻⁷ | 8,495842 × 10⁻²⁰ | 8,495842 × 10⁻²⁰ |
| Powłoki zakrzywione | 27 | 8,08 × 10⁻⁷ | 7,956046 × 10⁻¹⁹ | 7,956046 × 10⁻¹⁹ |

W płaskim układzie porównanie z całką ładunków na prostokątnych powierzchniach
dało RMS różnicy 1,46 kA/m w szczelinie oraz 2,42 i 2,18 kA/m w warstwach.
Dla powłok wykorzystano całkowanie ładunków na czterech cylindrach z analitycznym
całkowaniem po osi. Przy promieniu 14 nm RMS różnicy wyniósł 0,57 kA/m.
W szczelinie 0,5 nm od ścian porównanie z otwartym polem punktowym dało
28,1–32,4 kA/m. Sondy FEM interpolują ciągłe pole węzłowe P1 na granicy
materiału. Po zastosowaniu tej samej projekcji P1 do wzorca analitycznego
różnice dla dziewięciu grup promieni wyniosły 0,55–1,07 kA/m RMS.
[Rekonstrukcja pola z potencjału](../../backends/fem/cpu/mfem/interactions/demag_poisson_recovery.cpp)

Dodatkowa próba geometryczna OCC na jednej bryle z otwartym rowkiem o szerokości
4 nm i cylindrycznym otworem dała poprawne cztery przekroje w pierwotnej
kwalifikacji. Najdłuższy odcinek w rowku miał 0,754 nm, a w otworze 0,846 nm.

Kwalifikacja obejmuje zadany stan początkowy i jeden krok solvera. Dla oceny
zbieżności w trakcie relaksacji potrzebne są niezależnie zagęszczane siatki,
te same obserwable i inne orientacje magnetyzacji.

## Wyniki i prezentacja

Raport zawiera wyniki dla dwóch warstw, zakrzywionych powłok i pasków z otworem. Obejmuje też odnośnik do osobnego eksperymentu dla gyroidu z STL. [Raport i prezentacja](fem-airbox-auto-results.md)
