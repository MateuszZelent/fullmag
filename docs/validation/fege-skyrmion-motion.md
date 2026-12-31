# Ruch skyrmionu w FeGe pod wpływem prądu

## Co zmierzono

[Song i in., Nature Communications 15, 5614 (2024)](https://doi.org/10.1038/s41467-024-49976-6) wyznaczali prędkość z nachylenia zależności położenia od **sumy czasów włączenia prądu** dla 15–30 impulsów. Współrzędne mierzyli między impulsami w mikroskopie Lorentza. Ich stosunek odległości do czasu uwzględnia ruch swobodny. W Fullmag pojedynczy impuls trwa 5 ns. Zegar fizyczny biegnie także po jego zakończeniu. W dalszej części d = x(0) − x(t) jest dodatnie w kierunku elektronów. Wartość d(t)/5 ns ma sens jako odpowiednik prędkości doświadczalnej dopiero po ustaniu ruchu i przy powtarzalnych impulsach.

| Źródło | Obserwacja | Sposób porównania |
|---|---|---|
| Rys. 2a | 84,7 GA/m², 17 położeń, 16 impulsów | Regresja z wyrazem wolnym daje 53,22 m/s |
| Rys. 2b i tekst | ok. 50 m/s przy ok. 86,9 GA/m² | Punkt orientacyjny 250 nm na impuls, bez przypisywania go pojedynczemu znacznikowi |
| Rys. 2c | ok. 8 × 10⁻¹⁰ m³/(A·s) | Nachylenie w zakresie płynięcia dla różnych długości impulsów |
| Rys. 3c | Symulacja przy 150 mT i 57 GA/m² | Około 40 nm podczas impulsu, kolejne 85 nm po nim. Krzywa przekracza 145 nm i cofa się |
| Suplement, S9 | Model analityczny przy 100 mT | Sprawdzenie równań i stałej czasowej |
| Suplement, S15 | Sześć regresji, 16,76–39,12 m/s | Autorzy nie przypisali prądów poszczególnym liniom |

W doświadczeniu stosowano głównie 234 mT i temperaturę bazową 95 K. Dokładne pole każdej kropki na rys. 2 nie jest podane. W symulacji przyjmujemy to samo pole dla wszystkich trzech prądów. Model jest deterministyczny, bez szumu cieplnego i ciepła Joule’a. Metody autorów pomijają energię odmagnesowania w podanym funkcjonale. Tę samą decyzję podjęto w tym teście. Średnica obszaru z ujemnym m_z w środkowej warstwie przy 234 mT to zaledwie 12,77 nm (32 komórki po 4 nm²). Porównanie tego wyniku ze średnicą kontrastu LTEM wymaga modelu obrazowania.

### Odczyt rysunku

[Skrypt odczytu](../../examples/digitize_fege.py) wymaga [suplementu](https://pmc-oa-opendata.s3.amazonaws.com/PMC11224351.1/41467_2024_49976_MOESM1_ESM.pdf) oraz [pliku PDF artykułu](https://pmc-oa-opendata.s3.amazonaws.com/PMC11224351.1/PMC11224351.1.pdf) o wskazanym w skrypcie SHA-256. Rys. 2a zawiera skalę 200 nm o szerokości 116 pikseli po wyrenderowaniu w 600 dpi. Zmiana odczytu długości skali o ±2 piksele zmienia prędkość do ok. 52,31–54,15 m/s. W panelu b skrypt wykrywa powtarzalny refleks na niebieskich znacznikach. Dwa piksele oryginalnego rastra odpowiadają ok. 0,38 GA/m² i 0,40 m/s. To miara czułości na odczyt, nie przedział ufności. Nakładające się znaczniki mogą być pominięte. [Współrzędne](../../public_docs/site/_static/tutorials/skyrmion-fege/song-figures.json) są odczytem wykresu. Autorzy udostępniają dalsze dane na żądanie.

## Audyt implementacji

- [Wejście Python](../../examples/skyrmion_fege.py) → `ProblemIR` z energią wymiany, objętościowym DMI i Zeemanem. Do `b_ext` trafia B w teslach. W obliczeniu niezależnym B = μ₀H. Zapis energii Zeemana w Methods ma znak dodatni. Zastosowaliśmy −MₛB·m, tak aby stan równoległy do dodatniego pola miał niższą energię. Z wymiaru gęstości energii wynikają A = 3,25 pJ/m, D = 0,583 mJ/m², okres spirali 4πA/|D| = 70,05 nm. W pracy jednostki obu współczynników są niespójne wymiarowo.
- [Planer](../../crates/fullmag-plan/src/spin_torque.rs) wybiera w FDM `zhang_li.mumax3.v1`. Zgodnie z [notą 0990](../physics/0990-mumax-standard-problem-5-fdm-validation.md) [C ABI](../../backends/fdm/api/c_api.cpp) zawiera dzielnik 2, a [CUDA FP64](../../backends/fdm/gpu/cuda/integrators/llg_fp64.cu) używa niepodzielonej przez 2 różnicy sąsiadów z periodycznością x. Razem dają pochodną centralną. Dla wektora a = u∂ₓm wynik jawny wynosi [(1+αβ)a⊥ + (α−β)m×a]/(1+α²), gdzie u jest dodatnią wartością prędkości dryfu. Prąd ładunku w +x przemieszcza rdzeń w −x.
- [Suplement, równania 1–2](https://pmc-oa-opendata.s3.amazonaws.com/PMC11224351.1/41467_2024_49976_MOESM1_ESM.pdf) oraz [dokumentacja MicroMagnetic.jl](https://magneticsimulation.github.io/MicroMagnetic.jl/stable/equations/) dają u = gPμ_BJ/(2eMₛ) co do modułu. Przyjmujemy g = 2. W operatorze kompatybilnym z MuMax3 występuje dodatkowe dzielenie przez 1+β². Dla zgodnej prędkości wejście `degree` wynosi 0,7(1+0,1336²) = 0,712494272. Fizyczne P pozostaje 0,7. Różnica skali wynosi 1,785% w stosunku do poprzedniego wariantu. Nie zmieniano wersjonowanego operatora.
- [Niezależna kontrola](../../examples/verify_fege_fields.py) sumuje każde wiązanie i→j wzdłuż dodatniej osi e raz. Przy kroku h wkłady to Ah|mⱼ−mᵢ|² i −Dh² e·(mᵢ×mⱼ). W y i z brakuje wiązań poza próbką. Pole otrzymano przez różniczkowanie po obu spinach i podzielenie przez −Mₛh³. Sprawdzono gradient różnicami skończonymi także na brzegu i przy szwie x. W początkowej, kończącej impuls i ostatniej klatce `exp2` i `recovery5` różnica sumy z Zeemanem względem GPU nie przekracza 6 × 10⁻³¹ J. Maksimum |m×B_eff| przed impulsem to odpowiednio 9,98 i 9,94 µT przy tolerancji 10 µT.
- W środkowej warstwie zastosowano moment ze znakiem gęstości topologicznej. Niezależnie uśredniono po całej grubości położenie z wagą max(−m_z,0), w x za pomocą średniej kołowej. Dla `exp2` po 5 ns otrzymano 47,35 wobec 47,34 nm, po 15 ns oba odczyty dają 62,01 nm. Rozrzut x między warstwami dla środka obszaru odwróconego wynosi do 0,11 nm w tych klatkach.

## Kontrola fizyki powrotu

W modelu sztywnego przesunięcia poprzeczny potencjał harmoniczny daje po impulsie z(t) = z(5) exp[−(t−5)/τ], gdzie z oznacza **moduł odchylenia w y**, a czas mierzymy w ns. Równanie podłużne przy braku pinningu daje d(t) + s z(t) = d∞ z s = |G|/(αDₓₓ). Wymaga powrotu na tę samą oś, braku siły w x oraz w przybliżeniu stałego kształtu. Zmiana znaku prędkości podczas swobodnego powrotu na rys. 3c przeczy opisowi tej krzywej pojedynczą eksponentą.

W S9 przy 100 mT wartości G = 4π, Dₓₓ = 1,2·4π, α = 0,0167 i k = 25,6 ns⁻¹ dają τ = (G²+α²Dₓₓ²)/(αDₓₓk) = 24,50 ns. Jednocześnie z równania (13) wynika s = 49,90. Wykresy S9b–c od 8 do 80 ns pokazują orientacyjnie wzrost X z 65 do 210 nm i spadek Y z 5,5 do 0,3 nm, czyli s ≈ 28. Tych odczytów i równania nie da się jednocześnie uzgodnić podanymi stałymi. Ten test ilorazu nie zależy od P ani prądu. Różnych pól nie można porównywać przy jednej stałej czasowej.

Dla niezależnej kontroli czasowej dopasowano d od z i log(z) od t wyłącznie w przedziale 5–15 ns. Przy 150 mT dopasowania przewidują po 125 ns odpowiednio 200,79 i 306,51 nm dla 57 i 86,9 GA/m². GPU daje 200,50 i 305,74 nm. Jest to test na późniejszych klatkach tych samych przebiegów. Dla 234 mT prognozę z toru 1 µm zapisano w planie przed odczytem długiej trajektorii dla okresu 200 nm.

### Wynik kontroli na GPU

| Kontrola | Wynik | Znaczenie |
|---|---|---|
| `rhs2`, dwa kroki RK45 po 10 fs, 375 000 komórek | Błąd względny normy L₂ prawej strony 3,29 × 10⁻⁸ z prądem i 2,65 × 10⁻⁷ bez prądu | Różnica końcowa podzielona przez dt wobec niezależnego równania Gilberta w znormalizowanym środku kroku. Sprawdzono zarówno pole, jak i moment spinowy po konwersji P |
| `long2` wobec `exp2` | Różnica d poniżej 0,001 nm po 5, 10 i 15 ns | Skrócenie okresu z 1 µm do 200 nm daje pomijalny efekt w sprawdzonym oknie dla czystego toru. Brak takiej gwarancji dla powtarzanych defektów |
| Prognoza 125 ns przy 234 mT, 86,9 GA/m² | 182,39 nm z pierwszych 15 ns, 181,34 nm z GPU, różnica 0,58% | Potwierdzona skala czasowa ruchu po impulsie |
| `long2`, 100–125 ns | Dodatkowe 21,54 nm, czyli 11,88% odległości końcowej. Odchylenie w y nadal 3,06 nm | Warunek 5% nie jest spełniony. 36,27 m/s po podzieleniu przez 5 ns to wynik przejściowy |
| Regresja 5–125 ns | τ = 204,01 ns, s = 54,56, d∞ = 348,54 nm | Ekstrapolacja odpowiada 69,71 m/s dla poprzedniego wariantu P. Pozostaje o 39% powyżej 50 m/s. W pełni swobodny powrót nie tłumaczy niższej prędkości doświadczalnej |

Odczyt po 15 ns zaniżał odległość o 119,33 nm względem bezpośrednio policzonych 125 ns. Stanowi to 63,5% pierwotnej różnicy 250 − 62,01 nm. Przyjęcie późniejszego czasu dobranego tak, by uzyskać 250 nm na rosnącej trajektorii, nie byłoby testem zgodności. Warianty 200 nm mają kontrolę położenia po przejściu przez granicę. Odległość mierzymy z rozwiniętej współrzędnej x. Największy krok między zapisami w `long2` wynosi 47,34 nm przy półokresie 100 nm.


## Porównanie ilościowe z doświadczeniem

Dla każdego prądu w chwili wyłączenia obliczamy d + |G|·|Δy|/(αDₓₓ) i dzielimy przez 5 ns. Współczynniki G i Dₓₓ obliczamy **z magnetyzacji przed impulsem**, bez dopasowania do pomiarów. Całkujemy m·(∂ₓm × ∂ᵧm) i |∂ₓm|² w całej objętości. W ilorazie skracają się czynniki objętości i h⁻². Pochodne są centralne z periodycznym x i jednostronne na skraju y. Ten dyskretny G służy wyłącznie do projekcji. Raport Q używa kątów bryłowych. Współczynnik s = 55,07 w kontroli `long2` dobrze zgadza się z 54,56 z długiej trajektorii. Projekcja z klatki po 5 ns daje 347,89 nm, dopasowanie czasowe na 125 ns daje 348,54 nm. Oba szacunki zależą od modelu powrotu.

| J (GA/m²) | d po 5 ns (nm) | d po 15 ns (nm) | Projekcja czystego toru (m/s) |
|---:|---:|---:|---:|
| 57,0 | 31,57 | 41,13 | 46,42 |
| 70,0 | 38,79 | 50,64 | 56,67 |
| 86,9 | 48,18 | 63,15 | 70,62 |

Po przeliczeniu konwencji P odległość 47,34 nm wzrosła do 48,18 nm, zgodnie ze skalą poprawki. Dla tej samej pierwotnej konwencji 2,5 nm zamiast 2 nm daje odpowiednio 46,28 i 60,34 nm w czasach 5 i 15 ns. Odchylenie po 15 ns to 2,70%. Krok maksymalny skalowano z h² (0,25 i 0,16 ps), więc jest to wspólna kontrola dyskretyzacji przestrzennej i czasowej. Przy 5 nm rdzeń zanika. Nie wykazano zbieżności dla całej trajektorii ani dla każdego rozkładu defektów.

Regresja przez zero dla trzech projekcji daje 8,1204 × 10⁻¹⁰ m³/(A·s), o 1,51% powyżej przybliżonej wartości z rys. 2c. Przy J w GA/m² równanie v = 0,81204 J + b ma prędkość w m/s. Doświadczalny wyraz wolny b = −22,16 m/s jest średnią reszt z 31 widocznych znaczników w zakresie 55 ≤ J < 78. Pozostałe punkty nie zmieniają ani nachylenia, ani b. Zbiór wybrano po obejrzeniu wykresu. Jest to retrospektywne sprawdzenie modelu, bez niezależnej próby doświadczalnej. Stała nie wyznacza siły pojedynczego defektu. Ekstrapolowanie do v = 0 dałoby 27,3 GA/m² zamiast znanego progu 42,4 GA/m². Model liniowy stosujemy wyłącznie w zakresie płynięcia.

| Test poza dopasowaniem b | Wynik |
|---|---|
| Rys. 2b, 7 widocznych znaczników J ≥ 80 GA/m² | MAE 3,30 m/s, RMSE 3,63 m/s, maksymalny błąd względny 11,86% |
| Tekst pracy, ok. 86,9 GA/m² | 48,41 wobec ok. 50 m/s, różnica −3,18% |
| Rys. 2a, 84,7 GA/m² | 46,62 wobec 53,22 m/s z położeń, różnica −12,39% |

Rys. 2a i punkt z tekstu mogą pochodzić z tej samej serii co rys. 2b. Nie należy dodawać ich do liczby niezależnych punktów testowych. Próg 20% przeszedł model po kalibracji. Osobną ocenę bezpośredniego ruchu z defektami podajemy poniżej.

## Porównanie z symulacjami MicroMagnetic.jl

W Methods autorzy wskazali [MicroMagnetic.jl, poz. 37](https://arxiv.org/abs/2406.16064). Poniższe wyniki uzyskano w Fullmag. W pracy brak dokładnej mapy, promienia, liczby i ziarna losowego defektów. Ich energię zapisano jako +K m_z². W [redukcji energii Fullmag](../../backends/fdm/gpu/cuda/runtime/reductions_fp64.cu) występuje −Ku1 m_z², dlatego na zadanych komórkach podano Ku1 = −K. Wartości 2 × 10⁴ w podpisie rys. 3 i 2 × 10⁵ w Methods traktujemy jako J/m³ zgodnie z wymiarem gęstości energii. W obu miejscach autorzy wydrukowali A/m³.

Próby pilotażowe używają okresu 1 µm, komórek 5 nm, 1000 jednowęzłowych defektów w 3D i minimalnej odległości 15 nm także przez szew. Losowanie z odrzucaniem i ziarnem 2024 daje jedną powtarzalną mapę. Przy 150 mT i J = 57 GA/m² w każdym wariancie porównania zachowano oryginalne `degree = 0.7`, co izoluje zmianę K. Osobna próba bez defektów z przeliczeniem P daje po 125 ns 204,09 nm wobec 200,50 nm. Użycie 5 nm zamiast 2 nm w tej serii ogranicza zakres wniosków.

Rys. 3c odczytano co 5 ns od 5 do 125 ns, w środku widocznego pasma znaczników, bez dopasowania osi czasu lub amplitudy. Grubość znaczników daje niepewność odczytu rzędu kilku nm. Stąd przybliżone 129 nm na końcu wykresu oraz ok. 125 nm z sumy 40 + 85 nm w tekście. Dla słabszych defektów d(5) = 35,11 nm, dalszy ruch wynosi 98,60 nm, a d(125) = 133,71 nm. Różnice względem liczb z tekstu wynoszą −12,2%, +16,0% i +7,0%. Maksimum 153,49 nm przy 65 ns poprzedza maksimum wykresu, około 150 nm przy 70–75 ns. Następuje ruch powrotny. Moduł przesunięcia poprzecznego 3,42 nm przy wyłączeniu jest o około 32% mniejszy od opisu. Nie udało się odtworzyć obu składowych z tolerancją 20%.

Dla 25 czasów błąd średni bezwzględny spada z 31,41 nm bez defektów do 10,24 nm przy K = 20 kJ/m³. RMSE maleje z 39,94 do 12,06 nm. To zgodność trajektorii podłużnej w skali wykresu. Nie każdy punkt spełnia tolerancję. Po 125 ns trwa ruch oscylacyjny, więc odczyt ma znaczenie dla tej konkretnej chwili. Zwiększenie K do 200 kJ/m³ w pierwszej próbie pozostawiło 98,25 µT po relaksacji zamiast wymaganych 10 µT. Tę próbę zachowano w manifeście jako `pin200` i wyłączono z porównania.

Po podniesieniu limitu kroków dla `pin200relaxed` maksimum |m×B_eff| wynosi 9,997 µT. Przy wyłączeniu prądu d = 16,76 nm, a po 125 ns d = −20,72 nm. MAE = 132,13 nm. Zmiana samej siły defektów zmienia kierunek przesunięcia końcowego. Nie dowodzi to wyboru K przez autorów.

### Kontrola na S8 bez zmiany mapy

Na [rys. S8](https://pmc-oa-opendata.s3.amazonaws.com/PMC11224351.1/41467_2024_49976_MOESM1_ESM.pdf#page=15) autorzy pokazali dwa kolejne przebiegi dla 5 ns. Przyjęto 150 mT jak w głównej symulacji, ponieważ podpis S8 nie wymienia pola. Ponownie użyto mapy z `pin20`. Odczytano 29 wartości od 10 do 150 ns co 5 ns, pomijając linię pionową przy wyłączeniu. W kontroli bez prądu maksymalny dryf przez 150 ns wyniósł 0,453 nm.

| J (GA/m²) | Odczyt S8 po 150 ns (nm) | Fullmag po 150 ns (nm) | MAE (nm) | RMSE (nm) |
|---:|---:|---:|---:|---:|
| 9,5 | ≈0 | −36,87 | 32,46 | 35,45 |
| 38 | ≈36 | 78,85 | 45,60 | 49,02 |

Obie próby nie odtwarzają publikacji ilościowo. Trafienie odległości końcowej z rys. 3c na jednej mapie nie przewiduje niższych prądów. Różne lokalne minima potencjału mogą powodować taki efekt. Potrzebne byłyby pozycje i rozmiary defektów, znak i wartość K oraz wyjściowa konfiguracja użyta dla każdego impulsu. Istotna pozostaje zależność od siatki. Defekt jednowęzłowy 5 nm ma 15,625 razy większą objętość niż defekt 2 nm. Porównanie różnych rozdzielczości z defektami nie izoluje błędu siatki.

### Bezpośrednia próba z defektami przy polu doświadczalnym

Przy 234 mT, 86,9 GA/m² i 2 nm wybrano 200 defektów na okresie 200 nm, minimalną odległość 15 nm, seed 2024 i K = 200 kJ/m³. Gęstość liczbowa odpowiada eksperymentowi numerycznemu na torze 1 µm. Zmieniła się objętość defektów. To założenia próbne, a nie odtworzona mapa materiału. W `pinned2` uzyskano 257,48 nm po 245 ns (51,50 m/s po podzieleniu przez 5 ns), ale po wyczerpaniu 500 000 kroków przygotowania maksimum |m×B_eff| wynosiło 153,51 µT. Tę pozorną zgodność wyłączono z kwalifikacji.

Interfejs zarządzanego GPU ogranicza relaksację BB w FDM do kwalifikowanego przypadku wielowarstwowego. Żądanie `pinnedZero` odrzucono przed obliczeniami. Nie wykonano `pinnedBB`. Pozostawiono LLG i ustalono położenie z **samej energii stanu bez prądu**. Dla każdego przesunięcia o n komórek w x sumowano Kh³m_z² w punktach defektów z początkowej klatki `long2`. Najbliższe minimum po stronie spadku znajdowało się przy n = −6 (−12 nm). Energia była niższa o 2,44 zJ niż w środku. W `prepared2` równoważnie przesunięto periodycznie wszystkie punkty o +6 komórek względem nieruchomego ziarna. Zachowano ich odległości i siłę. Zmieniono zatem położenie początkowe względem defektów i limit relaksacji. Nie jest to para różniąca się wyłącznie tolerancją.

Po przygotowaniu osiągnięto 10 µT. W trakcie kontroli bez prądu przez 15 ns największe przesunięcie środka w czterech klatkach wyniosło 0,246 nm. Bezpośrednio przed impulsem maksimum momentu wzrosło do 45,0 µT, więc stan nie był idealnie stacjonarny. Zachowano ciągłość pola między kontrolą i impulsem. Raport rozpoczyna zegar od włączenia prądu, pomijając przygotowanie i kontrolę. Po wyłączeniu rejestrowano pola co 15 ns zamiast 5 ns, bez zmiany kroku maksymalnego 0,16 ps. Ruch mniejszy niż pół okresu między zapisami to warunek prawidłowej interpretacji trajektorii.

Bezpośredni wynik `prepared2` wynosi 48,90 nm w chwili wyłączenia prądu, 198,08 nm po 125 ns i 273,18 nm po 245 ns. W końcowych 60 ns przesunięcie zwiększa się o 32,50 nm, czyli 11,90% wartości końcowej. W 245 ns pozostaje 2,26 nm odchylenia poprzecznego. Z tego względu iloraz 54,64 m/s (różnica +9,27% do 50 m/s) jest wielkością przejściową. Przetestowana mapa defektów powtarza się po 200 nm, więc podczas tej próby rdzeń wielokrotnie oddziałuje z częścią tych samych defektów. To istotne ograniczenie wobec rzeczywistej próbki o długości około 10 µm. Nie ma podstaw do twierdzenia, że bez kalibracji odtworzono średnią po 15–30 impulsach, próg depinningu, anihilację czy rozkład prędkości. Niezależne potwierdzenie wymaga pełnych danych pomiarowych i parametrów modelu defektów. Wydłużenie jednego przebiegu nie uzupełni tych informacji.

W sumie zapisano 15 nowych przebiegów FDM GPU FP64. Nie zmieniano implementacji solvera. Niezależne przeliczenie energii ze skrajnych klatek w każdej próbie daje różnicę do 4 × 10⁻³¹ J. Kontrola prawej strony dotyczy dwóch krótkich kroków, więc sama nie potwierdza dokładności długiego całkowania.

### Jak odtworzyć wynik

Z katalogu repozytorium z działającą grupą Docker DEV, katalogiem wyjścia `examples` i portem 3496 można wykonać poniższy zestaw. Dla każdej próby należy wybrać nowy, pusty katalog. Generator odrzuca istniejące ścieżki.

```bash
python3 examples/prepare_fege_validation.py long2
just docker-dev-script examples/fege_validation/long2/long2.py "$PWD" 3496
python3 examples/analyze_skyrmion_fege.py examples/fege_validation/long2/long2.zarr --unwrap-x
python3 examples/verify_fege_fields.py examples/fege_validation/long2/long2.zarr
python3 examples/compare_skyrmion_fege.py public_docs/site/_static/tutorials/skyrmion-fege
```

Skrypt analizy wymaga pakietu Fullmag, NumPy i Zarr. Dla `rhs2` użyć tylko weryfikatora pól, gdyż próba nie ma impulsu 5 ns. W [manifeście](../../public_docs/site/_static/tutorials/skyrmion-fege/validation.json) znajdują się identyfikatory, żądana i uzyskana realizacja, skróty SHA-256, miary z pól i parametry wejściowe. [Raporty](../../public_docs/site/_static/tutorials/skyrmion-fege/) można otworzyć w module Analysis. Tych 15 prób dotyczy wyłącznie FDM GPU FP64. Osobną kontrolę z FEM GPU opisano poniżej. Nie porównywano wyników z CPU.

## Trzy impulsy na siatce 2 nm

Dalsze porównanie dotyczy **symulacji** Song i in. w MicroMagnetic.jl. Dla rys. 3c przyjęto Bz = 150 mT. Taką samą wartość założono dla S8a i S8b. Warunki pomiaru z rys. 2 są inne. W obliczeniach pominięto demagnetyzację i fluktuacje termiczne. Kierunek prądu konwencjonalnego to +x. Dla obu składowych przesunięcia w plikach CSV odejmujemy położenie bieżące od początkowego.

Dla Ms = 384 kA/m, P = 0,7 i β = 0,1336 w równaniu 2 suplementu prędkość spinowa wynosi $u=P\mu_B J/(e M_s)$, czyli 6,01449 m/s przy 57 GA/m². W [operatorze FDM](../../backends/fdm/api/c_api.cpp) `zl_mumax3_central_v1` współczynnik zawiera dzielnik $1+\beta^2$. W [generatorze wejścia](../../examples/prepare_fege_validation.py) parametr `degree` wynosi zatem $0{,}7(1+\beta^2)=0{,}712494272$. W [FEM](../../backends/fem/gpu/cuda/interactions/stt/stt_kernels.cu) użyto `zhang_li.fullmag.v2`, `zl_central_reference_v1`, $g=2$ i `degree=0.7`. W obu przypadkach `current_density` pozostaje w A/m². Zmiana konwencji przeliczenia zwiększa $u$ jedynie o 1,785%. Krótki test na tej samej teksturze Blocha po odjęciu precesji i tłumienia potwierdza znak i skalę momentu. Nie wykazał błędu współczynnika w solverach.

[Generator](../../examples/prepare_fege_2nm.py) wyznacza 1000 środków defektów oddalonych o co najmniej 15 nm, wliczając najbliższy obraz periodyczny w x. Siatka ma 500 × 50 × 75 komórek o boku 2 nm. Każdy defekt zajmuje komórkę centralną i 18 sąsiadów połączonych ścianą lub krawędzią. Do [modelu](../../examples/skyrmion_fege.py) w generatorze dodajemy składnik gęstości energii $+K m_z^2$ przez próbkowane pole materiałowe `Ku1 = -20000.0` w J/m³ z osią z, zerowe poza defektami. Wybrano K z podpisu rys. 3. W Methods wartość jest dziesięciokrotnie większa. Nie znamy rzeczywistych współrzędnych ani objętości defektów.

**Kalibracja.** Przybliżony model ruchu sztywnego rdzenia wykorzystał wszystkie trzy krzywe do wyboru jednej mapy (seed 2954, przesunięcie 435 komórek). We wszystkich trzech przebiegach FDM GPU FP64 zweryfikowano ten sam rozkład anizotropii i identyczny stan po relaksacji. Amplituda impulsu zmienia się, czas trwania pozostaje równy 5 ns. [Metadane i skróty](../../public_docs/site/_static/tutorials/skyrmion-fege/two-nm/runs.json) umożliwiają identyfikację wejść. [Tabela porównania](../../public_docs/site/_static/tutorials/skyrmion-fege/two-nm/periodic.csv) zawiera próbki w chwilach odczytanych z publikacji.

| J [GA/m²] | Liczba próbek | MAE [nm] | RMSE [nm] | Czas końcowy [ns] | d Fullmag [nm] | d Song [nm] |
|---:|---:|---:|---:|---:|---:|---:|
| 9,5 | 29 | 2,09 | 2,49 | 150 | 1,68 | 0,30 |
| 38 | 29 | 6,21 | 7,64 | 150 | 44,01 | 36,40 |
| 57 | 25 | 6,42 | 8,03 | 125 | 131,26 | 129,30 |

Wszystkie trzy przebiegi spełniają progi MAE i błędu końcowego po 10 nm. Ważona liczbą próbek MAE zmalała z 30,36 do 4,83 nm. Zmieniono jednocześnie siatkę, model defektów i przelicznik prądu. W 14 z 83 punktów odchylenie przekracza 10 nm. Przy 38 GA/m² okres dopasowany w przedziale 35–150 ns wynosi około 24 ns wobec 33 ns w S8b. Przy 57 GA/m² maksimum w zapisanych klatkach występuje o 10 ns za wcześnie, a poprzeczne przesunięcie po 5 ns wynosi 3,45 nm wobec około 5 nm. Zgodność ta opisuje dokładność kalibracji, bez niezależnej walidacji na innym prądzie.

### Wpływ objętości i rozmieszczenia defektów

W próbach 38 GA/m² zachowano parametry z S8b, w tym 150 mT, 5 ns impulsu i $K=20$ kJ/m³. Każdy przebieg liczy drogę $d=x(0)-x(t)$ od własnej pozycji przed włączeniem prądu. Dla kontroli objętości 7000 komórek mapy 2954 stanowi podzbiór pierwotnych 19 000. Defekt o objętości 56 nm³ obejmuje środek i sześciu sąsiadów połączonych ścianą. Wariant 152 nm³ obejmuje dodatkowo dwunastu sąsiadów połączonych krawędzią. Po zmianie ziarna na 2955 wspólnych jest 216 z 19 000 komórek. Próbki pochodzą z przekroju 37. Do MAE wykorzystano siedem znaczników symulacji S8b od 10 do 40 ns, z interpolacją do czasów z publikacji.

| Ziarno | Komórki na defekt | d po 5 ns [nm] | d po 40 ns [nm] | MAE [nm] | Spadek E od 5 do 40 ns [zJ] |
|---|---:|---:|---:|---:|---:|
| 2954 | 19 | 26,054 | 37,138 | 9,986 | 5,588 |
| 2954 | 7 | 26,151 | 79,180 | 23,849 | 6,818 |
| 2955, próg momentu | 19 | 26,031 | 100,027 | 36,372 | 13,276 |
| 2955, limit kroków | 19 | 25,934 | 99,773 | 36,101 | 13,374 |

Zmniejszenie objętości zwiększyło drogę w 5 ns o 0,097 nm, a w 40 ns o 42,042 nm. Większość różnicy narasta bez prądu. W [tabeli składowych](../../public_docs/site/_static/tutorials/skyrmion-fege/two-nm/defects.csv) porównujemy zmiany energii wewnątrz danego przebiegu, bo objętość defektów wpływa na wartość tła. Nieznana mapa w pracy Song i in. ogranicza zakres wniosków z pojedynczych realizacji.

[Skrypt](../../examples/fege_defects.py) sumuje dodatnio zorientowane wiązania jednokrotnie, ze szwem tylko w x. Dla kroku $h=2$ nm, zbioru komórek defektów $S$ i chwilowej tekstury liczy

$$
U(\delta)=K h^3 \sum_{i\in S} m_z(x_i+\delta,y_i,z_i)^2,
\qquad F_d(a)=\frac{U(-a)-U(a)}{2a}.
$$

Współrzędna $d$ rośnie ku malejącym x, stąd znak przesunięcia w argumencie $m_z$. Różnica przy $a=h$ lub $2h$ przybliża składową siły od defektów przy sztywnym przesunięciu. Nie uwzględnia odkształcenia, wpływu brzegów ani członu żyroskopowego. W 35 ns dla mapy 2954 i 19 komórek otrzymano −1,171 i −0,958 pN. Po zmniejszeniu objętości znak odwrócił się do +0,366 i +0,319 pN. W 36 klatkach suma wymiany, DMI, energii Zeemana i $U(0)$ zgadza się z energią całkowitą do $7{,}89\cdot10^{-31}$ J. Po wyłączeniu prądu energia całkowita maleje we wszystkich czterech próbach, a $|Q+1|<0{,}00012$. Sprawdzono skróty SHA-256 pól na styku etapów i odczyt każdego pola z archiwum.

**Ograniczenie pierwszej próby 2955.** W stanie po 160 ns [kryterium relaksacji](../../crates/fullmag-runner/src/relaxation/convergence.rs) nie zostało spełnione. Osiągnięcie 2 mln kroków może zakończyć etap ze znacznikiem `converged = false`. Obowiązująca tu [polityka przyjęcia kroku](../../crates/fullmag-application/src/script_pipeline_acceptance.rs) dopuszcza dalszą dynamikę. Z pełnego pola obliczono $\max|\mathbf m\times\mathbf B_\mathrm{eff}|=16{,}155$ µT wobec 10 µT. Początkowa prędkość poprzeczna bez prądu wyznaczona z prawej strony równania Gilberta i różniczkowania środka ładunku wynosiła 0,0209 m/s, a po włączeniu prądu 0,5437 m/s. Wpływu tego dryfu na późniejszy ruch nie wyznacza sama wartość w chwili początkowej. Model sztywnego rdzenia przewidywał 100,938 nm w 40 ns, przy MAE 0,749 nm względem ośmiu klatek GPU po starcie. Jest to test prognozy względem tej symulacji.

**Powtórzenie przy tym samym układzie defektów.** Po zwiększeniu limitu do 8 mln kroków [powtórzenie 2955](../../public_docs/site/_static/tutorials/skyrmion-fege/two-nm/extended.skyrmion.json) osiągnęło 9,999992 µT po 4 421 792 krokach (353,74336 ns). Zachowano maskę defektów, teksturę startową, krok 0,08 ps i kryterium relaksacji. Zmiana początkowej pozycji po relaksacji wyniosła −1,540 nm w osi x. Różnica przemieszczeń liczonych od własnych pozycji początkowych sięga 0,726 nm po 15 ns i wynosi 0,254 nm po 40 ns. MAE tej samej prognozy względem ośmiu klatek powtórzenia to 0,524 nm.

Przy 19 komórkach na defekt obie mapy spełniające próg momentu różnią się drogą o 0,023 nm po 5 ns i 62,888 nm po 40 ns. Dla tej pary map zmiana rozmieszczenia defektów ma znacznie większy wpływ na końcowe przesunięcie niż wydłużenie relaksacji mapy 2955. Różnica narasta przede wszystkim po impulsie. Dwie realizacje nie wystarczają do wyznaczenia rozkładu przesunięć ani do rozpoznania układu defektów w próbce eksperymentalnej.

## Porównanie FDM i FEM przy otwartych końcach

[Walidator FEM](../../backends/fem/core/fem_mesh.cpp) wyklucza pary periodyczne w połączeniu z STT. Dlatego obie metody dostają czysty odcinek 200 × 100 × 150 nm bez periodyczności. Pozostałe warunki to Bz = 150 mT, prąd 57 GA/m² przez 5 ns i 10 ns bez prądu. FDM ma 375 000 komórek, FEM 391 476 węzłów i 2 250 000 tetraedrów P1. Rozstaw osiowy wynosi 2 nm. Najdłuższa krawędź ma $2\sqrt{3}$ nm. Każda metoda relaksuje teksturę osobno do maksimum $|\mathbf m\times \mathbf B_\mathrm{eff}|$ poniżej 10 µT. Otrzymano 9,990 µT w FDM (tłumione LLG) i 9,619 µT w FEM (gradient rzutowany BB). Dynamika w obu przypadkach używa RK45, tolerancji $10^{-5}$ i limitu kroku 0,16 ps. Wszystkie etapy ukończono w trybie GPU FP64 strict.

[Obserwabla topologiczna](../physics/0940-topological-charge-observable.md) korzysta z dwóch zorientowanych trójkątów w każdym kwadracie między sąsiednimi próbkami. Na płaszczyźnie z = 75 nm od dolnej powierzchni (warstwa 37, numeracja od zera) próbki FDM leżą w środkach sześcianów. W FEM środek sześcianu leży na przekątnej wspólnej dla sześciu tetraedrów. Uśredniamy wektory z jej dwóch końców i normalizujemy. Współrzędne mierzymy od dolnego lewego rogu. Dla zbioru trójkątów $S$, kątów bryłowych $\Omega_i$ i środków ciężkości $\mathbf r_i$ wyznaczamy

$$
Q_S = \frac{1}{4\pi}\sum_{i\in S}\Omega_i,\qquad
\mathbf R_S = \frac{\sum_{i\in S}\mathbf r_i\Omega_i}{4\pi Q_S}.
$$

W całym przekroju próg $|Q+1|<0{,}05$ zawodzi już przed impulsem. W FDM cztery narożniki w promieniu 35 nm dają +0,15591, a całe pole −0,83635. W FEM odpowiednio +0,15263 i −0,83995. Dlatego wprowadziliśmy drugi pomiar diagnostyczny. Z wagami $\max(-m_z,0)$ wyznaczamy środek odwróconego rdzenia. Wybieramy trójkąty o środkach odległych od niego o mniej niż 32 nm. Taki dysk daje na starcie −0,99918 i −0,99911. W raporcie Analyze Studio pozostają wartości dla całego przekroju. Lokalny moment w osobnej [tabeli](../../public_docs/site/_static/tutorials/skyrmion-fege/two-nm/open-track.csv) służy wyłącznie do śledzenia odizolowanego rdzenia.

Po 5 ns cały przekrój daje 44,799 i 44,272 nm, natomiast dysk 37,449 i 37,154 nm. Lokalna różnica wynosi 0,295 nm (0,79%). W chwili 12,5 ns osiąga 1,061 nm, a po 15 ns 1,113 nm. W tych dwóch klatkach przekracza większą z wartości 1 nm i 5% modułu przesunięcia FDM. Maksymalna różnica poprzeczna wynosi 0,166 nm. Po przesunięciu pól tak, by środki rdzeni się pokrywały, odchylenie kątowe RMS wewnątrz dysku 26 nm po 15 ns maleje z 5,287° do 0,908° (interpolacja kubiczna). Różnica położenia odpowiada około 0,21 ns ruchu powrotnego. Zegary ostatnich klatek są zgodne.

Kontrola FDM z limitem kroku dynamiki 0,08 ps zachowała identyczne pole na początku impulsu (SHA-256). Największa różnica odczytów położenia w siedmiu parach wynosi 0,000368 nm przy maksymalnej rozbieżności zegarów 0,04871 ps. W 15 ns różnica podłużna jest poniżej $10^{-9}$ nm. Krok czasowy FDM nie wyjaśnia różnicy 1,113 nm. Niezależne przeliczenie energii z sześciu stanów obu solverów daje błąd do $1{,}24\times10^{-31}$ J. Zmiana kierunku przekątnej podziału względem tekstury wpływa na pole FEM w teście statycznym. Jej wpływu na całą dynamikę nie oszacowano. Kontrola kroku jednej metody nie potwierdza zbieżności przestrzennej ani czasowej FEM.

### Zakres późniejszych poprawek LLG

Sprawdzono zapisane wejścia obu solverów, wariant FDM z krokiem 0,08 ps oraz trzy periodyczne przebiegi FDM. Dla RK45 z $\mathrm{rtol}=0$ i $\mathrm{atol}=10^{-5}$ mianownik błędu nie zależy od normy kandydata. Nie włączono `norm_tolerance` ani `max_spin_rotation`. Dla skończonych, niezerowych wektorów [poprawka normy przed normalizacją w FDM CUDA](https://github.com/MateuszZelent/fullmag/commit/354e8af95717a6eab5ef4bce7474eb5fa986e343) nie tłumaczy tej różnicy. Nie zapisano wszystkich pośrednich kandydatów odrzuconych przez integrator. [Poprawka w FEM](https://github.com/MateuszZelent/fullmag/commit/cd406314d09de50cdb9b58c717e86f7d1082e66b) obejmuje nieciągłości w wymuszeniu pola i lokalne kryterium błędu na CPU. W naszej parze GPU pole Zeemana jest stałe, a przełączenie STT następuje między etapami. Na otwartym odcinku nie działają [wagi wymiany periodycznej FEM](https://github.com/MateuszZelent/fullmag/commit/29c94d000f264b1f9dd24ab168248d287818a10e). Ten przegląd dotyczy parametrów i źródeł. Nie powtarzano pary na nowszej wersji. Niezależna kontrola zbieżności przestrzennej pozostaje otwarta.

## Od pojedynczego impulsu do pomiaru przy 234 mT

W modelu pomocniczym $x$ rośnie zgodnie z kierunkiem przepływu elektronów, $j=J/(57\,\mathrm{GA/m^2})$, $v$ jest składową podlegającą tłumieniu. Obie współrzędne ewoluują według równań

$$
\dot x = v + j u_0,\qquad
\eta\tau\dot v=-\eta v-E'(x)+\eta j(\mu-u_0).
$$

Jednostkami są nm, ns, zJ i pN. W tych jednostkach nm/ns = m/s. W obliczeniu bez szumu podczas przerwy energia $E(x)+\eta\tau v^2/2$ maleje z szybkością $\eta v^2$. Gdy spadnie poniżej obu sąsiednich barier, przyjmujemy całkowite wytłumienie i rozpoczynamy kolejny impuls od minimum w tej samej studni. Nie zakładamy znajomości faktycznych odstępów czasowych między zdjęciami.

Profil pochodzi z pierwszego pola dynamiki `long2` (Fullmag FDM GPU FP64, czysty tor, 234 mT, 2 nm). W ruchu sztywnym $E(x)=K_\mathrm{eff}h^3\sum_i [m_z^2(\mathbf r_i+x\hat{\mathbf x})-m_{z,\mathrm{tło}}^2(\mathbf r_i)]$, gdzie $i$ przebiega komórki defektów, a tło to średnia wartości $m_z^2$ z końców profilu na tej samej wysokości i współrzędnej poprzecznej. Na okresie 10 µm jest 10 000 środków (19 komórek na środek), z odstępem co najmniej 15 nm. Energia jest interpolowana okresowym splajnem kubicznym co 2 nm. Startujemy w minimum najbliższym środkowi toru.

Dla tłumienia $\eta=\alpha M_s\int |\partial_x\mathbf m|^2\,dV/|\gamma|$ pochodną policzono spektralnie z usunięciem składowej normalnej do sfery. Otrzymano 0,07452 pN·s/m. Rzut centralnej różnicy na tę pochodną daje współczynnik 0,96749. Po przeliczeniu napędu na równanie 2 suplementu $\mu=46{,}552$ m/s. Dopasowanie zaniku do odległości po wyłączeniu prądu w `long2` daje $\tau=202{,}99$ ns. Z warunku odtworzenia odległości po 5 ns wynika $u_0=5{,}823$ m/s po tej samej korekcie skali prądu. Wielkości te opisują ruch rdzenia, nie bezpośrednio współczynnik operatora STT.

Przegląd dziewięciu wartości K na pięciu mapach z użyciem 21 punktów rys. 2b poniżej 70 GA/m² wskazał 10 kJ/m³ przy 0 K. Podział na zakresy prądu nastąpił po zapoznaniu się z danymi. Dla kolejnych dziesięciu map (3200–3209) parametr pozostaje stały. Temperatura doświadczenia to 95 K. Nie należy traktować parametru efektywnego jako pomiaru anizotropii defektów. Ograniczenia modelu obejmują brak lokalnego grzania, ruchu poprzecznego i odkształcenia profilu. Tej kalibracji nie stosowano w 3D przy 150 mT.

### Wyniki kontroli serii impulsów

Dla rys. 2a dopasowanie do 17 położeń po 0–16 impulsach przy 84,7 GA/m² daje w doświadczeniu 53,22 m/s. Średnia z modelu to 48,61 m/s (−8,7%), a odchylenie standardowe populacji dziesięciu map wynosi 2,43 m/s. Ostatnie położenie po odjęciu początkowego to 4151,74 nm z obrazu i 3867,67 nm ze średniej po mapach. Oznacza to błąd −284,07 nm (−6,84%). MAE średniej trajektorii dla 16 chwil po impulsach wynosi 135,23 nm. Pozycja startowa jest wspólna z definicji, więc nie wchodzi do tego błędu.

W rys. 2b uwzględniamy osobno wszystkie 39 widocznych znaczników. Średnią z dziesięciu map porównujemy z każdym pomiarem przy danym prądzie. Dla 15 impulsów MAE wynosi 4,095 m/s, RMSE 4,822 m/s, a MAE dla 18 punktów przy J ≥ 70 GA/m² wynosi 4,248 m/s. Przy 57 GA/m² otrzymano 26,57 ± 4,79 m/s. Przy 86,9 GA/m² wartość 48,66 m/s można porównać jedynie z przybliżonym 50 m/s z tekstu pracy. Model daje 5,29 m/s dla 38 GA/m² i 8,28 m/s dla 42,4 GA/m². Nie odtworzył progu depinningu.

[Skrypt](../../examples/fege_pulse_train.py) odczytuje [metadane](../../public_docs/site/_static/tutorials/skyrmion-fege/pulse-train/model.json), profile energii i historie 33 prądów. Weryfikacja obejmuje dwie pary kroków RK4 (impuls i przerwa, w ns) 0,1 i 0,5 oraz 0,05 i 0,25. Pierwszych 15 impulsów dla wcześniejszych 32 prądów dało odchylenie od pierwotnego zapisu poniżej $10^{-9}$ nm. Dla 16 impulsów przy 33 prądach otrzymano identyczne studnie przy obu rozdzielczościach. Zmiana kroku nie usuwa niezgodności z doświadczeniem. Wyniki są testem modelu zredukowanego przy pełnym wytłumieniu między impulsami. Pełnej dynamiki 3D w 95 K dla całej serii nie wykonano.

### Długość pomiaru i ruch przejściowy

Dla rys. 2b autorzy podają 15–30 impulsów. W granicach tego przedziału powtórzono regresję położenia od skumulowanego czasu przepływu prądu z wyrazem wolnym. Do obliczeń weszło po 16 i 31 położeń, w tym start. Użyto tych samych map i parametrów, bez ponownego dopasowania. [Tabela](../../public_docs/site/_static/tutorials/skyrmion-fege/pulse-train/duration.csv) uzupełnia pierwotne serie o położenia po impulsach 17–30 i parametry cykli. Po zmianie długości z 15 na 30 impulsów MAE dla 39 pomiarów rośnie z 4,095 do 4,552 m/s, a RMSE z 4,822 do 5,653 m/s. Dla 18 punktów o większych prądach MAE maleje z 4,248 do 4,106 m/s. Dla rys. 2a nadal używamy 16 impulsów.

Pełne uspokojenie po impulsie i brak szumu pozwalają opisać ruch przez przejście od minimum do następnego minimum. Dla $N$ studni na okresie $L=10\,000$ nm i globalnego indeksu $i$ stosujemy $T(i)=N\lfloor i/N\rfloor+T(i\bmod N)$. Przechowujemy również liczbę przebytych okresów. Po pierwszym powtórzeniu studni modulo $N$ następuje cykl o długości $p$ impulsów i przesunięciu $w$ okresów. Średnia prędkość w cyklu w przeliczeniu na czas przepływu prądu wynosi $wL/(5p\,\mathrm{ns})$. Dla każdej mapy i gęstości prądu sprawdzono przyrost $wL$ przez bezpośrednią iterację do $2N$ impulsów. Oba kroki całkowania dały identyczne 30 pozycji po starcie, liczbę impulsów przed powtórzeniem, $p$ i $w$ dla wszystkich 330 kombinacji. Nie było nierozstrzygniętego przejścia z osiągalnego minimum.

| J [GA/m²] | 15 impulsów [m/s] | 30 impulsów [m/s] | Cykl [m/s] | Liczba map z transportem na 10 |
|---:|---:|---:|---:|---:|
| 38 | 5,29 | 3,60 | 0 | 0 |
| 42,4 | 8,28 | 4,68 | 0 | 0 |
| 57 | 26,57 | 21,62 | 2,60 | 1 |
| 84,7 | 48,75 | 47,93 | 48,22 | 10 |
| 86,9 | 48,66 | 48,79 | 49,77 | 10 |

Przy 38 GA/m² siedem map daje postój w jednej studni, a trzy cykl lokalny bez transportu. Przy 42,4 GA/m² wszystkie kończą w pojedynczej studni po maksymalnie 40 impulsach przejściowych. Przy 57 GA/m² najdłuższy odcinek przejściowy obejmuje 76 impulsów. Prędkość z krótkiej obserwacji może być dodatnia nawet bez transportu w granicy wielu impulsów. Ta granica zależy od powtarzania co 10 µm tej samej mapy przy 0 K. Nie należy jej używać do szacowania eksperymentalnego progu ruchu ani zamieniać nią prędkości z 15–30 impulsów.

### Kontrola szwu periodycznego przy 150 mT

Raporty dla trzech przebiegów 2 nm biorą cały środkowy przekrój bez dodatkowej kolumny. Żaden rdzeń nie zbliża się do szwu. Dla porównania włączono tryb `--unwrap-x` na tych samych polach. Przesuwa on cięcie na przeciwną stronę toru, dołącza pierwszą kolumnę i rozwija współrzędną x. Ponowny odczyt 103 elementów archiwum po sprawdzeniu SHA-256 dał 88 klatek po usunięciu powtórzeń przy przełączaniu prądu w trzech przebiegach. Maksymalna zmiana przesunięcia wyniosła 0,037, 0,1925 i 0,191 nm lub mniej odpowiednio dla 9,5, 38 i 57 GA/m². Maksymalna zmiana Q wyniosła $1{,}26\times10^{-5}$. Łączna MAE dla 83 odczytów spadła z 4,832 do 4,796 nm. Wybór szwu nie wyjaśnia różnicy okresu oscylacji.
