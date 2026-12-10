# Automatyczny dobór siatki i airboxa z pliku STL

**Wynik eksperymentu z 10 grudnia 2026 r.** Prototyp sam odczytał grubości ścianek i szerokości kanałów z trójkątów skończonego gyroidu 40 nm. Oszacował granice, utworzył wspólną siatkę materiału i powietrza i zmierzył przekroje gotowych tetraedrów. Na 251 niezależnych przekrojach we wnętrzu ścianki udział spełniających łącznie kryteria grubości i krzywizny wzrósł z 43,4% do 84,5%. W kanałach wynik wzrósł z 91/93 do 93/93.

**Decyzja dla symulacji produkcyjnej — potrzebna dalsza adaptacja.** Pozostało 39 przekrojów przekraczających limit krzywizny. Najgęstszy wariant wymagał 1 589 821 stopni swobody potencjału P2 przy budżecie 480 000. Pełny automat v8 w publicznym Python DSL nadal wymaga geometrii obsługiwanej przez OpenCASCADE. Eksperyment uruchomiono osobno, z użyciem funkcji numerycznych Fullmaga. Przebiegi natywne FEM CPU i FEM GPU z wcześniejszego raportu obejmują paski, otwór i zakrzywione powłoki. Dla gyroidu zakończyliśmy etap estymacji i budowy siatek.

[Prezentacja, slajdy 36–40](../../../docs/guides/assets/fem-airbox-auto/Fullmag-Automatyczna-siatka-FEM.pdf) · [PowerPoint](../../../docs/guides/assets/fem-airbox-auto/Fullmag-Automatyczna-siatka-FEM.pptx) · [Wykres zbieżności](airbox-convergence.png) · [Wyniki pomiarów siatki](evidence.json)

## Co wynika z samego STL

Plik zawiera trójkąty. Użytkownik podaje przelicznik jednostki na metry, materiał oraz stan namagnesowania. W teście współrzędne zapisano w metrach. Rozpatrujemy próbkę skończoną, wyciętą z sieci o okresie 40 nm. Dla sieci nieskończonej trzeba zdefiniować parowanie ścian komórki, topologię przejść między komórkami i odpowiedni operator okresowy. Wynik dla izolowanego pudełka dotyczy próbki skończonej.

### 1. Kontrola powierzchni i orientacji

1. Odczytaj współrzędne, zapisz SHA-256 i skalę. Zidentyfikuj wierzchołki o dokładnie równych współrzędnych. Policz trójkąty przy każdej krawędzi i spójne składowe przez krawędzie.
2. Sprawdź dwie przeciwnie skierowane ściany przy każdej krawędzi, pojedynczy cykl wokół każdego wierzchołka, dodatnie pola trójkątów, przecięcia i zagnieżdżenia. Dla zamkniętej składowej oblicz charakterystykę Eulera χ = V − E + F i rodzaj powierzchni (2 − χ)/2.
3. Wyznacz normalną z iloczynu wektorowego boków trójkąta. Skoryguj kierunek pomiaru na podstawie znaku objętości i parzystości głębokości zagnieżdżenia. Zachowaj oryginalne identyfikatory i wszystkie składowe. Użytkownik musi rozstrzygnąć, czy drobne wyspy należą do próbki.
4. Odrzuć wejście z otwartą lub niespójną powierzchnią. W trzech kontrolach ujemnych usunięcie ściany, odwrócenie jednego trójkąta i dodanie jego duplikatu zatrzymały analizę.

| Trójkąty STL | Składowe | Rodzaje powierzchni | Min. ścianka | Min. kanał | Odcinki niezgodne z równaniem |
|---:|---:|---|---:|---:|---:|
| 23 856 | 1 | 11 | 1,00 nm | 0,0146 nm | 8/304 |
| 63 816 | 3 | 0, 4, 0 | 2,99 nm | 13,89 nm | 0/237 |
| 110 328 | 3 | 0, 4, 0 | 2,98 nm | 14,18 nm | 0/252 |

Minima dotyczą próbki odcinków z oboma końcami w obszarze |x|, |y|, |z| < 17 nm. Obejmują też sygnały oznaczone do sprawdzenia. Zmiana topologii między eksportami pokazuje, że zamknięcie powierzchni samo w sobie nie wystarcza do potwierdzenia zgodności z projektem. W najgęstszym STL każda z dwóch małych składowych ma po 96 trójkątów i ok. 1,186 nm³. Przy 63 816 trójkątach każda miała ok. 0,145 nm³. Dokładność odtworzenia naroży nadal wymaga kontroli.

### 2. Pomiar ścianek i kanałów

Prototyp buduje drzewo prostokątnych obwiedni trójkątów (BVH). Dzieli budżet sond pomiędzy składowe z uwzględnieniem powierzchni, położenia oraz kierunku normalnej. Z każdego z 384 wybranych środków trójkątów wysyła promień do wnętrza materiału i drugi w powietrze.

- Wybiera pierwsze trafienie. Odrzuca przypadki styczne, trafienia niejednoznaczne i odcinki, których promień powrotny nie kończy się na trójkącie źródłowym. Promień wychodzący z próbki bez kolejnego trafienia nie określa szerokości kanału.
- Potwierdza ośrodek pośrodku odcinka, licząc parzystość przecięć z trzech niezależnych kierunków. Dla pojedynczego materiału nieparzysta liczba wskazuje materiał, parzysta powietrze.
- Jeśli odcinek jest co najwyżej tak długi, jak większa ze średnic trójkątów na końcach, nadaje oznaczenie `review`. Zapisuje taki przypadek oddzielnie i pomija go przy budowie pola rozmiarów. Ta heurystyka oznaczyła wszystkie osiem sprzecznych odcinków z najrzadszego STL. Brak flagi przy pojedynczym eksporcie nie dowodzi wierności odwzorowania.

Równanie gyroidu występuje wyłącznie w zewnętrznym sprawdzianie ośrodka. Dla X = 2πx/a, Y = 2πy/a, Z = 2πz/a i a = 40 nm materiał spełnia |cos X sin Y + cos Y sin Z + cos Z sin X| ≤ 0,40. Dla każdego przekroju kontrolowano dziewięć punktów od 10% do 90% długości. Sprawdzenie dotyczy klasyfikacji tych punktów. Pomiar po normalnej jest lokalną cięciwą, a globalne minimum odległości między powierzchniami może być mniejsze.

## Dobór airboxa dla próbki skończonej

Przyjęto jednorodne namagnesowanie **M** = (800 000, 0, 0) A/m, powietrze na zewnątrz i warunek Robina. W tym przypadku objętościowa gęstość ładunku magnetycznego −∇·**M** znika. Każdy trójkąt niesie powierzchniową gęstość σᵢ = **M**·**n**ᵢ w A/m. Dla dowolnego punktu poza powierzchnią

$$
\phi_\infty(\mathbf x)=\frac{1}{4\pi}\sum_i\int_{T_i}
\frac{\sigma_i}{|\mathbf x-\mathbf y|}\,\mathrm dS,\qquad
\mathbf H_\infty=-\nabla\phi_\infty.
$$

Potencjał ma jednostkę A, pole A/m. Prototyp sprawdza całkowity ładunek i moment dipolowy. Dla tekstury o niezerowej dywergencji potrzebna jest również całka objętościowa. Przy różnych materiałach należy zachować skok składowej normalnej namagnesowania.

W 24 punktach ścianek i 32 punktach kanałów prototyp wykorzystał bezpośrednią kwadraturę paneli Fullmaga. Dla punktów na odległej granicy zastąpił panel ładunkiem w środku ciężkości i rozłożył go trójliniowo na węzły pomocnicze. Rozkład zachowuje ładunek i pierwszy moment. Kroki 2,00 nm i 1,25 nm dały ten sam wybór. W 48 dodatkowych punktach granicy wybranego pudełka względna różnica normy wektora wszystkich próbek pola względem kwadratury bezpośredniej wyniosła odpowiednio 0,0455% i 0,0164%. To kontrola przybliżenia źródeł na wybranej granicy.

Dla tych samych źródeł poprawka potencjału u = φ₍B₎ − φ∞ spełnia ∇²u = 0. Na brzegu obowiązuje ∂ₙu + βu = **H**∞·**n** − βφ∞, gdzie β = 4/L dla sześcianu o boku L. Funkcja `choose_airbox` szacuje wpływ granicy z pola −∇u. Dla każdego ośrodka porównuje sumę RMS poprawki i RMS różnicy poprawek na dwóch siatkach z progiem 0,30 × (3000 A/m + 0,04 × RMS(**H**∞)). Współczynnik 0,30 odpowiada części budżetu błędu przeznaczonej na granicę w Fullmagu.

| Bok L | Błąd / limit w ściance | Błąd / limit w kanałach | Decyzja |
|---:|---:|---:|---|
| 50 nm | 1,512 | 5,719 | zwiększyć |
| 60 nm | 0,906 | 2,939 | zwiększyć |
| 80 nm | 0,364 | 1,158 | zwiększyć |
| 120 nm | 0,103 | 0,333 | pierwszy zaakceptowany rozmiar |

W tabeli użyto kroku źródeł 1,25 nm. Przy 120 nm oszacowanie dla kanałów wynosi 524,5 A/m wobec limitu 1575,9 A/m. To najmniejszy rozmiar spełniający kryterium w badanej rodzinie kandydatów. Zmiana magnetyzacji, geometrii, obszaru pomiarowego albo warunku brzegowego wymaga ponownej oceny. [Opis fizyczny metody](https://github.com/MateuszZelent/fullmag/blob/7045999dcbeabe109ec6a33798c04aa569f5d4b0/docs/physics/fem-field-guided-meshing.md)

### Czy większy airbox coś zmienia?

Po wybraniu boku 120 nm powtórzyliśmy obliczenia na tych samych 24 punktach materiału i 32 punktach kanałów, a także na oddzielnym zbiorze 251 i 93 punktów. Korzystaliśmy z identycznej magnetyzacji, tej samej powierzchni STL i warunku Robina. Dwie siatki objętości skończonych miały 23³ i 46³ komórek. Wspólna część pola otwartego znika w różnicy między pudełkami, więc porównujemy wektory poprawki w dokładnie tych samych miejscach.

| Bok | Oszacowanie błędu w kanałach względem otwartej przestrzeni | RMS zmiany pola w kanałach względem 120 nm | RMS zmiany w ściankach względem 120 nm |
|---:|---:|---:|---:|
| 80 nm | 1824,3 A/m | 1298,0 A/m | 1334,9 A/m |
| 120 nm | 524,5 A/m | 0 | 0 |
| 160 nm | 219,9 A/m | 303,8 A/m | 306,5 A/m |
| 200 nm | 112,4 A/m | 411,0 A/m | 414,0 A/m |
| 240 nm | 65,0 A/m | 458,2 A/m | 461,3 A/m |

Pierwsza kolumna liczb obejmuje również oszacowanie błędu dyskretyzacji poprawki. Kolejne kolumny opisują RMS wektorowej różnicy pól. Dla 120 → 240 nm 93 dodatkowe punkty w kanałach dały zmianę 455,6 A/m RMS, a 251 punktów w materiale 457,6 A/m RMS. Powiększenie domeny nadal poprawia przybliżenie. Przy przyjętych tolerancjach dla tego stanu granice 120 nm są wystarczające.

**Druga metoda obliczeniowa.** Współrzędne sześcianu przeskalowano przez połowę jego boku a do przedziału [−1,1]. Rozwiązaliśmy zadanie harmoniczne metodą Galerkina w tensorowej bazie wielomianów Legendre’a. Człon brzegowy w postaci słabej wynosi 2∫∂B u v, a obciążenie ∫∂B (a **H**∞·**n** − 2φ∞)v. Użyliśmy ładunków w środkach trójkątów STL bez rozkładania ich na pomocniczą siatkę. Sprawdziliśmy stopnie 7 i 13 z kwadraturą odpowiednio 10 i 17 punktów na oś ściany. Dla rozwiązania wzorcowego u = x + yz największy błąd składowej gradientu w 40 punktach wyniósł 3,11 × 10⁻¹⁴. [Kwadratura Gaussa–Legendre’a](https://numpy.org/doc/1.26/reference/generated/numpy.polynomial.legendre.leggauss.html)

Dla 120 nm dwa sposoby dyskretyzacji różniły się o 0,50 A/m RMS w kanałach i 0,41 A/m RMS w materiale. W metodzie Galerkina zmiana stopnia 7 → 13 dała w kanałach 3,76 A/m RMS. Po podwojeniu rozmiaru metoda Galerkina wskazała 458,64 A/m RMS zmiany pola w kanałach. Obydwie metody rozwiązują to samo zadanie fizyczne dla ustalonego namagnesowania. Ten test ocenia wpływ granicy. Kontrola docelowej symulacji wymaga porównania również w reprezentatywnych stanach po relaksacji lub podczas dynamiki.

## Od powierzchni do wspólnej siatki Tet4

Próba importu GEO z parametryzacją powierzchni 63 816 trójkątów zakończyła się błędem `Wrong topology of boundary mesh for parametrization`. Prototyp przekazuje każdą składową jako dyskretną powierzchnię Gmsh, zachowuje triangulację i wykorzystuje tę samą powierzchnię jako brzeg materiału i otwór w powietrzu. Ścieżka budowy objętości w tym demonstratorze zakłada rozłączne, niezagnieżdżone bryły. Zamknięte puste przestrzenie wymagają osobnych objętości powietrza i przypisania powłok według ich głębokości. [Parametryzacja STL w Gmsh](https://gmsh.info/doc/texinfo/#t13)

Dla ściany o lokalnej grubości t rozmiar wyjściowy to h₀ = t/3, a w kanale o szerokości g przyjmujemy h = g/4. W materiale promień R oszacowano na podstawie zmiany normalnych sąsiednich trójkątów, z pominięciem skoków powyżej 45°. Dla rozpiętości próbki D i strzałki łuku δ = min(0,05 h₀, 0,001 D) stosujemy

$$
h=\min\{h_0,\;2\sqrt{2R\delta-\delta^2}\},\qquad 0<\delta<R.
$$

Dla braku wiarygodnego promienia pozostaje h₀. Dla każdego zaakceptowanego odcinka Sᵢ prototyp buduje żądanie rozmiaru zależne od odległości punktu od odcinka. We wzorze poniżej wszystkie długości są w nm.

$$
h_{\rm req}(\mathbf x)=\min\left(8,\min_i\{0{,}70\,h_i+
0{,}32\max[0,d(\mathbf x,S_i)-\min(1,0{,}70\,h_i)]\}\right).
$$

Współczynniki 0,70 i 0,32 to parametry próbne pola rozmiarów. Wartości zapisano co 1 nm wewnątrz centralnego sześcianu 64 nm. W dodatkowej warstwie powietrza rozmiar rośnie od wartości na najbliższym punkcie tego sześcianu o 0,32 nm na każdy nm odległości, do maksimum 8 nm. Gmsh interpoluje pole `Structured`. Pomiar gotowych elementów pozwala sprawdzić, czy siatka osiągnęła cel. [Dokumentacja pola Structured](https://gmsh.info/doc/texinfo/gmsh.pdf#page=334)

### Wynik w wybranym airboxie 120 nm

Weryfikacja korzysta z oddzielnej próby 517 punktów startowych przed selekcją. Trójkąty startowe z pomiarów kontrolnych wykluczono z obu zbiorów sterujących zagęszczeniem. Pierwszy zestaw wykorzystuje 491 odcinków. Drugi dodaje sondy z puli 1536 nowych punktów startowych, usuwa powtórzenia i odkłada przypadki `review`. Pozostaje 2455 odcinków. Odcinki kontrolne mierzymy bez zmiany progów na wszystkich trzech siatkach.

| Sterowanie | Tet4 | DOF P2 | Grubość ścianek | Grubość i krzywizna | Kanały | Mediana najdłuższej cięciwy w ściance |
|---|---:|---:|---:|---:|---:|---:|
| Bazowe | 361 689 | 494 969 | 183/251 | 109/251 | 91/93 | 0,916 nm |
| 491 odcinków | 718 039 | 952 299 | 247/251 | 181/251 | 93/93 | 0,645 nm |
| 2455 odcinków | 1 206 845 | 1 589 821 | 251/251 | 212/251 | 93/93 | 0,498 nm |

Każdy przekrój w tabeli leży wewnątrz obszaru |x|, |y|, |z| < 17 nm. Sprawdzono ciągłe pokrycie odcinka przez właściwy ośrodek, minimum trzech tetraedrów w materiale lub czterech w kanale oraz limit długości najdłuższego fragmentu przypadającego na jeden tetraedr. W najgęstszej siatce po włączeniu okolic krawędzi komórki pełny test przechodzi **406/502** przekrojów ścianek i **149/149** kanałów. Obszary bliskie cięciu wymagają oddzielnej kontroli.

Przy każdym z trzech wariantów wszystkie 110 328 trójkątów wejściowych wystąpiły dokładnie na styku obu ośrodków. Zgadzały się też identyfikatory składowych, objętości, spójność trzech brył i powietrza. Każdy tetraedr miał dodatnią objętość. W najgęstszej siatce pozostało 21 647 elementów o wskaźniku jakości q = 12(3V)^(2/3) / Σℓ² poniżej 0,1. Suma biegnie po sześciu krawędziach. Wartość 0,1 służy diagnostyce kształtu.

W oddzielnych próbach na pudełku 64 nm włączenie optymalizacji Gmsh dało m.in. dwie siatki ze zduplikowanymi tetraedrami. Wykryto odpowiednio cztery i jedną ścianę należącą do ponad dwóch elementów. Oba wyniki odrzucono. Porównanie w tabeli dotyczy trzech siatek z wyłączoną końcową optymalizacją Gmsh i włączoną kontrolą topologii. Odrzucone przypadki oraz wstępne porównanie dla 64 nm znajdują się w `summary.json`.

## Jak włączyć metodę do Fullmaga

1. Powiązać `ImportedGeometry` z próbkowaniem powierzchni po zastosowaniu transformacji, jawnej skali, identyfikatora obiektu i materiału. Klucz pamięci podręcznej powinien obejmować zawartość STL, transformację, parametry materiałowe, stan początkowy i wersję algorytmu.
2. Zachować wspólny estymator granic i interfejs akceptacji zmiany Universe. Dla jednorodnej magnetyzacji można rozpocząć od powierzchni. Dla zmiennych tekstur trzeba użyć źródeł objętościowych i skoków na interfejsach na zgodnej siatce próbnej.
3. W obszarach o małych i wydłużonych trójkątach porównać krzywiznę wyznaczoną z sąsiednich normalnych z dopasowaniem powierzchni w kilku skalach. Odróżniać załamanie, ścianę, wąską szyjkę i błąd eksportu. Jeśli potrzebna jest ponowna triangulacja, kontrolować przesunięcie powierzchni, zmianę objętości, liczbę składowych, zachowanie otworów i dostępność kanałów.
4. Dodać lokalne iteracje po pomiarze najdłuższych cięciw, sprawdzać jakość elementów i szacować DOF P2 przed kosztownym generowaniem. Używać oddzielnej próby do odbioru. Wskazywać na modelu niedostatecznie rozdzielone miejsca. Przy nieosiągnięciu kryteriów pokazać użytkownikowi wynik częściowy, wymagany budżet oraz listę problemów.
5. Po spełnieniu warunków geometrii i budżetu wykonać pełny test interpolacji pola oraz porównać pole i energię przy dalszym zwiększeniu domeny i rozdzielczości. Zweryfikować natywne FEM CPU i GPU na tej samej zapisanej siatce. Przed zmianą publicznego zachowania trzeba objąć także eksport skryptu, raport pochodzenia danych i interfejs podglądu.

## Odtworzenie

Kod korzysta z prywatnych funkcji [Fullmaga w wersji 7045999d](https://github.com/MateuszZelent/fullmag/tree/7045999dcbeabe109ec6a33798c04aa569f5d4b0). Środowisko próby zawierało Python 3.10.12, NumPy 2.2.6, SciPy 1.15.3, Gmsh 4.15.2 i Matplotlib 3.10.9. Pliki `*.npz` zawierają współrzędne `nodes_m`, indeksy `tets`, identyfikatory `parts` oraz indeks powietrza `air_part`. Współrzędne są w SI. Pliki `*.checks.json` zawierają wyniki pojedynczych sond. Prefiks `gyroid-47` oznacza podział pomocniczej siatki użytej do eksportu STL, a nie liczbę elementów FEM.

W tym katalogu można od razu sprawdzić zapisane pomiary poleceniem `python3 -B evidence.py`. Dane tego sprawdzianu są również w archiwum. Siatki objętościowe i pełne logi znajdują się w archiwum. Do ponownego przygotowania głównego porównania należy wskazać w `PYTHONPATH` katalog `packages/fullmag-py/src` tej wersji Fullmaga oraz użyć środowiska z jego zależnościami. Poniższe polecenia uruchamia się w osobnej kopii tego katalogu lub rozpakowanego zestawu.

```sh
export PYTHONPATH=/sciezka/do/fullmag/packages/fullmag-py/src
export OMP_NUM_THREADS=1
export OPENBLAS_NUM_THREADS=1
python3 -B probes.py --unit-m 1 gyroid-23.stl gyroid-35.stl gyroid-47.stl
python3 -B independent.py
python3 -B dense.py
python3 -B airbox.py
python3 -B larger.py
python3 -B galerkin.py
python3 -B convergence.py
python3 -B discrete.py 47 --raw --selected
python3 -B discrete.py 47 --raw --refine --selected
python3 -B discrete.py 47 --raw --refine --expanded --selected
python3 -B measure.py 47/volume-raw-selected 47/refined-raw-selected 47/expanded-raw-selected
python3 -B summary.py
python3 -B evidence.py
python3 -B sections.py volume-raw-selected expanded-raw-selected
```

Dla własnego binarnego STL można uruchomić `probes.py --unit-m SKALA plik.stl`. Skala dla współrzędnych w nanometrach wynosi `1e-9`. Pozostałe skrypty odtwarzają opisany eksperyment z gyroidem, jego konkretnym rozmieszczeniem, stanem M i wybranym pudełkiem. Przy innej wersji Gmsh liczba i topologia elementów mogą się zmienić. Dokładne wartości w `evidence.py` dotyczą zapisanej serii referencyjnej.

Kod, wejścia, surowe wyniki i raporty z kontroli zebrano w `Fullmag-STL-gyroid-prototyp.zip`.
Katalog względem `FULLMAG_RESULTS_ARCHIVE_ROOT` to `2026-12-10/PR725-FEM-airbox`.
Pakiet ma 124 844 148 bajtów i SHA-256 `7303b82f34d0e49a828238fda25295d2f7644380694c9820621c3c2986aa5deb`.
