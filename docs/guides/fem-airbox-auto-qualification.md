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

## Wyniki z 9–10 grudnia 2026

Kod wykonawczy był przypięty do commita `0cbf2a89e1612b349218b03f9cbd52ff9120cc38`.
Próby uruchomiono w grupie `fullmag-worktree-fullmag-fe2e378714eb0b96`, z próbą
DEV `fa1baa1d2ca8483eb33f13f1c677a93d` i konfiguracją
`f2442d0ca6c2f47353ee896f85d5c749ddd9e318353d309bc9d8820a22d3901e`.
Każda próba wykonała krok `1e-17 s` w podwójnej precyzji. API wykonania
potwierdziło `fem_cpu_native` i `fem_native_gpu` oraz zgodność urządzeń
zamówionych z wykonawczymi. Host wykrył NVIDIA GeForce RTX 4080 SUPER (SM 8.9).
Szczegóły zakończonych prób w API identyfikują silnik, a identyfikator karty
pozostał w tym widoku pusty. Metadane każdej sondy pola wskazały odpowiednie
urządzenie, precyzję i bieżący wynik FEM.

| Geometria | Airbox i margines na każdej ścianie | Tet4 i DOF potencjału P2 | Najdłuższe przecięcie elementu w szczelinie | Najdłuższe przecięcie elementu w materiale |
|---|---|---:|---:|---:|
| Dwie płaskie warstwy | 36 × 24 × 24 nm, 6 nm | 86 781 i 120 268 | 0,686 nm | 1,149 nm |
| Dwie zakrzywione powłoki | 60 × 60 × 28 nm, 10 nm | 263 686 i 359 299 | 0,553 nm | 1,084 nm |

CPU i GPU w obrębie każdej pary miały identyczne bajty topologii FMMT. Dla każdej
geometrii przeszło dziewięć odcinków pomiarowych i wszystkie objętości tetraedrów
były dodatnie. Znacznik FMMT koduje maskę powietrza i materiału. Poszczególne
warstwy rozróżniono za pomocą zakresów części objętościowych z manifestu tej samej
rewizji. Każdy zakres sprawdzono względem maski oraz markerów geometrii z raportu.
Dla powłok największa odchyłka końców pokrycia od przekroju CAD wyniosła
0,0038 nm przy dopuszczonych 0,02 nm. Największa odchyłka radialna środka
trójkątnej fasety od cylindra wyniosła 0,0118 nm.

W przybliżonym teście ścian Robin mniejszy margines 3 nm dla warstw dał w szczelinie
oszacowanie 10,15 kA/m. Przy 6 nm było to 2,36 kA/m przy dopuszczonych 2,40 kA/m.
Dla powłok margines 5 nm dał 5,44 kA/m, a 10 nm dało 1,08 kA/m przy tym samym
progu w zaokrągleniu. Są to błędy odcięcia oszacowane przez model pomocniczy.

| Geometria | Mediana ∛objętości komórki w szczelinie | Mediana ∛objętości komórki w dalszym powietrzu | 95. percentyl stosunku najdłuższej krawędzi sąsiadujących komórek w powietrzu |
|---|---:|---:|---:|
| Dwie płaskie warstwy | 0,421 nm | 0,737 nm | 1,285 |
| Dwie zakrzywione powłoki | 0,415 nm | 0,833 nm | 1,263 |

Przyjęto środki komórek w geometrycznej szczelinie oraz ponad 4 nm poza
obwiednią osiową ferromagnetyków. Obok każdej wspólnej ściany porównano
maksymalne długości krawędzi dwóch tetraedrów. Parametr gradacji w próbach
wynosił 1,30. W powietrzu maksymalne rzeczywiste ilorazy wyniosły odpowiednio
2,13 i 1,90. Porównanie różnych wartości tego parametru przy
takim samym błędzie pozostaje otwartą częścią kalibracji kosztu.

| Geometria | Sondy wektorowe `H_demag` | Maks. różnica CPU–GPU [A/m] | Energia demag CPU [J] | Energia demag GPU [J] |
|---|---:|---:|---:|---:|
| Dwie płaskie warstwy | 15 | 1,77 × 10⁻⁷ | 8,506883 × 10⁻²⁰ | 8,506883 × 10⁻²⁰ |
| Dwie zakrzywione powłoki | 27 | 5,91 × 10⁻⁷ | 7,956491 × 10⁻¹⁹ | 7,956491 × 10⁻¹⁹ |

Pole w płaskim układzie porównano z niezależnym całkowaniem ładunków na
prostokątnych powierzchniach. RMS różnicy dla CPU wyniósł 1,21 kA/m w szczelinie
oraz 1,53 i 2,12 kA/m w warstwach. Dla powłok wykorzystano całkowanie ładunków
na czterech cylindrach z analitycznym całkowaniem po osi. Przy promieniu 14 nm
różnica RMS wyniosła 1,00 kA/m. W szczelinie, 0,5 nm od ścian, ten sam pomiar
dał 50,5–58,1 kA/m względem pola punktowego w przestrzeni otwartej.

Sondy `H_demag` interpolują ciągłe węzłowe pole P1. Powtórzenie istniejącej
projekcji na wspólne węzły na tej samej siatce z analitycznym wektorem pola
zmniejszyło różnicę odpowiednich obserwabli do 0,58–1,07 kA/m RMS we wszystkich
dziewięciu grupach promieni. Wskaźnik siatki ocenia lokalną reprezentację
gradientu potencjału P2. Pole publikowane po uśrednieniu P1 wymaga osobnego
kryterium dla sond po obu stronach interfejsu. [Rekonstrukcja pola z potencjału](../../backends/fem/cpu/mfem/interactions/demag_poisson_recovery.cpp)

Dodatkowa próba geometryczna OCC na jednej bryle z otwartym rowkiem o szerokości
4 nm i cylindrycznym otworem dała poprawne cztery przekroje. Najdłuższy odcinek
w rowku miał 0,754 nm, a w otworze 0,846 nm. Ten przypadek sprawdza samą siatkę.

W Chromium oba przełączniki były aktywne. Inspector pokazał wymiary wybranej
domeny i komunikat o niespełnionych celach. Viewport WebGL miał działający
bufor 834 × 454 px.

## Status kwalifikacji

Obie pary przeszły ustalone przekroje i test zgodności CPU–GPU. Raport automatu
pozostał w stanie `tolerance_unmet`. W płaskim układzie przechodzą wszystkie
132 sondy geometrii. Maksimum estymatora interpolacji P2 wyniosło 1,30 progu.
Dla powłok przechodzą 142 ze 143 sond wewnętrznych automatu. Jedna ocena długości cięciwy w materiale przekroczyła lokalny limit o około 4,4%.
Przygotowanie odnotowało około 80 s dla warstw i 341 s dla powłok w tej grupie.
Dalszej kwalifikacji wymagają porównania z niezależnie zagęszczonymi siatkami
przy stałych obserwablach, inne orientacje magnetyzacji, koszt pełnego cyklu
oraz domyślny profil dla szerszej klasy geometrii. Obie metody są dostępne po
jawnym włączeniu.
