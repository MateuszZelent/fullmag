# RKKY w Fullmag — weryfikacja sprzężenia i plan dla FM₁/NM/FM₂

**Raport techniczny i plan wdrożenia • 25.12.2026 • wersja 1.0**
Zakres obejmuje statykę i dynamikę deterministyczną dwóch ferromagnetyków (FM) rozdzielonych niemagnetyczną warstwą (NM). IEC oznacza wymianę międzywarstwową. RKKY jest jednym z mikroskopowych mechanizmów IEC w metalach. Dokument jest załącznikiem do noty `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`. Nie zmienia statusu kwalifikacji ani publicznego API.

[Przegląd wdrożenia A–C04](rkky/README.md#weryfikacja-uwag-z-przeglądu-rkky)
i [mapa aktualnych źródeł](rkky/review-source-map.json) uzupełniają pierwotny
plan poniżej. C04 v2 rozdziela testy operatora, odtworzenie odpowiedzi filmu
i kryteria dopuszczenia parametrów materiałowych. Stan implementacji oraz
ograniczenia poszczególnych ścieżek podaje [raport weryfikacji](rkky/README.md).

> **Stan wdrożenia po audycie.** [Wyniki A i B oraz etapu C dla jednorodnej i przestrzennie zmiennej grubości Ru](rkky/README.md) i [tabela Py/Ru/Py w SI](rkky/ru-py-2007.json) uzupełniają ten plan. Statusy w pierwotnych tabelach dotyczą rewizji audytowanej. Etap C03 rozszerza statyczną wymianę o mapę grubości. [Etap C04](rkky/README.md#etap-c04-walidacja-na-odłożonych-grubościach) sprawdza trzy serie po odłożeniu grubości oraz odczyty pętli i modów Py/Ru/Py. Brakuje danych z pełnymi niepewnościami do kwalifikacji materiałowej.

(problem-statement)=
## 1. Co wdrażać i w jakiej kolejności

**Zachować jeden operator powierzchniowy.** Najpierw zakwalifikować bezpośrednio zadane $J_1,J_2$ i naprawić niejednoznaczność wyboru powierzchni. Następnie powiązać tę samą parę z fizycznym regionem NM i zweryfikować grubość oraz magnetostatykę. W kolejnym etapie wyliczać współczynniki z danych dla konkretnego stosu. Gdy celem jest przewidzenie sprzężenia od strony elektronowej, potrzebne jest jeszcze osobne obliczenie stanów nośników w NM.

| Poziom | Co jest obliczane | Co trzeba dostarczyć | Granica wnioskowania |
|---|---|---|---|
| A · IEC uproszczone | Pole, energia i dynamika FM dla pary powierzchni | Dwie powierzchnie, $J_1$, ewentualnie $J_2$ | Stała energia powierzchniowa nie przewiduje zmian znaku z grubością |
| B · jawna NM | Położenie obu granic, rzeczywiste pole rozmagnesowania, pokrycie, ewentualne pole potencjału w NM | Geometria FM/NM/FM i stałe IEC jak w A | Samo zwiększenie liczby elementów NM nie wprowadza oscylacji |
| C · zależność materiałowa | $J_1(d),J_2(d)$ wyznaczone z tablicy dla określonej próbki | Grubość z geometrii, dane, ich dziedzina i niepewność | Model kalibrowany działa w zakresie danych |
| D · mikroskopowe pośrednictwo | Różnica potencjału termodynamicznego lub energia konfiguracji elektronowych wraz z fazą propagacji przez NM | Hamiltonian, interfejsy, obsadzenia, struktura atomowa lub dane DFT | Dopiero tu sprzężenie jest wynikiem modelu elektronowego. Model łańcucha służy wyłącznie do testów |

**Decyzja o zakresie.** Pełne wdrożenie mikromagnetyczne proponuję odebrać po A–C. Określenie „RKKY obliczane z właściwości przekładki” rezerwuję dla D z walidacją materiałową. Jeżeli interesuje nas prąd, równolegle można włączyć istniejący transport spinowy. Dyfuzja akumulacji spinu opisuje inny problem fizyczny [L9].

### 1.1. Podstawa audytu

- Lokalny `master` w Ubuntu2, [pełny stan źródeł](https://github.com/MateuszZelent/fullmag/tree/63a6e201ceef94d136b14bcde331691c1bfe5803) `63a6e201ceef94d136b14bcde331691c1bfe5803`. Analizę i testy Pythona wykonano na wybranych plikach z `git archive` tego commitu. Przy odczycie nie było różnic w śledzonych źródłach. Obce pliki nieśledzone pozostawiono bez zmian.
- Sprawdzony zdalny [master](https://github.com/MateuszZelent/fullmag/commit/0b8100bad3c8d57db2d380ed0e0ffd66cf8aa1a5) był o cztery commity dalej. Różnice względem analizowanej wersji ograniczały się do pięciu plików `website/`.
- [Macierz kwalifikacji MTJ v1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/docs/validation/mtj-qualification-matrix.md) oraz `docs/specs/capability-matrix-v0.md` podają historyczny wynik FP64 na CPU i RTX 3080 dla [c3c8642e](https://github.com/MateuszZelent/fullmag/commit/c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1). Identyfikatory dowodów to `MTJ-EV-M1-1-SAF-B1` i `MTJ-EV-M2-1-B1-FEM-SAF`. Nota 1010 nadal podaje ostrożniejszy status `implemented_partial`. Przed promocją należy ujednolicić zakres i wersje dowodów.
- Porównałem identyfikatory ośmiu plików Git pomiędzy kwalifikowaną wersją i lokalnym HEAD. Zgodne są cztery źródła operatorów [F1, F2, M2, M3] i `model/couplings.py`. Różnią się `fullmag-plan/src/mtj.rs` oraz oba testy integracyjne B1 [T4, T5]. Zmiana pliku nie dowodzi regresji algorytmu, ale uzasadnia ponowny test całej ścieżki. Identyfikatory są w `blob_diff.json`.
- Wykonano 5 testów Pythona dotyczących API, 2 testy siatki FEM, zapis własnego przypadku do ProblemIR, walidację noty 1010, 63 testy kontraktu dokumentacji i kontrolę zakresu MTJ v1. Własne obliczenia wzorcowe są oddzielone od wyników Fullmag. Nie uruchomiono natywnych obliczeń dynamiki, GPU, zewnętrznych solverów ani DFT.

### 1.2. Najważniejsze ustalenia w kodzie

| Priorytet | Ustalenie | Konsekwencja i test rozstrzygający |
|---|---|---|
| P0 | `study.couplings.rkky` tworzy `kind="rkky"`, a `region_coupling_is_executable_for_backend` zwraca dla niego `false` [A1, P1, T1] | Aktywny wpis w planie wykonania jest odrzucany. Dla członu biliniowego używać `interlayer_exchange` z $J_2=0$. Zachować test odrzucenia do czasu jawnej migracji. |
| P0 | `explicit_z_face` rozpoznaje górę i dół. Resolver FDM dla pozostałych napisów wybiera domyślne ściany. Wynik `seen_iec_pairs.insert` jest ignorowany [P3, P4] | Możliwe ciche przemapowanie selektora lub podwójna energia przy dwóch ID. Przetestować `left`, `marker:…`, odwróconą parę i powtórzenie pod inną nazwą. Sama walidacja unikalności ID w IR nie wystarcza. |
| P0 | Python koduje jawny marker jako `marker:nazwa`. W sprawdzonej ścieżce FEM wartość trafia do porównania z nazwą certyfikatu, np. `Gamma_pl_rl` [A3, P5, G4] | Sprawdzić end-to-end ten sam interfejs przez `auto_facing` oraz jawny marker. Nie ogłaszać błędu wykonania wyłącznie z analizy statycznej. |
| P1 | FEM ma regiony `prism6` przekładki i pary `tri3`. FDM dysponuje położeniami FM i nakładaniem ścian. Transport FDM rozpoznaje również niemagnetyczne przewodniki [G1–G5, F4] | Wykorzystać istniejącą geometrię. Związek IEC z tożsamością NM i jej grubością wymaga osobnego kontraktu. |
| P1 | Oba rozwiązane deskryptory IEC przechowują po jednej liczbie $J_1,J_2$ na sprzężenie [I3, I4] | Można zacząć od jednej grubości i stałego wyniku na parę. Mapa lokalna wymaga dodatkowego nośnika w planie oraz ABI. |
| P1 | Testowe `examples/two_object_couplings.py` łączy wymianę obiektową i `rkky` oraz wskazuje zewnętrzne ściany górnego i dolnego filmu | To ilustracja zapisu intencji [T2]. Wzorzec izolowanego IEC musi zawierać tylko jedną parę zwróconych ku sobie ścian. |

(governing-equations)=
## 2. Równania i kryteria fizyczne

### 2.1. Jedna energia, dwa pola

Dla magnetyzacji o jednostkowej długości na odpowiadających sobie powierzchniach, z polem powierzchni liczonym raz na parę, stosujemy konwencję noty 1010 [F1, F2, M2, M3]. W równaniach kąt jest mierzony od pierwszego do drugiego momentu, dodatnio wokół osi z.

```{math}
:label: eq-iec-energy
c=\mathbf m_1\cdot\mathbf m_2=\cos\theta,\qquad
e(c)=-J_1 c-J_2 c^2,\qquad E=\int_\Gamma e(c)\,\mathrm dS,\qquad
q=-\frac{\mathrm de}{\mathrm dc}=J_1+2J_2c .
```

```{math}
:label: eq-iec-field
\mathbf B_i=\mu_0\mathbf H_i=-\frac{1}{M_{s,i}V_i}\frac{\partial E}{\partial\mathbf m_i}
=\frac{1}{M_{s,i} V_i}\sum_{p\ni i} S_p q_p\,\mathbf m_{j(p)},\qquad
\frac{\tau_{2,z}}{S}=-\frac{\mathrm de}{\mathrm d\theta}=-q\sin\theta .
```

Dla jednej pary pokrywającej całą ścianę $V_i=S t_i$. Grubość w mianowniku dotyczy **magnetycznej komórki brzegowej**. Całkowita grubość filmu jest właściwa tylko w modelu jednego makrospinu na film. W FDM z kilkoma komórkami w osi z przykładanie tego samego pola do całej warstwy zmieni energię. Współczynnik $1/2$ można użyć do rozdzielenia energii między warstwy, nie do obcięcia pola. Dla $J_2\ne0$ rekonstrukcja całej energii jako połowy sumy ze znakiem minus iloczynów momentu magnetycznego i pola daje zawyżony dwukrotnie wkład od $J_2$.

**Znak i minimum.** Dla samego $J_1>0$ stan równoległy (P) minimalizuje energię, dla $J_1<0$ antyrównoległy (AP). Dla $J_2<0$ minimum wewnętrzne wypada przy $c=-J_1/(2J_2)$, jeśli wartość leży w $[-1,1]$. Dla samego ujemnego $J_2$ jest to 90°. Dodatni $J_2$ preferuje kolinearność. W P i AP moment siły znika nawet w niestabilnym ekstremum. Dlatego sprawdzać także kąty pośrednie i relaksację z lekkim zaburzeniem.

```{math}
:label: eq-iec-fit
J_1=\frac{e_{\rm AP}-e_{\rm P}}{2},\qquad
J_2=e_{90}-\frac{e_{\rm P}+e_{\rm AP}}{2}.
```

Wzory działają również przy wspólnym przesunięciu zera energii. W próbie z energią całkowitą najpierw odjąć wynik tej samej zamrożonej konfiguracji przy wyłączonym IEC. Nie odejmować dwóch niezależnie zrelaksowanych stanów. Dla modelu elektronowego powyższe trzy punkty są tylko redukcją do dwóch współczynników. Kąty walidacyjne ujawniają wyższe harmoniczne.

### 2.2. Warunek brzegowy i FEM

Wariacja energii wymiany objętościowej $A_i\int |\nabla\mathbf m_i|^2\,\mathrm dV$ i energii powierzchniowej przy warunku jednostkowej długości prowadzi do warunku na zewnętrznej normalnej każdego FM [L1]. Sprawdzamy go dla równoległych powierzchni o tej samej mierze.

```{math}
:label: eq-iec-bc
2 A_i\,\partial_{\mathbf n_i}\mathbf m_i
= q\,(\mathbf m_j-c\mathbf m_i),\qquad
\mathbf n_i\ \text{skierowana z FM do NM}.
```

Dla zerowego sprzężenia odzyskujemy swobodną granicę wymiany. Składnik równoległy do magnetyzacji nie wpływa na moment LLG. Różne konwencje pola porównywać po projekcji stycznej lub przez moment siły. Weryfikacja pełnej pochodnej energii wymaga tej samej konwencji pola po obu stronach.

```{math}
:label: eq-iec-fem
E_h=-\sum_{p,r}S_p w_r\left(J_1 c_{pr}+J_2c_{pr}^2\right),\qquad
\mu_0 W_a\mathbf H_a=\sum_{p,r}S_p w_r N_a\,q_{pr}\,\mathbf m_{j,pr},\qquad
W_a=\int_{\Omega_{\rm FM}} M_s N_a\,\mathrm dV .
```

Na dwóch trójkątach należy zastosować tę samą korespondencję barycentryczną. W implementacji P1 interpolowane wektory w punktach kwadratury nie są ponownie normalizowane. Iloczyn skalarny jest wtedy wielomianem stopnia 2, jego kwadrat stopnia 4. Sześciopunktowa kwadratura Dunavanta jest odpowiednia dla stałych współczynników na płaskiej parze. Normalizacja punktowa wymagałaby innej pochodnej. Wagi masy dotyczą wyłącznie wkładu magnetycznego [M1–M3].

### 2.3. Dwa testy nasycenia, których nie wolno zamieniać

**Cienkie warstwy.** Dla dwóch identycznych jednorodnych warstw AF, $J_2=0$, bez anizotropii i magnetostatyki, pole działa wzdłuż x. Minimalizacja energii przy przeciwnych składowych y daje [L1]

```{math}
:label: eq-iec-thin
B_{\rm sat}=\frac{2|J_1|}{M_s t},\qquad
m_x=\min\!\left(1,\frac{B}{B_{\rm sat}}\right)\quad(B\ge 0),\qquad c=2m_x^2-1 .
```

**Grube warstwy.** Wzorzec Suessa i współautorów [L1, równanie 3.5 w preprincie] dotyczy granicy półnieskończonej. Oś łatwa jest wzdłuż y, pole wzdłuż x, przeciwne początkowe składowe y, brak demag. Tu $J_s=\mu_0M_s$ to polaryzacja w teslach.

```{math}
:label: eq-iec-thick
h=\frac{J_s H_x}{2K},\qquad
h_{\rm sat}=1+\frac{J_1^2}{A K},\qquad B_{\rm sat}=\frac{2K}{M_s}h_{\rm sat}.
```

Dla $A=10^{-11}\,\mathrm{J/m}$, $K=10^5\,\mathrm{J/m^3}$, $J_s=1\,\mathrm T$, $J_1=-2\,\mathrm{mJ/m^2}$ otrzymujemy $h_{\rm sat}=5$, $H_x=10^6\,\mathrm{A/m}$ i $\mu_0H_x=1{,}25663706\,\mathrm T$. Przyjąć po 400 nm na FM i sprawdzić wpływ podwojenia domeny. W geometrii 1D użyć jednorodnej kolumny bez dodatkowych oddziaływań bocznych. Wariant dynamiczny z publikacji prowadzi od $h=4$ do $6$ w 20 ns. Raportować go osobno od statycznego progu stabilności.

**Własne wyprowadzenie kontrolne dla FDM.** Dla różnicy sąsiadów z próbkowaniem w środkach, sprzężenia przyłożonego do pierwszej komórki i swobodnego drugiego końca, liniowa perturbacja obu połów o przeciwnych znakach daje na każdą połowę następującą formę kwadratową na jednostkę pola powierzchni.

```{math}
:label: eq-iec-discrete
Q=\frac{A}{\Delta z}\sum_{l\ge0}(\varphi_{l+1}-\varphi_l)^2
+K\Delta z(h-1)\sum_{l\ge0}\varphi_l^2-|J_1|\varphi_0^2,\quad
\frac{\varphi_{l+1}}{\varphi_l}=\frac{A}{A+|J_1|\Delta z},\quad
h_\Delta=1+\frac{J_1^2}{K(A+|J_1|\Delta z)} .
```

Warunek zaniku pierwszej wariacji $Q$ we wnętrzu i na końcu $l=0$ daje iloraz malejącej sekwencji i próg dla dyskretnej półprzestrzeni. W `referencje.py` próg obliczono także z najmniejszej wartości własnej symetrycznej macierzy trójdiagonalnej skończonego filmu. To diagnoza wybranego schematu. Nie przypisuje błędu konkretnemu uruchomieniu Fullmag.

| Krok z [nm] | Liczba komórek na 400 nm | $h_\Delta$ z macierzy | Niedoszacowanie względem 5 |
|---:|---:|---:|---:|
| 4,0 | 100 | 3,222222 | 35,556% |
| 2,0 | 200 | 3,857143 | 22,857% |
| 1,0 | 400 | 4,333333 | 13,333% |
| 0,5 | 800 | 4,636364 | 7,273% |
| 0,25 | 1600 | 4,809524 | 3,810% |
| 0,125 | 3200 | 4,902439 | 1,951% |
| 0,0625 | 6400 | 4,950617 | 0,988% |

Wniosek praktyczny z [L1] i powyższego rachunku jest taki, że poprawna pochodna energii dyskretnej może współistnieć z istotnym błędem względem kontinuum. Przetestować najpierw obecny schemat. Jeśli koszt wymaganej rozdzielczości jest za duży, opracować rekonstrukcję śladu wyższego rzędu i różniczkować **całą** nową energię, uwzględniając także sąsiednie komórki.


(symbols-and-si-units)=
## 3. Symbole i jednostki

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $c$ | Iloczyn skalarny dwóch śladów FM, w modelu jednostkowym cosinus kąta | $1$ |
| $\mathbf m_i$ | Zredukowana magnetyzacja strony i. Warianty 1, 2 i j oznaczają obie strony i partnera | $1$ |
| $\theta$ | Kąt skierowany drugiego momentu względem pierwszego | $1$ |
| $e$ | Energia IEC przypadająca na jednostkę obszaru, także e dla P, AP i 90° | $\mathrm{J\,m^{-2}}$ |
| $E$ | Energia IEC całej pary | $\mathrm{J}$ |
| $J_1$ | Stała biliniowa, dodatnia dla sprzężenia FM | $\mathrm{J\,m^{-2}}$ |
| $J_2$ | Współczynnik członu kwadratowego w c | $\mathrm{J\,m^{-2}}$ |
| $q$ | Ujemna pochodna gęstości powierzchniowej po c | $\mathrm{J\,m^{-2}}$ |
| $\Gamma$ | Obszar powiązanych śladów, liczony jednokrotnie | $\mathrm{m^2}$ |
| $S$ | Pole powierzchni pary lub pojedynczej komórki modelu atomowego | $\mathrm{m^2}$ |
| $\mathrm dS$ | Element pola powierzchni | $\mathrm{m^2}$ |
| $\mathrm dV$ | Element objętości | $\mathrm{m^3}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni w konwencji projektu | $\mathrm{H\,m^{-1}}$ |
| $M_s$ | Magnetyzacja nasycenia, indeks i oznacza wartość lokalną | $\mathrm{A\,m^{-1}}$ |
| $V_i$ | Objętość komórki magnetycznej po stronie i | $\mathrm{m^3}$ |
| $\mathbf B_i$ | Pole efektywne IEC w konwencji indukcji, bez dodatkowego składnika magnetyzacji | $\mathrm{T}$ |
| $\mathbf H_i$ | Pole efektywne IEC w konwencji natężenia | $\mathrm{A\,m^{-1}}$ |
| $S_p$ | Miara powiązanej pary powierzchni p | $\mathrm{m^2}$ |
| $\tau_{2,z}$ | Składowa momentu siły po stronie 2, dodatnia dla wzrostu kąta | $\mathrm{N\,m}$ |
| $i,j,p,r,a,l,k,b,\nu$ | Indeksy strony, partnera, pary, punktu, węzła, pozycji, węzła tabeli, stopnia i stanu | $1$ |
| $A$ | Sztywność objętościowej wymiany FM, również lokalna A z indeksem i | $\mathrm{J\,m^{-1}}$ |
| $\mathbf n_i$ | Jednostkowa normalna wychodząca z danego FM | $1$ |
| $\partial_{\mathbf n_i}$ | Operator pochodnej w kierunku normalnej | $\mathrm{m^{-1}}$ |
| $E_h$ | Dyskretna energia powierzchniowa FEM | $\mathrm{J}$ |
| $w_r$ | Waga kwadratury trójkąta znormalizowana do sumy 1 | $1$ |
| $N_a$ | Barycentryczna funkcja kształtu węzła a | $1$ |
| $W_a$ | Skupiona masa magnetyczna węzła a, ważona magnetyzacją nasycenia | $\mathrm{A\,m^2}$ |
| $\Omega_{\rm FM}$ | Objętość magnetyczna w dziedzinie obliczeń | $\mathrm{m^3}$ |
| $\mathbf H_a$ | Pole efektywne IEC w węźle FEM | $\mathrm{A\,m^{-1}}$ |
| $c_{pr}$ | Iloczyn skalarny interpolowanych śladów na parze p w punkcie r | $1$ |
| $\mathbf m_{j,pr}$ | Interpolowany wektor na drugiej powierzchni, bez renormalizacji | $1$ |
| $t$ | Grubość jednorodnego filmu, w teście B05 grubość źródła i odbiornika | $\mathrm{m}$ |
| $B$ | Zewnętrzne pole w konwencji indukcji | $\mathrm{T}$ |
| $B_{\rm sat}$ | Pole nasycenia w konwencji indukcji | $\mathrm{T}$ |
| $m_x$ | Składowa zredukowanej magnetyzacji wzdłuż pola | $1$ |
| $J_s$ | Polaryzacja nasycenia w teście L1 | $\mathrm{T}$ |
| $H_x$ | Natężenie zewnętrznego pola w osi x | $\mathrm{A\,m^{-1}}$ |
| $K$ | Dodatnia gęstość jednoosiowej anizotropii łatwej osi y | $\mathrm{J\,m^{-3}}$ |
| $h$ | Zredukowane pole benchmarku grubych FM | $1$ |
| $h_{\rm sat}$ | Zredukowany próg nasycenia w kontinuum | $1$ |
| $h_\Delta$ | Zredukowany próg dyskretnego układu półnieskończonego | $1$ |
| $\Delta z$ | Krok siatki magnetycznej w osi stosu | $\mathrm{m}$ |
| $Q$ | Część kwadratowa energii na powierzchnię jednej połowy stosu | $\mathrm{J\,m^{-2}}$ |
| $\varphi_l$ | Niewielkie wychylenie kątowe w komórce o indeksie l | $1$ |
| $d$ | Fizyczna grubość NM, z indeksem k grubość tablicowa | $\mathrm{m}$ |
| $u$ | Waga interpolacji liniowej | $1$ |
| $J_{b,k}$ | Współczynnik rzędu b w punkcie k tabeli | $\mathrm{J\,m^{-2}}$ |
| $\mathcal H$ | Jednoelektronowy Hamiltonian modelu kontrolnego | $\mathrm J$ |
| $t_0$ | Amplituda przeskoku elektronu pomiędzy kolejnymi pozycjami | $\mathrm J$ |
| $I_2$ | Macierz jednostkowa dla spinu o dwóch składowych | $1$ |
| $\Delta$ | Połowa rozszczepienia poziomów na miejscu FM | $\mathrm J$ |
| $\boldsymbol\sigma$ | Wektor macierzy Pauliego, odrębny od współczynników OOMMF | $1$ |
| $\Omega$ | Wielki potencjał termodynamiczny skończonego układu | $\mathrm J$ |
| $k_B$ | Stała Boltzmanna | $\mathrm{J\,K^{-1}}$ |
| $T$ | Temperatura bezwzględna | $\mathrm K$ |
| $\mu$ | Potencjał chemiczny elektronów | $\mathrm J$ |
| $\varepsilon_\nu$ | Energia jednoelektronowego stanu o numerze ν | $\mathrm J$ |
| $F(z)$ | Kąt bryłowy prostokąta unormowany przez pełny kąt bryłowy | $1$ |
| $a_x,a_y$ | Połówki długości boków prostokąta w płaszczyźnie źródła | $\mathrm m$ |
| $z$ | Odległość od rozważanej płaszczyzny powierzchni źródła | $\mathrm m$ |
| $H_z$ | Pole pochodzące wyłącznie od drugiego FM na osi z | $\mathrm{A\,m^{-1}}$ |
| $\sum,\int,\partial,\nabla$ | Suma, całka, pochodna cząstkowa i gradient. Wymiar wynika z miary lub zmiennej, gradient przestrzenny ma wymiar odwrotności długości | $\mathrm{m^{-1}}\ (\nabla)$ |
| $\sigma,\sigma_2$ | Współczynniki liniowy i kwadratowy z konwencji OOMMF | $\mathrm{J\,m^{-2}}$ |
| $A_{12}$ | Sztywność wiązania sąsiadujących regionów w przykładzie MuMax3 | $\mathrm{J\,m^{-1}}$ |
| $\rho_{ll}$ | Lokalny blok jednoelektronowej macierzy gęstości w bazie spinowej | $1$ |
| $f_\nu$ | Obsadzenie poziomu w rozkładzie Fermiego i Diraca | $1$ |
| $\mathbf p_l$ | Ślad lokalnego bloku macierzy gęstości z macierzami Pauliego. Indeks R wskazuje prawy koniec | $1$ |
| $\tau_{2,y}$ | Moment na prawym końcu w płaszczyźnie obrotu xz, wokół osi y | $\mathrm{N\,m}$ |

W całym dokumencie energia powierzchniowa jest w $\mathrm{J/m^2}$, a sztywność wymiany objętościowej w $\mathrm{J/m}$. Mnożnik 1000 przelicza $\mathrm{J/m^2}$ na $\mathrm{mJ/m^2}$. W testach stosujemy projektową konwencję $\mu_0=4\pi\,10^{-7}\,\mathrm{H/m}$. Oś z jest osią stosu. P, AP i 90 oznaczają odpowiednio stan równoległy, antyrównoległy oraz ortogonalny.

(assumptions-and-validity)=
## 4. Granice modelu i przegląd literatury

- **Sprzężenie przez metal.** Parkin i współautorzy [L2] zaobserwowali odwrócenia znaku w stosach z Ru lub Cr. Okres około 1,2 nm dotyczył konkretnego Co/Ru. Bloemen i współautorzy [L3] pokazali dla swoich próbek Co/Ru zanik amplitudy początkowo zgodny z odwrotnym kwadratem grubości i szybszy powyżej ok. 2 nm. To argument za tabelą materiałową z granicami stosowalności.
- **Struktura elektronowa.** Bruno i Chappert [L4], Bruno [L5] oraz Lang i współautorzy [L6] wiążą oscylacje z propagacją w przekładce, strukturą powierzchni Fermiego i zależnymi od spinu odbiciami na granicach. Możliwe jest kilka okresów jednocześnie. Wzór na parę punktowych spinów w swobodnym gazie 3D nie jest gotowym prawem powierzchniowym dla dwóch filmów. Zakaz ekstrapolacji do zerowej grubości ma również uzasadnienie fizyczne.
- **Niejednorodność.** Slonczewski [L7] podał mechanizm sprzężenia kwadratowego związany z fluktuacjami grubości Cr. Jawne rozdzielenie tej samej szorstkości i użycie już uśrednionego $J_2$ może dwukrotnie uwzględnić jej efekt. W metadanych przechowywać skalę uśrednienia.
- **Walidacja pomiarowa.** Dla CoFeB/Ru/CoFeB [L8] grubość FM wpływa na skręcenie magnetyzacji i częstotliwości modów. W badanej serii zmieniano grubość **FM**, zatem nie jest to gotowa krzywa $J_1(d_{\rm Ru})$. Weryfikować łącznie profile w osi z, pętlę i częstotliwości. Nie dopasowywać swobodnie $A$, $M_s$, $J_1$, $J_2$ do jednego pola przełączenia.
- **Ograniczenia.** A–C opisują lokalny, izotropowy i zachowawczy funkcjonał dwóch śladów FM. Zakładają powolną zmienność boczną w porównaniu ze skalą oddziaływania. Silna nielokalność, oddziaływania chiralne, nieciągła warstwa z mostkami bezpośredniej wymiany, uporządkowanie magnetyczne przekładki lub istotna polaryzacja indukowana wymagają osobnego modelu. MgO i metaliczne Ru wymagają własnych danych. Sprzężenie tunelowe, exchange bias, dipolowe sprzężenie od szorstkości i momenty prądowe mają osobne źródła energii lub pracy.

### 4.1. Inne solvery i zgodność konwencji

Porównanie dotyczy wskazanych implementacji. Odczytano kod sześciu lokalnych solverów i źródła TB2J. Nie wykonano ich symulacji. Ścieżki lokalne są względem `external_solvers/`. Przy porównaniu wartości globalnych zawsze zacząć od trzech zamrożonych konfiguracji z identycznym polem pokrycia.

| Solver i sprawdzony symbol | Realizacja, grubość NM i pułapka | Zastosowanie jako wzorca |
|---|---|---|
| [MuMax3](https://mumax.github.io/examples#ex_RKKY) · `3/engine/exchange.go`, `ScaleInterExchange` i `InterExchange`, `3/test/rkky.mx3` | Skalowanie dla sąsiednich obszarów. Dla pary izotropowej o równym kroku $A_{12}=J_1\Delta z/2$. Przy wspólnym $A$ skala wynosi $J_1\Delta z/(2A)$. Pusta komórka rozrywa to wiązanie. | Znak, energia względna i zależność skali od siatki dla $J_2=0$. Po pominięciu szczeliny nie porównywać bezpośrednio magnetostatyki. |
| [MuMax⁺](https://github.com/mumax/plus) · `plus/src/physics/exchange.cu`, `k_exchangeField`, `evalExchangeEnergyDensity` | Przeglądana ścieżka wymiany stosuje parametry między regionami sąsiadującymi. Parametr sztywności jest w J/m. | Kontrola tej samej redukcji. W tym operatorze nie znaleziono osobnego skoku pomiędzy nieprzylegającymi powierzchniami. |
| [OOMMF](https://math.nist.gov/oommf/doc/userguide21a3/userguide-xml/sec_oxsEnergies.html) · `oommf/oommf/app/oxs/ext/twosurfaceexchange.cc`, `Oxs_TwoSurfaceExchange::FillLinkList` i `ComputeEnergy` | Dwie listy powierzchni. Każda komórka pierwszej otrzymuje najbliższą z drugiej. Dopuszczone są wielokrotne przypisania. W lokalnym 21a0 energia łączna równych równoległych komórek to $2S[\sigma(1-c)+\sigma_2(1-c^2)]$. | Na równych powierzchniach 1:1 zacząć od $\sigma=J_1/2$, $\sigma_2=J_2/2$. Zweryfikować różnice energii i moment, ponieważ instrukcja podaje gęstość komórkową. Przetestować zamianę kolejności list. |
| [magnum.np](https://doi.org/10.1038/s41598-023-39192-5) · `magnum.np/magnumnp/field_terms/rkky.py`, `RKKYField`, `BiquadraticRKKYField` | Indeksy dwóch warstw z, także nieprzylegających. Rząd 0 wykorzystuje wartości komórkowe, rzędy 1 i 2 rekonstruują ślady na siatce równomiernej. Człon kwadratowy jest oddzielny. Odstęp nie wyznacza $J$. | Najlepszy drugi wzorzec testu kątowego, różnych grubości i serii $\Delta z$. Porównać pole styczne. Sprawdzić `tests/unit/rkky_test.py`. |
| [BORIS](https://github.com/SerbanL/Boris2) · `BORIS/Boris/SurfExchange.cpp`, `SurfExchange::Initialize`, `UpdateField` oraz `SurfExchangeCUDA.cu` | Nakładanie XY, porządek z i brak pośredniej przeszkody magnetycznej. Obliczenie pola używa $J_1+2J_2c$. Lokalny akumulator zawiera $-(J_1+2J_2c)c/\Delta z$ w badanej gałęzi. | Wzorzec doboru sąsiadów i momentu. Przed użyciem energii $J_2$ sprawdzić sumowanie globalne i różnicę skończoną. Sam lokalny zapis nie rozstrzyga globalnej normalizacji. |
| [NeuralMag](https://gitlab.com/neuralmag/neuralmag) · `neuralmag/neuralmag/field_terms/interlayer_exchange_field.py`, `InterlayerExchangeField.e_expr`, `dedm_expr` | Wymiana wartości między płaszczyznami węzłowymi XY. Symetryczna suma z czynnikiem 1/2. W odczytanym operatorze znaleziono człon liniowy w $c$. Przykład `demos/synthetic-antiferromagnet.py` używa małej gęstości w NM. | Wzorzec jawnej pary węzłów i pochodnej. W Fullmag stosować maski i właściwe masy magnetyczne, aby uniknąć sztucznych modów NM. |
| [TB2J](https://github.com/mailhexu/TB2J/blob/main/TB2J/exchangeCL2.py) · `ExchangeCL2.get_all_A`, `A_to_Jtensor` [L10] | Funkcje Greena i rozszczepienia spinowe z wejściowego Hamiltonianu. Kod rozróżnia pary z wektorem translacji i ich odwrotności. Wynik to parametry między atomami. | W etapie D zsumować właściwe wiązania między blokami, sprawdzić konwencję liczenia i podzielić przez obszar komórki. Lokalne stałe Heisenberga nie wystarczą do identyfikacji pełnego $J_2$. |

**Identyfikacja wersji.** MuMax3 `899177ce99b1d2c24e8166f0f5a90bf7ab0f40a6`, MuMax⁺ `20d8980f3edfddfb1952f0f4bdfad92478d3ba0d`, OOMMF `8880fff5446eeab030a18881b474814f1ea60687`, magnum.np `ff6507a90e3f06a4747afc19188dba4ffc1f12e0`, NeuralMag `e691c3131dc1b9f5dc9641eb4cf92ad96c7d4528`. Dla lokalnej kopii BORIS bez osobnego Git identyfikatory SHA-256 to `4775f619009319c01c8f8fc9233f3d5fb510da136cb0d7bb60c24fbd55f8449a` (CPP) i `c2680ac7123aef37ce37070bda7e0bdd4b51720d6f66c93b61278ed6bc6d9768` (CUDA). TB2J odczytano z publicznej gałęzi `main`. Przed porównaniem liczbowym przypiąć jej konkretną rewizję.

(python-api)=
## 5. Przykład kontrolny i interfejs Pythona

Poniższy skrypt zapisano w `study_iec.py`. Zachowuje układ scenariuszy etapowych z `tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`. Skrypt tworzy **wariant A** z geometryczną przerwą 1 nm pomiędzy bryłami. Nie deklaruje materiału NM. Wykonano przechwycenie jednego etapu i serializację przez `problem.to_ir(include_geometry_assets=False)`. Pole rozmagnesowania jest jawnie wyłączone. Wyniki krzywej podano jako cel analityczny.

```python
# %% Fullmag — test deklaracji i zapisu ProblemIR
import fullmag as fm

study = fm.study("iec_thin")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(2e-9, 2e-9, 2e-9)

# %% Dwie warstwy o grubości 2 nm, przerwa 1 nm
a = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 1e-9)), name="fm1")
b = study.geometry(fm.Box(20e-9, 20e-9, 2e-9).translate((0, 0, 4e-9)), name="fm2")
for layer in (a, b):
    layer.Ms = 1e6
    layer.Aex = 1e-11
    layer.alpha = 0.1
a.m = fm.init.UniformMagnetization((0.0, 1.0, 0.0))
b.m = fm.init.UniformMagnetization((0.0, -1.0, 0.0))
study.exchange()
study.disable_demag()
study.couplings.interlayer_exchange(
    a, b, J1=-5e-4, J2=0.0, surface_selector="auto_facing", coupling_id="iec12"
)

# %% Etap i obserwacja obu warstw
study.stages.add_hysteresis_sweep(
    field_values_mT=[0.0, 125.0, 250.0, 375.0, 475.0, 500.0, 525.0, 600.0],
    initial_protocol="as_authored", branch_mode="virgin_curve",
    direction=(1.0, 0.0, 0.0), per_layer_magnetization=True,
)
```

### 5.1. Parametry i mapowanie

Skróty w tabeli oznaczają `C = study.couplings`, `I = fm.InterlayerExchangeCoupling`, `U = study.stages.add_hysteresis_sweep`, `c[] = couplings[]`, `R = problem_meta.runtime_metadata.runtime_selection`, `BP = backend_policy`. Skrót 4×FP64 oznacza docelowe cztery warianty z ograniczeniami sekcji 8. „Zapis” dotyczy wyłącznie warstwy deklaracji. Zakresy pola są podane w jednostce autorskiej mT, współczynnik do SI wynosi $10^{-3}$. Dla kątów w tabelach CSV stosujemy stopnie, obliczenia pochodnych wykorzystują radiany.

| Parametr | Typ | Domyślnie | SI | Walidacja | Rola | Obsługa | Cel IR |
|---|---|---|---|---|---|---|---|
| `C.rkky.source, C.rkky.target` | obiekt | `wymagane` | $1$ | dwa końce typu surface, inaczej ValueError | para powierzchni | zapis | `c[].source, c[].target` |
| `C.interlayer_exchange.source, C.interlayer_exchange.target` | obiekt | `wymagane` | $1$ | powierzchnie lub obiekty z selektorem, dwa różne FM dla planu | para IEC | 4×FP64 | `c[].source, c[].target` |
| `C.rkky.J1` | float | `wymagany` | $\mathrm{J\,m^{-2}}$ | skończony, dowolny znak | człon liniowy | zapis | `c[].parameters.j1` |
| `C.interlayer_exchange.J1` | float | `wymagany` | $\mathrm{J\,m^{-2}}$ | skończony, dowolny znak | człon liniowy | 4×FP64 | `c[].parameters.j1` |
| `C.interlayer_exchange.J2` | float lub None | `None` | $\mathrm{J\,m^{-2}}$ | skończony lub brak, pominięty daje 0 w planie | człon kwadratowy | 4×FP64 | `c[].parameters.j2` |
| `C.interlayer_exchange.surface_selector` | obiekt lub str | `None` | $1$ | top, bottom, left, right, front, back, auto_facing, marker:nazwa lub obsługiwany selektor. Wykonanie zależy od metody | reguła wyboru | 4×FP64 z ograniczeniami | `c[].source.selector, c[].target.selector` |
| `C.rkky.coupling_id, C.interlayer_exchange.coupling_id` | str lub None | `None` | $1$ | brak lub pusty daje ID pochodne, identyfikator unikatowy w IR | tożsamość | zapis / 4×FP64 | `c[].coupling_id` |
| `C.rkky.enabled, C.interlayer_exchange.enabled` | bool | `True` | $1$ | konwersja bool, wyłączony pomijany | aktywacja | zapis / 4×FP64 | `c[].enabled` |
| `C.rkky.capability_policy, C.interlayer_exchange.capability_policy` | str | `require_runtime` | $1$ | require_runtime lub authored_only, pozostałe ValueError | polityka wykonania | zapis / 4×FP64 | `c[].capability_policy` |
| `I.source, I.target` | obiekt | `wymagane` | $1$ | po rozwiązaniu powierzchnie dwóch FM | końce obiektu IEC | 4×FP64 | `c[].source, c[].target` |
| `I.J1, I.J2` | float | `J1 wymagany, J2 0.0` | $\mathrm{J\,m^{-2}}$ | wartości skończone przy konwersji | stałe obiektu IEC | 4×FP64 | `c[].parameters.j1, c[].parameters.j2` |
| `I.surface_selector` | obiekt lub str | `auto_facing` | $1$ | jak w C.interlayer_exchange | odpowiadające ściany | 4×FP64 z ograniczeniami | `c[].source.selector, c[].target.selector` |
| `I.id, I.enabled, I.capability_policy` | str lub None, bool, str | `None, True, require_runtime` | $1$ | jak w rejestrze, po to_coupling | ID, aktywacja i polityka | 4×FP64 | `c[].coupling_id, c[].enabled, c[].capability_policy` |
| `fm.study.problem_name` | str lub None | `None` | $1$ | jawna niepusta nazwa w przykładzie | nazwa problemu | 4×FP64 | `problem_meta.name` |
| `study.engine` | str | `wymagany przy wywołaniu` | $1$ | tutaj fdm, jawna metoda | rodzina solvera | FDM w przykładzie | `BP.requested_backend` |
| `study.device.spec, study.device.precision` | str, str lub None | `spec wymagany, precision None` | $1$ | tu cpu i double, gpu wymaga urządzenia | sprzęt i precyzja | CPU w przykładzie | `R.device, BP.execution_precision` |
| `study.mode.execution_mode` | str | `wymagany` | $1$ | tu strict | tryb | 4×FP64 | `validation_profile.execution_mode` |
| `study.cell.dx, dy, dz` | float | `wymagane` | $\mathrm m$ | dodatnie skończone długości | rozmiar komórki | FDM | `BP.discretization_hints.fdm.cell` |
| `fm.Box, translate` | trzy długości i wektor | `podane jawnie` | $\mathrm m$ | dodatnie wymiary, skończone przesunięcie | rozmiar i środek | FDM w przykładzie | `geometry.entries[].base.size, geometry.entries[].by` |
| `study.geometry.shape, name` | kształt, str | `kształt wymagany, body` | $1$ | unikatowa nazwa w tym stosie | przypisanie bryły | 4×FP64 | `geometry.entries[], regions[], magnets[].name` |
| `layer.Ms` | float | `podano jawnie` | $\mathrm{A\,m^{-1}}$ | dodatnie i skończone w FM | magnetyzacja nasycenia | 4×FP64 | `materials[].saturation_magnetisation` |
| `layer.Aex` | float | `podano jawnie` | $\mathrm{J\,m^{-1}}$ | skończone, dodatnie w przykładzie | wymiana w FM | 4×FP64 | `materials[].exchange_stiffness` |
| `layer.alpha` | float | `podano jawnie` | $1$ | nieujemne i skończone | tłumienie | 4×FP64 | `materials[].damping` |
| `layer.m, fm.init.UniformMagnetization` | wektor 3D | `wymagany w przykładzie` | $1$ | jednostkowy, skończony | początkowy stan | 4×FP64 | `magnets[].initial_magnetization.value` |
| `study.exchange.enabled` | bool | `True` | $1$ | włączyć w obu FM | wymiana objętościowa | 4×FP64 | `energy_terms[].kind = exchange` |
| `study.disable_demag()` | bez argumentów | `jawne wywołanie` | $1$ | sprawdzić nieobecność demag | izolacja IEC | 4×FP64 | `energy_terms[] bez demag` |
| `U.field_values_mT` | sekwencja float | `None` | $\mathrm T$ | skończone wartości, osobna lista zamiast zakresu. W IR mT i metadane konwersji | pole kontrolne | FDM CPU w przykładzie | `study.field_values_mT` |
| `U.initial_protocol, U.branch_mode` | str, str | `positive_saturation, major_loop` | $1$ | tu as_authored i virgin_curve | początek i gałąź | FDM CPU w przykładzie | `study.initial_protocol, study.branch_mode` |
| `U.direction` | trzy liczby | `None` | $1$ | niezerowy wektor, tu jednostkowy w osi x | kierunek pomiaru | FDM CPU w przykładzie | `study.direction` |
| `U.per_layer_magnetization` | bool | `False` | $1$ | True w teście | wynik na warstwę | FDM CPU w przykładzie | `study.per_layer_magnetization` |

Uchwyty obiektów bez selektora nie stają się automatycznie końcami powierzchniowymi w metodzie rejestru. W niej użyć dwóch jawnych powierzchni albo `surface_selector="auto_facing"`. Obiekt `I` ma inne wartości domyślne. Jego `to_coupling()` realizuje mapowanie do ogólnego wpisu, a samodzielny `I.to_ir()` zwraca wersjonowany opis MTJ z innymi nazwami pól. Do porównań z planem używać serializacji całego problemu.

(problem-ir)=
## 6. ProblemIR i semantyka wykonania

Poniżej dokładny element `couplings[0]` przechwyconej deklaracji. Pełny dokument znajduje się w `problem_iec.json` w archiwum. W tym przykładzie występują `ir_version=0.3.0`, `mtj_schema_version=1.0.0`, `energy_terms=[exchange]`, dwie pozycje w `magnets` i `study.kind=hysteresis`. IEC jest w `couplings`. Samo szukanie RKKY w `energy_terms` pominęłoby ten wkład.

```json
{
  "coupling_id": "iec12",
  "kind": "interlayer_exchange",
  "source": {
    "kind": "surface",
    "object": "fm1",
    "selector": "auto_facing"
  },
  "target": {
    "kind": "surface",
    "object": "fm2",
    "selector": "auto_facing"
  },
  "enabled": true,
  "parameters": {
    "kind": "interlayer_exchange",
    "j1": -0.0005,
    "j2": 0.0
  },
  "capability_policy": "require_runtime"
}
```

Wpisy `Rkky{j1}` i `InterlayerExchange{j1,j2}` są odrębne [I1–I2]. W drugim brak `j2` oznacza zero po rozstrzygnięciu. Wersja schematu MTJ nie jest wskaźnikiem obecności IEC. W badanym przykładzie żądanie zapisu magnetyzacji na warstwę samo wpływa na jej emisję. Wymagać kontroli parametrów, końców, stosowalności i obecności rzeczywistego deskryptora.

(round-trip-and-failure-semantics)=
## 7. Zachowanie przy eksporcie, błędach i wznowieniu

1. **Requested intent.** Zachować pierwotny rodzaj, ID, kolejność końców, podane lub pominięte $J_2$, regułę selekcji, urządzenie, precyzję i tryb. Python → IR → edytor → eksport Python → IR porównać po jawnej normalizacji. Serializer ma osobne odgałęzienia dla obu nazw [A5]. Nie zmieniać znaczenia zapisanych modeli podczas odczytu.
2. **Resolved execution.** Oddzielić intencję od wybranego backendu, rzeczywistego urządzenia, wersji formuły, par, powierzchni i danych materiałowych. Wymuszony GPU ma zwrócić błąd przy niedostępności. W trybie automatycznym podać przyczynę zmiany. Odróżnić przyjęcie przez planer od wykonania operatora.
3. **Validation errors.** Błąd ma wskazać ID i obie strony. Odrzucić wartości nieskończone i NaN, nieistniejące obiekty, ten sam obiekt, niejednoznaczną parę, nieobsługiwane ściany, brak pokrycia i nieprawidłowy certyfikat. Po nieudanej rekonfiguracji zachować poprzednią spójną sesję. Testy P0 mają potwierdzić, które przypadki wymagają naprawy.
4. **Unsupported combinations.** Aktywne `authored_only` nie uprawnia do wykonania. Do czasu rozstrzygnięcia migracji utrzymać odrzucenie aktywnego `rkky`. Proponowana nowa wersja akceptuje alias tylko po jednoznacznym wskazaniu pary, z zapisem pochodzenia i $J_2=0$. Historyczne projekty korzystają ze starej reguły do jawnej konwersji. Nie dopuścić równoczesnego użycia aliasu i IEC na tej samej parze.
5. **Wznowienie.** Zmiana geometrii, mapy par, masek, materiału, tablicy lub interpolacji unieważnia odpowiednie części planu sesji. Zmiana współczynników nie powinna wymuszać ponownej triangulacji przy tej samej geometrii i semantyce regionów. Zmiana odstępu musi odświeżyć jądra magnetostatyczne. Porównać zimny start, aktualizację i odtworzenie checkpointu.

(discrete-realization)=
## 8. Dyskretyzacja i urządzenia

| Metoda | Urządzenie | Co potwierdza kod dla A | Co odrębnie sprawdzić dla B–D |
|---|---|---|---|
| FDM | CPU | Rust `CpuReference`, pary komórek, wspólne pole powierzchni, lokalne $M_s$, rozdział energii po połowie [F1] | Jawny rejestr NM bez siatki spinów. Test niejednakowych kroków i przesuniętych śladów. |
| FDM | GPU | CUDA, operator pola nad uporządkowanymi listami sąsiadów CSR, redukcja energii na parę [F2–F3] | Zgodność masek, sumowania i buforów z CPU, identyfikator GPU, brak niedozwolonych transferów. |
| FEM | CPU | MFEM, certyfikat v3, oddzielne węzły, całkowanie powierzchniowe P1, masa ważona $M_s$ [M1–M2] | Spójność grubości i roli NM, zbieżność kwadratury i projekcji w stożku. |
| FEM | GPU | CUDA, pole zbierane według węzłów, energia i różnica energii na parach [M3–M4] | Zgodność rezydentnej ścieżki z tą samą kwadraturą, masą i próbą kroku na CPU. |

Wszystkie cztery warianty mają historyczne dowody w określonym zakresie MTJ FP64. Żaden wynik z tego raportu nie promuje nowego przebiegu natywnego. FP32 ani dowolne metody widmowe nie są objęte proponowanym pierwszym odbiorem.

### FDM · CPU · IEC

`resolve_z_facing_pair_cells` buduje pary dla aktywnych skrajnych komórek. Na zgodnych siatkach bierze pełną ścianę, na niezgodnych liczy iloczyn długości przecięć w XY [P3]. Zachować osobną objętość każdej strony. Przy przesunięciu kontrolować sumę powierzchni, brak duplikatów i wzajemność momentu. Dla stałych $J$ odległość fizyczna zmienia jądro dipolowe, bez bezpośredniej zmiany współczynnika IEC.

### FDM · GPU · IEC

`create_multilayer_v2` przenosi deskryptory do natywnego ABI. Wkład pola jest zbierany po obu stronach, energia liczona po parach. Testować również skrajne maski, różne $M_s$ i zredukowaną energię przy wyłączonych pozostałych interakcjach. Warianty czasowy i BDMM mają różne ograniczenia. `flatten_stack` w BDMM wymaga pełnych, przyległych w kolejności stosu, unikatowych par wzdłuż z [P7].

### FEM · CPU · IEC

Certyfikat v3 rozpoznaje `matched_facet_pair` i `split_coincident_pair`. `touching_conformal` ze wspólnymi węzłami magnetycznymi nie daje dwóch niezależnych wektorów i jest odrzucany [P5, M1]. Wariant split ma zerowy odstęp i nie może udawać fizycznej warstwy. W stożku kod stosuje średnią z obszarów dwóch trójkątów i wspólne współrzędne barycentryczne. To określona mapa pomiędzy powierzchniami, a nie pionowe przecięcie XY. Najpierw porównywać FDM i FEM na płaskim, równym pokryciu.

### FEM · GPU · IEC

Przetestować osobno `iec_field_csr_gather_kernel`, `iec_energy_blocks_kernel` i różnicę energii używaną w minimalizacji. Skoki konfiguracji, odrzucenie kroku i wznowienie nie mogą używać wcześniejszej wersji $J$. Uwzględnić zmiany stanu w każdej ocenie prawej strony RK. Pomiar transferów obejmuje rozgrzane kroki bez jawnie żądanego eksportu.

### 8.1. Wykonany test objętości NM

W scenariuszu `_configure_coaxial_cone_study` [G6] odtworzyłem trzy ferromagnetyki i dwie przerwy w ściętym stożku. Gmsh 4.15.2, certyfikat `mixed_layer_topology_certificate.v3` o statusie `accepted`. Brak ścian osieroconych, niezgodnych i nienależących do rozmaitości. Zapis i odczyt zachowały identyfikator topologii.

| Granice z [nm] | Identyfikator i przypisana rola | Pryzmaty / pary | Objętość [m³] | Obszar par [m²] |
|---|---|---:|---:|---:|
| 4–5 | `spacer_1_pl_rl`, `metallic_ohmic` | 608 / 608 | 2,90431 · 10⁻²³ | 2,90434 · 10⁻¹⁴ |
| 9–10 | `spacer_2_rl_fl`, `insulating` | 608 / 608 | 2,65830 · 10⁻²³ | 2,65833 · 10⁻¹⁴ |

Tylko para PL–RL ma w tej deklaracji IEC. Druga para jest kontrolą geometrii. Klasyfikacja `metallic_ohmic` jest w tym przypadku wnioskowana z deklaracji IEC [G1], a sama rola `insulating` nie identyfikuje MgO. Maksymalne przesunięcie w płaszczyźnie wyniosło około 0,816 nm. Z tego powodu dla pierwszej wersji prawa grubościowego proponuję zdefiniować $d$ jako różnicę wysokości płaskich granic wzdłuż z, a nie odległość pomiędzy przesuniętymi węzłami.


(implementation-mapping)=
## 9. Plan wdrożenia

### 9.1. Kontrakt przekładki i danych

Poniższe nazwy pól są **propozycją** dla nowej wersji schematu. Nie są gotowymi wywołaniami Pythona. Zostawić `interlayer_exchange` jedynym operatorem energii. W pierwszej wersji obsłużyć płaskie, równoległe powierzchnie wzdłuż z i jeden spójny region NM pomiędzy wskazanymi FM. Nakładanie częściowe włączyć po udokumentowaniu miary aktywnego pokrycia. Obce ciało magnetyczne w środku, brak ciągłości NM lub nierozstrzygnięte dopasowanie oznaczają odrzucenie automatycznego parowania.

| Nowy zapis | Typ i jednostka | Wymagania, źródło prawdy i zachowanie wsteczne |
|---|---|---|
| `spacers[].id, geometry_ref, material_ref` | napisy, $1$ | Stabilne, unikatowe ID. Geometria fizyczna musi istnieć. Materiał zawiera typ NM, skład i identyfikator preparatyki. Brak regionu w starym przypadku A nie tworzy elementów automatycznie. |
| `spacers[].lower, upper, axis` | dwa ID oraz oś, $1$ | Wymagane dwa różne FM, w wersji pierwszej oś z. Sprawdzić orientację, grubość, brak przenikania i pełność kolumny. |
| `couplings[].spacer_ref` | opcjonalne ID, $1$ | Obowiązkowe dla B–D. Referencja musi zgadzać się z parą, certyfikatem i zakresem XY. Dla B zachować stałe $J$. |
| `couplings[].law` | typ wyliczeniowy, $1$ | `constant` domyślnie, `table` dla C, `electronic_result` dla D. Dokładnie jedno źródło współczynników na parę. Nie sumować tabeli z jawnie wpisanymi stałymi. |
| `law.data_ref, digest, interpolation` | tekst, $1$ | Dla C plik lub niezmienna zawartość, identyfikator danych i metoda. Początkowo interpolacja liniowa, zakaz ekstrapolacji. |
| `d_m, J1_J_m2, J2_J_m2` | liczby FP64, m i J/m² | Co najmniej dwa ściśle rosnące dodatnie węzły, wartości skończone. Brak całej kolumny $J_2$ tylko przy jawnej deklaracji modelu biliniowego. Brak pojedynczej wartości jest błędem. |
| `series_id, stack, T_K, source, uncertainty` | metadane, K i J/m² | Identyfikator próbki, oba FM i grubości, materiał i orientacja NM, temperatura, technologia, niepewność grubości w m, niepewność sprzężenia, DOI lub plik pomiarowy. Brak niepewności zgłosić jawnie. |
| `resolved.spacer` i `resolved.iec` | wynik planera | Zapisać ID, obie powierzchnie, metodę wyznaczenia $d$, zakres $d$, miarę, pokrycie, liczbę par, wagi interpolacji, wynikowe współczynniki, wersję formuły i skróty. Nie nadpisywać deklaracji. |

**Wspólna geometria.** Obliczać grubość z położenia fizycznych powierzchni. Jeśli użytkownik dodatkowo deklaruje nominalną wartość, przechowywać ją do porównania i odrzucać sprzeczność powyżej zapisanej tolerancji geometrii. Nie zaokrąglać subnanometrowej szczeliny do wielokrotności komórki FM. Testować również translację całego stosu. W A dopuszczalne są rozdzielone stopnie swobody bez dodatniej przerwy. W B–D wymagane jest $d>0$.

**Dyskretna NM.** W FDM zarejestrować niemagnetyczną warstwę fizyczną z własnymi granicami, maską i ewentualną siatką potencjału lub transportu. Zachować położenia centrów FM w przesuniętych jądrach Newella. Dla jednorodnej NM o względnej przenikalności 1 magnetostatyka metodą splotu może analitycznie uwzględnić odstęp, bez dodatkowych spinów. W FEM użyć tej samej siatki współdzielonej, osobnych markerów NM i dwóch śladów FM. Potencjał magnetostatyczny przechodzi przez NM. Między FM i NM uwzględnić właściwy skok normalnej składowej magnetyzacji. Nie narzucać zerowego potencjału na tych wewnętrznych granicach.

**Brak sztucznej dynamiki.** W NM nie ma równania LLG, szumu magnetycznego, źródła magnetyzacji, wymiany objętościowej ani dzielenia przez $M_s$. Węzeł na granicy może mieć masę magnetyczną od elementów FM. Węzły wyłącznie NM jej nie mają. Współrzędne potencjału, prądu lub akumulacji spinu mogą istnieć w NM. Nie zmniejszać $M_s$ do arbitralnie małego dodatniego epsilonu. Przy innych przenikalnościach lub indukowanej magnetyzacji potrzebny jest odrębny kontrakt.

### 9.2. Od tablicy do rzeczywistego mechanizmu

**C.** Dla znanej serii wyznaczyć wartości na każdej parze. Jeżeli grubość jest stała, można użyć obecnego deskryptora i wersjonowanej informacji o pochodzeniu. Jeżeli zależy od położenia, potrzebny jest współczynnik na parę komórek lub punkt kwadratury i jego rozsyłanie do obu stron, z identycznym użyciem w energii, polu i hesjanie. Zmiana grubości w trakcie dynamiki mechanicznej wymaga dodatkowo pochodnej po geometrii. Pierwsze wydanie zakłada nieruchomy stos.

**Wdrożenie C03.** [Opis mapy i pomiary](rkky/README.md#etap-c03-lokalna-grubość-ru) oraz [przykład dla Py/Ru/Py](../../examples/rkky_ru_map.py) uzupełniają projekt. Wprowadzona mapa efektywnej grubości w globalnych współrzędnych XY zmienia wymianę na nieruchomym styku. Planer interpoluje grubość, a następnie wyznacza osobno oba współczynniki z tej samej tabeli. FDM pobiera jedną próbkę w środku każdego aktywnego pola wspólnego. FEM stosuje sześć próbek kwadratury na parę trójkątów. Symulacja zachowuje zmierzoną grubość geometryczną do obliczeń magnetostatycznych. Szczegóły metody, ograniczenia i dane odtwarzalne podaje [macierz C03](rkky/Macierz-C03.csv).

```{math}
:label: eq-iec-table
u=\frac{d-d_k}{d_{k+1}-d_k},\qquad
J_b(d)=(1-u)J_{b,k}+uJ_{b,k+1},\quad b\in\{1,2\},\quad 0\le u\le1 .
```

W razie braku tabeli dopuścić niezależne stałe w A lub B, bez wymyślania okresu. Syntetyczny test interpolacji w załączniku zawiera punkty (nm, mJ/m²) równe (0,6; −0,50), (0,8; −0,25), (1,0; +0,25), (1,2; +0,50). Przejście przez zero przypada na 0,9 nm i **nie odpowiada żadnemu zidentyfikowanemu metalowi**. Na odcinku zmiany znaku podać przedział niepewności wynikający również z błędu grubości. Jeśli przedział obejmuje zero, oznaczyć znak jako nierozstrzygnięty.

**D.** Oddzielny moduł oblicza elektroniczną energię stosu dla ustalonych kierunków FM. Dla minimalnego testu wybrać łańcuch o jednym orbitalu na pozycję, dwóch składowych spinowych, bez sprzężenia spin–orbita. Jedna płaszczyzna FM na każdym końcu, pomiędzy nimi $n$ pozycji NM pozbawionych własnego rozszczepienia wymiennego. Hamiltonian i wielki potencjał poniżej definiują **własny test regresyjny**, nie specyfikację materiałową Ru.

```{math}
:label: eq-iec-electron
\mathcal H_{l,l+1}=\mathcal H_{l+1,l}=-t_0 I_2,\qquad
\mathcal H_{ll}=
\begin{cases}
-\Delta\,\mathbf m_i\cdot\boldsymbol\sigma & l\ \text{na końcu FM }i,\\
0 & l\ \text{wewnątrz NM},
\end{cases}
\qquad
\Omega(\theta)=-k_BT\sum_\nu\ln\!\left[1+\exp\left(\frac{\mu-\varepsilon_\nu(\theta)}{k_BT}\right)\right].
```

Użyć jednostek energii eV w obliczeniu widma i przeliczyć $\Omega/S$ na J/m² przed zastosowaniem wzorów z sekcji 2.1. W referencji $t_0=1$ eV, $\Delta=0{,}3$ eV, $\mu=0{,}3$ eV, $k_BT=0{,}05$ eV, $S=(0{,}3\,\mathrm{nm})^2$. Dla każdego $n=1,\ldots,16$ porównać P, AP, 90° oraz niezależnie 30°, 60°, 120° i 150°. Po odcięciu przeskoku lub wyzerowaniu rozszczepienia sprzężenie znika. Obrót obu momentów o ten sam kąt nie zmienia widma.

| Liczba pozycji NM | $J_1$ [mJ/m²] | $J_2$ [mJ/m²] | Maks. reszta poza trzema kątami [mJ/m²] |
|---:|---:|---:|---:|
| 1 | −11,27205 | 16,05041 | 1,71330 |
| 2 | −36,98093 | 0,12921 | 0,27483 |
| 3 | −25,43780 | 0,69471 | 0,18886 |
| 4 | 3,23219 | 5,78503 | 0,07474 |
| 5 | −21,73557 | −0,72121 | 0,00243 |
| 6 | 29,55080 | −0,85441 | 0,08579 |

Dla $n=1$ maksymalna reszta wynosi 1,7133 mJ/m², około 6,3% sumy modułów współczynników. To zamierzona próba wykrywania błędu redukcji. Nie przekazywać dwóch stałych jako kompletnego modelu, jeśli błąd energii lub momentu przekracza przyjęty budżet. Użyć wówczas danych kątowych z ciągłą pochodną albo rozszerzyć funkcjonał i ponownie zweryfikować jego wariację.

**Co faktycznie wyznaczać wewnątrz NM.** W załączonym obliczeniu elektronowym przy 60° zapisano obsadzenia i lokalne wartości oczekiwane macierzy Pauliego w każdej pozycji. Wektor pierwszego FM jest tu skierowany wzdłuż z, a drugiego w płaszczyźnie xz. Dodatni obrót przebiega wokół osi y. Blok $\rho_{ll}$ otrzymujemy z sumy projektorów na stany własne ważonych obsadzeniami. Ślad bloku daje liczbę elektronów na pozycji. Wektor $\mathbf p_l$ jest bezwymiarowy, a jego pomnożenie przez połowę zredukowanej stałej Plancka daje spinowy moment pędu. Zerowe lokalne rozszczepienie w NM nie wyklucza indukowanej polaryzacji elektronów.

```{math}
:label: eq-iec-profile
f_\nu=\left[1+\exp\left(\frac{\varepsilon_\nu-\mu}{k_BT}\right)\right]^{-1},\qquad
\mathbf p_l=\operatorname{Tr}(\rho_{ll}\boldsymbol\sigma),\qquad
\tau_{2,y}=\Delta\left(\cos\theta\,p_{R,x}-\sin\theta\,p_{R,z}\right)
=-\frac{\partial\Omega}{\partial\theta}.
```

W pliku `profil_NM.csv` jest 168 wierszy obejmujących 16 konfiguracji wraz z oboma końcami FM. Dla czterech pozycji NM wartości składowej z, od strony pierwszego FM, wynoszą −0,07172, +0,04632, +0,01790, −0,02863. Po wyłączeniu rozszczepienia na obu końcach polaryzacja znika. Moment z lokalnej polaryzacji zgadza się z centralną różnicą potencjału dla kroku $10^{-4}$ rad z maksymalną różnicą $5{,}45\cdot10^{-11}$ eV. To równowagowa odpowiedź nośników w modelu testowym. W C nie wprowadza ona dodatkowej zmiennej LLG w NM.

**Przejście do materiału.** Wybrać stos o znanej strukturze, np. Co/Cu(100) jako porównanie do [L6]. Określić warstwy atomowe, potencjały, płaszczyznę interfejsu, grubości FM, potencjał chemiczny i warunki brzegowe. Dla płaskiego stosu zsumować wkłady z dwuwymiarowej strefy Brillouina z wagami znormalizowanymi na komórkę. W obliczeniu otwartym wykorzystać różnicę gęstości stanów lub potencjału z funkcji Greena, zapewniając tę samą konwencję termodynamiczną. Przy stałej liczbie cząstek porównywać odpowiednią energię swobodną, nie mieszać jej z $\Omega$ dla zmiennego $\mu$. Zagęszczać siatkę pędów w płaszczyźnie i całkowanie energii. Oddzielić liczbę warstw atomowych od kroku FM. Skontrolować obie granice komórki periodycznej i liczbę sprzężeń na komórkę.

Dla wyników TB2J [L10] zsumować pary między blokami zgodnie z konwencją Hamiltonianu, po usunięciu podwójnego liczenia. Sprawdzić wynik z niezależną różnicą P–AP. Dla dużych kątów nie zakładać równoważności z małymi obrotami wokół jednego stanu. Dla realnego Ru wymagać osobnej serii grubości i źródła danych o interfejsach. Pierwsza integracja D jest wykonywana przed startem LLG. Wykorzystuje wynik wersjonowany jak w C. Współbieżne obliczenia elektronowe w każdym kroku czasu wykraczają poza adiabatyczny model równowagowy.

### 9.3. Kolejność zmian i kryteria odbioru

| Etap | Główny właściciel zmian | Praca i zależności | Co pozwala przejść dalej |
|---|---|---|---|
| 0 · zamrożenie A | `docs/physics/1010…`, `docs/physics/0104-material…`, `docs/validation/mtj-qualification-matrix.md` | Uzgodnić znak, definicję pola i miary, statusy, wersję źródeł. Utworzyć przypadki izolowane obok B1. | Jedna nota normatywna dla IEC, oczekiwane liczby i testy P0 przed zmianą zachowania. |
| 1 · poprawność A | `model/couplings.py`, `fullmag-ir`, `fullmag-plan`, kod eksportu [A1–P7] | Rozstrzygnąć alias, walidować kierunki i duplikaty po wyborze ścian. Nie dodawać drugiego jądra. | A01–A08, wersjonowane ścieżki migracji i wsteczny odczyt. |
| 2 · dokładność A | `fullmag-engine/src/multilayer_mtj.rs`, `backends/fdm/gpu/cuda/interactions/`, `backends/fem/` | Porównać z analityką i solverami. Zmienić schemat brzegowy tylko przy wykazanej potrzebie. | A09–A12 i testy B1 na właściwych konfiguracjach. Zapisać koszt i błąd przy tej samej dokładności. |
| 3 · tożsamość NM | Python i IR [A2, I1, G1–G5], planer [P2–P6] | Po 1 dodać wersjonowany opis warstwy, dwie granice, grubość, rodzaj i powiązanie z parą. Uzgodnić źródło geometrii z transportem. | B01–B03, kontrola starych projektów, geometrii i błędów. |
| 4 · rozwiązanie B | `plan_fdm_multilayer`, MFEM, adaptery i artefakty [F1–M4] | Po 2 i 3 uruchomić najpierw CPU, potem GPU. Uwzględnić odległość w demag i maskę NM w każdej ocenie pola. | B04–B07. Rozbieżności metody i urządzenia raportować oddzielnie. |
| 5 · kalibracja C | Rozszerzenie schematu i moduł interpolacji planera | Po 4 dodać jednolitą tablicę. Następnie osobna wersja ABI dla map przestrzennych, jeżeli są dane i potrzeba. | C01–C04, rozdział zbioru uczącego i walidacyjnego, odnawianie buforów i metadane. |
| 6 · fizyka D | Osobny moduł elektronowy lub importer, powiązany z C | Prototyp można badać równolegle. Integracja po C. Model łańcucha, następnie powtarzalne porównanie materiałowe i redukcja kątowa. | D01–D04. Sam łańcuch nie wystarcza do etykiety materiałowej. |
| 7 · wydanie | Utrzymanie kwalifikacji, UI i dokumentacji | Po każdym odebranym poziomie uzupełnić macierz, eksport, wznowienia, publiczny przykład, pochodzenie danych i ograniczenia. | R01–R03 i zestaw dowodów przypisany do commitu. Nie nadpisywać statusów niezbadanych wariantów. |

Własność obliczeń pozostaje w modułach interakcji. Runner składa deskryptory, prowadzi sesję i zapisuje wyniki. Nie umieszczać nowej fizyki w ogólnym moście MFEM ani w kodzie UI. Dla stałych $J$ prekompilować mapę par raz na rewizję. Dla $J_2$ aktualizować iloczyn skalarny i pochodną przy każdej ocenie stanu. Dla rozwiązania z mapą współczynników porównać zużycie pamięci i czas kroku z tą samą liczbą par przy stałym sprzężeniu.


(validation)=
## 10. Procedura kwalifikacji i macierz testów

**Kolejność.** Rozpocząć od zamrożonego stanu w FP64. Wyłączyć demag, DMI, anizotropię, temperaturę, bias i transport, jeśli dany test ich nie wymaga. Włączyć wymianę wewnątrz FM tam, gdzie jest częścią wzorca. Dodać kolejno relaksację, dynamikę, pole dipolowe i ewentualny transport. W przypadkach nieizolowanych wykonać kontrolę z wyzerowanym IEC na tym samym stanie magnetyzacji.

**Budżet błędów.** Progi poniżej są proponowanymi kryteriami odbioru. Obowiązujące ostrzejsze testy projektu zachowują pierwszeństwo. Dla energii przyjąć jako skalę całkowity aktywny obszar razy $|J_1|+|J_2|$, dla momentu na jednostkę powierzchni $|J_1|+2|J_2|$, dla pola tę ostatnią wielkość podzieloną przez $M_st$ w konwencji B. Dla pola wektorowego brać maksimum normy różnicy po aktywnych komórkach. Przy zerowym sprzężeniu stosować kontrolę absolutną do $10^{-14}\,\mathrm{J/m^2}$ oraz $10^{-12}\,\mathrm T$ po izolacji składnika. Nie dzielić przez obserwowaną wartość bliską zera.

### 10.1. Liczby odniesienia

| Kąt [°] | $e$ [mJ/m²] | $\tau_{2,z}/S$ [mJ/m²] | $B_{1,y}$ [T] | $B_{2,x}$ [T] |
|---:|---:|---:|---:|---:|
| 0 | 0,600000 | 0,000000 | 0,000000 | −0,218750 |
| 30 | 0,508013 | 0,336603 | −0,168301 | −0,210377 |
| 60 | 0,275000 | 0,519615 | −0,259808 | −0,187500 |
| 90 | 0,000000 | 0,500000 | −0,250000 | −0,156250 |
| 120 | −0,225000 | 0,346410 | −0,173205 | −0,125000 |
| 150 | −0,358013 | 0,163397 | −0,081699 | −0,102123 |
| 180 | −0,400000 | 0,000000 | 0,000000 | −0,093750 |

Tabela dotyczy $J_1=-0{,}5$ i $J_2=-0{,}1$ mJ/m², pierwszego momentu wzdłuż x, drugiego w XY, z parametrami A06. W niezależnej kontroli 54 stanów pięciopunktowa pochodna po kącie przy kroku $10^{-4}$ rad różniła się od przeciwnego momentu najwyżej o $1{,}56\cdot10^{-15}\,\mathrm{J/m^2}$. To test spójności wzorca, nie wynik backendu.

- **Cienkie warstwy A09.** Dla $M_s=10^6$ A/m, $t=2$ nm, $J_1=-0{,}5$ mJ/m² otrzymujemy 500 mT. Dla 125, 250 i 375 mT składowa $m_x$ obu FM wynosi odpowiednio 0,25, 0,50 i 0,75. W punkcie 250 mT iloczyn skalarny wynosi −0,5. Przy skanie od nasycenia zaburzyć dokładnie współliniowy stan, by uniknąć sztucznej równowagi.
- **Próg w grubych warstwach A10.** Preferować zmianę znaku najmniejszej wartości własnej stycznego hesjanu stanu nasyconego. Alternatywnie dopasować kwadrat poprzecznej składowej na interfejsie w kilku zwężanych przedziałach poniżej progu i wyznaczyć miejsce zerowe. Nie wyznaczać progu tylko z przestrzennie uśrednionego namagnesowania. Kontrolować zbieżność profilu i ciągłość gałęzi.
- **Mody A11.** Liniaryzacja LLG wokół wspólnego kierunku dla dwóch identycznych spinów daje dla modu zgodnego częstość proporcjonalną do $B$, a dla przeciwfazowego do $B+2(J_1+2J_2)/(M_st)$. Stałą proporcjonalności jest moduł współczynnika żyromagnetycznego w Hz/T. Nie stosować do pola w A/m bez konwersji. Dobrać długość zapisu oraz estymator częstotliwości tak, aby błąd ekstrakcji był mniejszy od tolerancji, i powtórzyć przy mniejszej amplitudzie.
- **Pole kontrolne B05.** Źródło o wymiarach 20 × 20 × 2 nm jest jednorodnie namagnesowane wzdłuż z. W środku drugiego filmu grubości 2 nm pole osiowe pochodzi z różnicy kątów bryłowych dwóch prostokątów. W zapisie poniżej $a_x=a_y=10$ nm i $t=2$ nm. Dla $d=0{,}6$ i $1{,}2$ nm wynik $H_z/M_s$ wynosi odpowiednio 0,08270464 i 0,07947321. Dla komórki o skończonym rozmiarze porównać całkę po jej objętości albo zagęścić siatkę do granicy punktowej. Nieskończone jednorodne warstwy z periodycznością w obu kierunkach nie są dobrym testem zależności pola zewnętrznego od odległości.

```{math}
:label: eq-iec-stray
F(z)=\frac{1}{\pi}\arctan\frac{a_xa_y}{z\sqrt{z^2+a_x^2+a_y^2}},\qquad
\frac{H_z}{M_s}=F(d+t/2)-F(d+3t/2).
```

### 10.2. Macierz odbioru

W kolumnie stanu „wzorzec” oznacza oczekiwanie analityczne lub obliczenie niezależne. „Historyczne” odsyła do wersji wskazanej w sekcji 1.1. Warianty bez kwalifikacji nie dziedziczą statusu innej metody. Edytowalna macierz CSV ma też kolumny na wynik, powiązany artefakt i rewizję.

| ID | Obszar | Procedura | Kryterium | Stan |
|---|---|---|---|---|
| A01 | API i IR | Przechwycić skrypt i oba warianty nazw. Spróbować niejawnych końców i NaN. | Jedno IEC, właściwe znaki i jednostki. Aktywne rkky odrzucone przez planer v1. Błędne dane odrzucone. | częściowo · Python |
| A02 | Planer | Powtórzyć parę z drugim ID i zamienić strony. Połączyć alias i IEC, wskazać ten sam FM. | Próba podwójnego wpisu kończy się błędem bez podwojenia energii. Osobne odwrócenie pojedynczej pary pozostawia E i pola fizyczne bez zmian. | do wykonania |
| A03 | Geometria | Testować auto_facing, top/bottom, left, jawny marker, marker brakujący, pustą maskę i zero pokrycia. | Zgodna para lub jawny błąd. Brak podmiany nieobsługiwanej ściany na inną. Przy zerowym pokryciu brak planu. | do wykonania |
| A04 | Energia | Wykonać 54 przypadki z katy.csv na zamrożonych FM i odjąć identyczny stan z IEC wyłączonym. | Energia raz na parę. Względem wzorca błąd znormalizowany ≤ 10⁻¹⁰. Odtworzone J₁ i J₂ z P, AP, 90°. | wzorzec |
| A05 | Pochodna | Obrócić osobno każdą stronę o ±ε, ε od 10⁻³ do 10⁻⁷ rad. Zróżnicować energię po kącie. Powtórzyć dla niejednorodnego pola P1. | Minimum błędu ≤ 10⁻⁶ skali momentu, malejący błąd przed zaokrągleniem. Dwa momenty znoszą się do 10⁻¹⁰ skali. | wzorzec |
| A06 | Pola | Jedna komórka na FM. Mₛ = 1,0 i 0,8 MA/m, grubości 2 i 4 nm. Powtórzyć po podwojeniu grubości jednej komórki. | Pole tej strony maleje dwukrotnie. Drugie bez zmian. Przy 90° dla wariantu mieszanego B₁y = −0,25 T i B₂x = −0,15625 T. | wzorzec |
| A07 | Pokrycie | Dwa kwadraty 20 × 20 nm, przesunięcie (5, 0) nm, różne siatki, następnie maska odejmująca 20 nm². | Suma wag 300, potem 280 nm² przy dokładnie reprezentowalnej masce. Błąd względny ≤ 10⁻¹⁰. Wspólny obrót nie zmienia E. | do wykonania |
| A08 | Relaksacja | Tylko IEC, zaburzone początki po obu stronach minimum. J₁ = 0,2 i J₂ = −0,2 mJ/m². Osobno czysty ujemny J₂. | Odpowiednio 60° i 90° ± 0,1°. Bez napędu energia po zaakceptowanych krokach minimalizacji nie rośnie ponad tolerancję algorytmu. | wzorzec |
| A09 | Dwie cienkie FM | Uruchomić study_iec.py. Przy progu zagęścić siatkę pola do kroku ≤ 1 mT i sprawdzić malejący próg zatrzymania. | Bsat = 0,500 T ± 2 mT. Błąd bezwzględny mₓ ≤ 0,002 poza ± 2 mT wokół progu. Porównać obie warstwy z cienkie.csv. | wzorzec |
| A10 | Grube FM | Parametry sekcji 2.3. Porównać Δz = 4, 2, 1, 0,5, 0,25, 0,125 nm oraz 0,0625 nm w 1D. Podwoić domenę. Wyznaczyć próg z utraty stabilności. | h → 5. Na wybranej siatce produkcyjnej błąd ≤ 2%, wpływ domeny i ekstrakcji osobno ≤ 0,2%. Raportować punkt 2 nm, także gdy jest poza progiem. | wzorzec |
| A11 | Dynamika | Dwie identyczne FM jak w A09, J₁ = +0,5 mJ/m², J₂ = 0, B = 0,1 T, γ/2π = 28 GHz/T, bez demag i tłumienia. Wzbudzić obie symetrie małym wychyleniem. | Mody 2,8 oraz 16,8 GHz, odchylenie ≤ 0,5%. Potwierdzić fazę i zbieżność po skróceniu kroku. Wykonać tylko na obsługiwanej ścieżce. | wzorzec |
| A12 | Regresja SAF | Powtórzyć B1 z polaryzacją wymienną, testy gradientu, wariacji FEM i parytetu natywnego z przypiętego commitu. | B1 FDM sprawdza progi w sąsiedztwie +146,367 i −503,094 mT z tolerancją detekcji 10 mT. Zachować ostrzejsze lokalne asercje i osobny test FEM z FDM. | historyczne |
| B01 | Certyfikat v3 | Zapisać i ponownie odczytać stos stożkowy G6. Porównać objętości, identyfikator topologii i liczbę par. | Trzy regiony FM, dwie NM, dwie pary markerów i brak wad topologii. Liczba trójkątów może zależeć od generatora. | wykonano · siatka |
| B02 | Tożsamość NM | Spróbować sprzecznego d, ujemnej grubości, innego materiału, dodatkowego FM na drodze, niejednoznacznego sąsiada i granicy zespolonej. | Jawne odrzucenie każdego niepoprawnego połączenia. Dopuszczalny split o d = 0 wyłącznie w A. | do wykonania |
| B03 | Maska NM | Utworzyć 1, 2, 4 i 8 podwarstw NM przy tym samym d. Włączyć diagnostykę liczby stopni swobody oraz energii osobno na regionach. | Zero niezależnych spinów i źródeł pola w NM. Brak NaN oraz wkładu NM do mas magnetycznych. Sumy i pola IEC dla stałych śladów zgodne do 10⁻¹⁰. | do wykonania |
| B04 | Równoważność A i B | Ta sama odległość fizyczna i identyczne ślady FM, ten sam J. Demag wyłączone. Zmieniać d od 0,6 do 1,2 nm przy stałym pokryciu. | Niezmienna różnica eAP − eP = −1,0 mJ/m² przy J₁ = −0,5 mJ/m². Brak bezpośredniego czynnika 1/d. Wartości z przekladka.csv. | wzorzec |
| B05 | Magnetostatyka | Wyłączyć IEC. Namagnesować dolny prostopadłościan w +z. Odjąć pole własne odbiornika w identycznej konfiguracji. Zmieniać d i zagęszczać siatkę. | Pole odległego FM dąży do analitycznego pola punktowego z sekcji 10. Cel ≤ 1% po zbieżności. Rozróżnić średnią komórkową i punkt. | wzorzec |
| B06 | Zerowe IEC | J₁ = J₂ = 0, brak demag i napędów. Obrócić tylko drugi FM. Osobno zmienić stałą wymiany drugiego FM. | Zerowa zmiana pola i momentu pierwszego FM do tolerancji absolutnej. Brak wymiany objętościowej przez NM. | do wykonania |
| B07 | Transport opcjonalny | Przy zamrożonych FM odwrócić prąd, potem go wyzerować. Porównać profil potencjału z rezystancją warstwy d/(σel S) dla przewodnika jednorodnego. | Zadane IEC nie zależy od prądu. Przy braku źródeł nierównowagowych statyczny STT zanika. Bilans prądu i rezystancja do 0,1% po zbieżności. | do wykonania |
| C01 | Interpolacja | Użyć hipotetycznej tabeli z sekcji 9.2, węzłów i środków przedziałów oraz 0,5 i 1,3 nm poza dziedziną. | Znak zmienia się przy 0,9 nm. Błąd absolutny w zerze ≤ 10⁻¹² J/m². Zakaz ekstrapolacji i powielonych węzłów. | wzorzec |
| C02 | Pochodzenie | Zmienić jedno J w tabeli, próbkę, temperaturę, jednostki i wersję interpolacji. Wznowić poprzedni projekt. | Zmiana tożsamości prawa odświeża plan. Niekompatybilna seria odrzucona. Powtórzenie bez zmian daje te same wartości. | do wykonania |
| C03 | Mapa lokalna | Podzielić obszar na równe połowy z przeciwnymi J₁ przy J₂ = 0. Powtórzyć dla samych J₂. Ustawić kąt 60°. | Energia IEC i wypadkowy moment warstwy znoszą się. Lokalne zmiany magnetyzacji mają przeciwne znaki i nie zanikają. | [wdrożenie i weryfikacja](rkky/README.md#etap-c03-lokalna-grubość-ru) |
| C04 | Walidacja serii | Odłożyć całą niezależną serię lub bloki grubości z obu stron zmiany znaku. Sprawdzić znak, zera, amplitudę, pętle i dostępne mody. | Przed dopasowaniem ustalić niepewności. Trafność znaku poza pasmem niepewności i położenie zera w przedziale pomiarowym. Bez danych brak statusu materiałowego. | wymaga danych |
| C04 3D | [Próbka skończona i uskok](rkky/c04_3d/Metoda.md) | Porównać pole odmagnesowania z całką powierzchniową i obie trajektorie LLG przy stałym odstępie Ru. | [Wyniki czterech ścieżek](rkky/c04_3d/README.md) obejmują 124 symulacje. Błąd przyrostu sprzężenia magnetostatycznego na gęstej siatce do 10%, błąd początkowej pochodnej do 5%. | Sprawdzono numerycznie dla zadanej geometrii. |
| D01 | Łańcuch | Dla n od 1 do 16 zdiagonalizować Hamiltonian z sekcji 9.2, sprawdzić trzy kąty i cztery dodatkowe. | Porównać z lancuch_TB.csv, różnice energii ≤ 10⁻¹⁰ eV. Nie zastępować reszty dopasowania zerem. | wzorzec |
| D02 | Symetria | Wyzerować Δ lub odłączyć wiązanie. Obrócić oba spiny wspólnie. Nie włączać sprzężenia spin–orbita. | Różnice odpowiednich potencjałów poniżej 10⁻¹² eV dla modelu kontrolnego. | wykonano · model |
| D03 | Redukcja | Porównać wartości z P, AP i 90° z dodatkowymi kątami i pochodną uzyskaną z niezależnych obliczeń elektronowych. | Dla redukcji do J₁,J₂ proponowane maks. 2% skali energii i momentu. Przy przekroczeniu wstrzymać redukcję. n = 1 z testu D01 to kontrola negatywna. | częściowo · model |
| D04 | Materiał | Zagęścić próbkowanie pędów i energii. Porównać konfiguracje interfejsów oraz co najmniej jedną serię odniesienia z tego samego stosu. | Budżet numeryczny ≤ 1% amplitudy serii osobno dla obu zagęszczeń. Dodatkowo warunek C04 i jawne ograniczenia modelu. | wymaga danych |
| R01 | Urządzenia | Uruchomić FP64 na CPU i wymaganym GPU dla tej samej siatki i stanu. Sprawdzić pola, energię, różnicę próbnego kroku, RK i stan końcowy. | Błąd statyczny ≤ 10⁻⁹ skali i krótki ustalony przebieg ≤ 10⁻⁸ w m. Brak fallbacku, pominięć oraz nieplanowanych transferów po rozgrzaniu. | do wykonania |
| R02 | Sesja i eksport | Porównać scenę, Python, IR i plan. Zmieniać osobno J, d, maskę oraz tabelę i sprawdzić restart oraz nieudaną rekonfigurację. | Zgodność pól fizycznych i odrębna historia żądania. Poprzedni spójny stan po błędzie. Brak starych buforów. | do wykonania |
| R03 | Dowody | W czystej przypiętej rewizji uruchomić kwalifikację, zapisać źródła, sprzęt, konfigurację, wynik każdego testu i braki. | Zero pominiętych wymaganych prób. Oddzielny status dla metody, urządzenia, wersji prawa i materiału. | do wykonania |

### 10.3. Jak odtworzyć i zapisać dowody

1. **Obliczenia kontrolne.** Wypakować archiwum. W jego katalogu polecenie `python referencje.py nowe_wyniki` utworzy świeży katalog z sześcioma plikami CSV i `wyniki.json`. Wymaga Pythona 3, NumPy i SciPy. Sprawdzono na Pythonie 3.12.2, NumPy 2.1.3, SciPy 1.14.1. Uruchamiać bez `-O`. Zbiory `katy.csv` i `grube.csv` zawierają sprawdzone rachunki. `przekladka.csv` powtarza wartości odniesienia dla różnych podziałów NM, co definiuje oczekiwaną niezmienniczość. Nie symuluje tych podziałów.
2. **Deklaracja Fullmag.** Z katalogu archiwum uruchomić `python sprawdz_deklaracje.py ŚCIEŻKA_DO_REPO` dla wskazanego stanu źródeł. Narzędzie odtwarza etap, porównuje istotne pola z `problem_iec.json` i nie uruchamia solvera. Testy Pythona obejmują `test_mtj_api.py` i `test_api.py` z filtrem `rkky or interlayer or b1_study_lowering or surface_coupl`. W `test_mtj_m21_public_script_e2e.py` użyć `-k test_coaxial_cone`. Dwa testy CLI są poza tym filtrem.
3. **Przed wykonaniem natywnym.** W czystej przypiętej rewizji zweryfikować dane zakresu przez `just verify-mtj-v1-scope` i tożsamość źródeł przez `just verify-mtj-clean-source`. Użyć właściwej produkcyjnej procedury repozytorium i kontenerów należących do tej rewizji. Recepta `just run-mtj-qualification <backend_container> <frontend_container> <cuda_device>` prowadzi kwalifikację istniejących przypadków MTJ. `just verify-mtj-qualification` sprawdza dowody. Nowe identyfikatory A–D i R wymagają własnych prób i włączenia do rejestru. Sam obecny zestaw MTJ ich nie wykonuje.
4. **Minimalny zapis.** Dla każdego przypadku zachować niezmienną deklarację, IR, plan, commit, identyfikator kompilacji, tożsamość urządzenia i precyzję, algorytm i kroki, stan wejściowy, certyfikat lub tabelę par, dane i jednostki $J$, energię każdej interakcji i całkowitą, momenty oraz magnetyzacje na warstwę, liczby iteracji, powód zakończenia, błędy względem wzorca i wynik odbioru. W testach transferów dołączyć liczniki H2D/D2H. W testach dynamiki zapisać okres próbkowania.
5. **Statusy.** Brak GPU lub pominięta próba oznacza brak dowodu. Przed zmianą statusu sprawdzić, czy żądane urządzenie rzeczywiście wykonało krok oraz czy nie użyto ukrytego zastępstwa. Zachować osobne artefakty porównania między solverami i między urządzeniami.

(limitations)=
## 11. Granice wniosku i decyzja wydaniowa

- [x] Odnaleziono właściwe ścieżki API, IR, planera i operatorów, źródła porównawcze oraz historyczne dowody.
- [x] Sprawdzono utworzenie deklaracji, certyfikat stożkowego stosu i zestaw niezależnych danych odniesienia.
- [ ] Uruchomić izolowane testy natywne A oraz regresje B1 na bieżącym CPU i GPU. Zmierzyć rzeczywistą zbieżność przy zmianie kroku. Zweryfikować selektory i duplikaty.
- [ ] Powiązać powierzchnie z regionem NM w obu dyskretyzacjach, zweryfikować wyzerowanie energii magnetycznej w NM, zmianę demag i zgodność wznowień.
- [x] Wykonać [C04 na odłożonych grubościach](rkky/README.md#etap-c04-walidacja-na-odłożonych-grubościach) z badaną zmianą znaku, amplitudą, pętlą i modami. [Wyniki liczbowe](rkky/c04/matrix.csv) obejmują FDM i FEM na CPU i GPU.
- [x] Sprawdzić [magnetostatykę 3D, uskok i krótką dynamikę niekolinearną](rkky/c04_3d/README.md) dla obu metod i urządzeń. [Mapa kodu i rewizja](rkky/c04_3d/source-map.json) obejmują także poprawkę pola własnego FDM.
- [ ] Uzyskać niezależne pomiary tego samego stosu z pełnym budżetem niepewności. Sam odczyt wykresów nie wystarcza do kwalifikacji materiałowej.
- [ ] Potwierdzić model elektronowy na układzie o znanej strukturze. Rozszerzenie na nielokalność, sprzężenia chiralne, zależność od czasu lub ruch granic wymaga oddzielnej kwalifikacji.

**Pierwszy pakiet prac obejmuje etapy 0–2.** Warunkiem odbioru jest zgodność pojedynczej pary, zachowanie znaku i skali, poprawna identyfikacja powierzchni oraz zmierzona zbieżność w grubej warstwie. Samo odtworzenie pętli z dopasowanym $J_1$ nie rozdziela błędów dyskretyzacji od błędów parametrów.

(scientific-bibliography)=
## 12. Literatura i źródła pierwotne

1. **L1** · D. Suess i in. (2023). [Accurate finite-difference micromagnetics of magnets including RKKY interaction](https://doi.org/10.1103/PhysRevB.107.104424). Phys. Rev. B 107, 104424. Warunek brzegowy, cienkie i grube warstwy, błąd dyskretyzacji. [Pełny preprint](https://arxiv.org/abs/2206.11063).
2. **L2** · S. S. P. Parkin, N. More i K. P. Roche (1990). [Oscillations in exchange coupling and magnetoresistance in metallic superlattice structures](https://doi.org/10.1103/PhysRevLett.64.2304). Phys. Rev. Lett. 64, 2304. Bezpośredni dowód oscylacji w Co/Ru, Co/Cr i Fe/Cr.
3. **L3** · P. J. H. Bloemen i in. (1994). [Oscillatory interlayer exchange coupling in Co/Ru multilayers and bilayers](https://doi.org/10.1103/PhysRevB.50.13505). Phys. Rev. B 50, 13505. Zależność amplitudy od grubości Ru i ograniczenia asymptotyki.
4. **L4** · P. Bruno i C. Chappert (1992). [Ruderman-Kittel theory of oscillatory interlayer exchange coupling](https://doi.org/10.1103/PhysRevB.46.261). Phys. Rev. B 46, 261. Model oscylacji między warstwami i rola powierzchni Fermiego.
5. **L5** · P. Bruno (1995). [Theory of interlayer magnetic coupling](https://doi.org/10.1103/PhysRevB.52.411). Phys. Rev. B 52, 411. Interferencja elektronów w warstwie NM. Zob. również [wyprowadzenie z 1999 r.](https://doi.org/10.1088/0953-8984/11/48/305).
6. **L6** · P. Lang i in. (1996). [Ab initio calculations of interaction energies of magnetic layers in noble metals: Co/Cu(100)](https://doi.org/10.1103/PhysRevB.53.9092). Phys. Rev. B 53, 9092. Obliczenia KKR, grubość FM i chropowatość.
7. **L7** · J. C. Slonczewski (1991). [Fluctuation mechanism for biquadratic exchange coupling in magnetic multilayers](https://doi.org/10.1103/PhysRevLett.67.3172). Phys. Rev. Lett. 67, 3172. Wpływ fluktuacji grubości na składnik kwadratowy.
8. **L8** · A. Mouhoub i in. (2023). [Exchange energies in CoFeB/Ru/CoFeB synthetic antiferromagnets](https://doi.org/10.1103/PhysRevMaterials.7.044404). Phys. Rev. Materials 7, 044404. Jednoczesna identyfikacja wymiany w warstwach i między nimi.
9. **L9** · C. Abert i in. (2015). [A three-dimensional spin-diffusion model for micromagnetics](https://doi.org/10.1038/srep14855). Sci. Rep. 5, 14855. Prąd, akumulacja spinu i momenty nierównowagowe.
10. **L10** · X. He i in. (2021). [TB2J: A python package for computing magnetic interaction parameters](https://doi.org/10.1016/j.cpc.2021.107938). Comput. Phys. Commun. 264, 107938. Funkcje Greena i parametry modelu spinowego.
11. **L11** · F. Bruckner i in. (2023). [magnum.np: a PyTorch based GPU enhanced finite difference micromagnetic simulation framework](https://doi.org/10.1038/s41598-023-39192-5). Sci. Rep. 13. Warianty FDM dla RKKY, wzory 22–24.
12. **L12** · C. Abert i in. (2025). [NeuralMag: an open-source nodal finite-difference code for inverse micromagnetics](https://doi.org/10.1038/s41524-025-01688-1). npj Comput. Mater. 11, 193. Węzłowa dyskretyzacja i energia wariacyjna.
13. **L13** · S. Lepadatu (2020). [Boris computational spintronics](https://doi.org/10.1063/5.0024382). J. Appl. Phys. 128. Architektura wielu siatek i transport spinowy.

Dokumentację i kod poszczególnych solverów wskazano w sekcji 4.1. Wszystkie wartości, których źródłem jest własny przykład, mają charakter testowy. Przykład kontroli z punktu 2.3 korzysta z parametrów publikacji L1.

(source-code-index)=
## 13. Indeks kodu i dowodów

Łącza prowadzą do przypiętej rewizji projektu. Symbole stanowią trwały punkt odniesienia w obrębie pliku. Dla testów zaplanowanych odsyłacz do aktualnego operatora oznacza obiekt przyszłej weryfikacji. Nie potwierdza istnienia testu w repozytorium.

| ID | Ścieżka w repozytorium | Symbol | Odpowiedzialność | Zakres i dowód |
|---|---|---|---|---|
| [A1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/world.py#L9097) | `packages/fullmag-py/src/fullmag/world.py` | `class StudyCouplingsHandle` | Wejście study.couplings, delegacja do rejestru | API · A01, test Python |
| [A2](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/model/couplings.py#L154) | `packages/fullmag-py/src/fullmag/model/couplings.py` | `interlayer_exchange` | Walidacja J₁ i J₂, składanie końców | API · A01, test Python |
| [A3](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/model/couplings.py#L346) | `packages/fullmag-py/src/fullmag/model/couplings.py` | `_normalize_surface_selector` | Ściany i zapis prefiksu markera | API · A03, kod |
| [A4](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/model/couplings.py#L266) | `packages/fullmag-py/src/fullmag/model/couplings.py` | `class InterlayerExchangeCoupling` | Obiekt pomocniczy i jego dwa formaty | API · A01, kod |
| [A5](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/runtime/script_builder/domains/couplings_boundaries.py#L215) | `packages/fullmag-py/src/fullmag/runtime/script_builder/domains/couplings_boundaries.py` | `_emit_coupling_statements` | Eksport odrębnych rodzajów sprzężenia | API · R02, kod |
| [A6](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/model/problem.py#L3023) | `packages/fullmag-py/src/fullmag/model/problem.py` | `class Problem` | Serializacja sprzężeń i wersji MTJ | IR · A01, wykonany zapis |
| [A7](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/world.py#L8199) | `packages/fullmag-py/src/fullmag/world.py` | `add_hysteresis_sweep` | Definicja etapu i warstwowego zapisu | API · A09, wykonany zapis |
| [I1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-ir/src/model.rs#L728) | `crates/fullmag-ir/src/model.rs` | `CouplingIR` | Identyfikacja, końce, parametry i polityka | IR · A01, kod |
| [I2](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-ir/src/model.rs#L758) | `crates/fullmag-ir/src/model.rs` | `CouplingParametersIR` | Rkky i InterlayerExchange | IR · A01, kod |
| [I3](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-ir/src/mtj.rs#L655) | `crates/fullmag-ir/src/mtj.rs` | `ResolvedFdmInterlayerCouplingIR` | Tablice indeksów i wag oraz stałe IEC | FDM · A07, kod |
| [I4](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-ir/src/mtj.rs#L691) | `crates/fullmag-ir/src/mtj.rs` | `ResolvedFemInterlayerCouplingIR` | Pary tri3 i identyfikator topologii | FEM · B01, kod |
| [I5](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-ir/src/lib.rs#L1924) | `crates/fullmag-ir/src/lib.rs` | `validate_region_owned_semantics` | Kontrola unikatowych ID i skończonych wartości | IR · A02, kod |
| [I6](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-ir/src/lib.rs#L3403) | `crates/fullmag-ir/src/lib.rs` | `validate_coupling_endpoint` | Weryfikacja obiektu i selektora | IR · A03, kod |
| [P1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/validate.rs#L367) | `crates/fullmag-plan/src/validate.rs` | `region_coupling_is_executable_for_backend` | Dopuszczalność nazw oraz typów końców | Plan · A01, kod |
| [P2](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/mtj.rs#L721) | `crates/fullmag-plan/src/mtj.rs` | `validate_mtj_problem_legality` | Wymagania ścieżki i wymuszonego GPU | Plan · R01, kod |
| [P3](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/mtj.rs#L1797) | `crates/fullmag-plan/src/mtj.rs` | `resolve_z_facing_pair_cells` | Aktywne komórki i przecięcia w XY | FDM · A07, kod |
| [P4](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/mtj.rs#L1934) | `crates/fullmag-plan/src/mtj.rs` | `resolve_fdm_multilayer_mtj_interfaces` | Rozstrzygnięcie par, identyfikacja ryzyk P0 | FDM · A02–03, kod |
| [P5](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/mtj.rs#L565) | `crates/fullmag-plan/src/mtj.rs` | `resolve_v3_pair_interface` | Selekcja par w certyfikacie v3 | FEM · A03, kod |
| [P6](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/mtj.rs#L3139) | `crates/fullmag-plan/src/mtj.rs` | `resolve_fem_mtj_interfaces` | Przekazanie węzłów i współczynników | FEM · B03, kod |
| [P7](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/bdmm.rs#L145) | `crates/fullmag-plan/src/bdmm.rs` | `flatten_stack` | Dodatkowe warunki dla BDMM | FDM · A02, kod |
| [P8](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/fdm.rs#L5775) | `crates/fullmag-plan/src/fdm.rs` | `plan_fdm_multilayer` | Plan siatek i pól magnetostatycznych | FDM · B05, kod |
| [G1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/model/problem.py#L838) | `packages/fullmag-py/src/fullmag/model/problem.py` | `compute_coaxial_spacer_metadata` | Wnioskowana rola NM na podstawie IEC | FEM · B01, test siatki |
| [G2](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py#L2961) | `packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py` | `_resolve_coaxial_swept_frustum_stack` | Jawna lub wyprowadzona przekładka stosu | FEM · B01, test szczeliny |
| [G3](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py#L2459) | `packages/fullmag-py/src/fullmag/meshing/_gmsh_types.py` | `class SpacerRegionV3` | Region NM, grubość, objętość i pryzmaty | FEM · B01, test siatki |
| [G4](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-ir/src/mixed_certificate_v3.rs#L776) | `crates/fullmag-ir/src/mixed_certificate_v3.rs` | `interface_marker_by_name` | Dokładne porównanie nazwy interfejsu | FEM · A03, kod |
| [G5](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py#L8818) | `packages/fullmag-py/src/fullmag/meshing/_gmsh_swept.py` | `generate_swept_frustum_stack_mesh` | Generacja domeny i mapowanie powierzchni | FEM · B01, test siatki |
| [G6](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/tests/test_mtj_m21_public_script_e2e.py#L38) | `packages/fullmag-py/tests/test_mtj_m21_public_script_e2e.py` | `_configure_coaxial_cone_study` | Dane geometryczne testu stożka | FEM · B01, wykonano |
| [F1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-engine/src/multilayer_mtj.rs#L132) | `crates/fullmag-engine/src/multilayer_mtj.rs` | `visit_mtj_interfaces` | Wkłady obu stron, energia i objętości | FDM CPU · A04–06, kod |
| [F2](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fdm/gpu/cuda/interactions/multilayer_interlayer_exchange.cu#L35) | `backends/fdm/gpu/cuda/interactions/multilayer_interlayer_exchange.cu` | `multilayer_mtj_iec_field_kernel` | Zbieranie pola CSR | FDM GPU · R01, kod |
| [F3](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fdm/gpu/cuda/interactions/multilayer_interlayer_exchange.cu#L104) | `backends/fdm/gpu/cuda/interactions/multilayer_interlayer_exchange.cu` | `multilayer_mtj_iec_energy_partials_kernel` | Energia raz na parę | FDM GPU · A04, kod |
| [F4](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/spin_transport.rs#L2599) | `crates/fullmag-plan/src/spin_transport.rs` | `resolve_fdm_multilayer_tier2_spin_transport` | Niemagnetyczny przewodnik w transporcie | FDM · B07, kod |
| [F5](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-runner/src/fdm/gpu/cuda/native.rs#L1779) | `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs` | `create_multilayer_v2` | Przekazanie planu do CUDA | FDM GPU · R01, kod |
| [F6](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-runner/src/fdm/cpu/multilayer_reference.rs#L3654) | `crates/fullmag-runner/src/fdm/cpu/multilayer_reference.rs` | `accumulate_multilayer_mtj_for_contexts_with_vcma` | Przekazanie stanów do operatora | FDM CPU · A09, kod |
| [M1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fem/cpu/mfem/interactions/interlayer_exchange.cpp#L66) | `backends/fem/cpu/mfem/interactions/interlayer_exchange.cpp` | `configure_interlayer_exchange` | Kontrola węzłów i symetryczna miara | FEM CPU · B01–03, kod |
| [M2](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fem/cpu/mfem/interactions/interlayer_exchange.cpp#L183) | `backends/fem/cpu/mfem/interactions/interlayer_exchange.cpp` | `compute_interlayer_exchange_field` | Wariacja P1 i energia | FEM CPU · A04–06, kod |
| [M3](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fem/gpu/cuda/interactions/mtj/interlayer_exchange_kernels.cu#L193) | `backends/fem/gpu/cuda/interactions/mtj/interlayer_exchange_kernels.cu` | `iec_field_csr_gather_kernel` | Kwadratura i pole na GPU | FEM GPU · R01, kod |
| [M4](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fem/gpu/cuda/interactions/mtj/interlayer_exchange_kernels.cu#L282) | `backends/fem/gpu/cuda/interactions/mtj/interlayer_exchange_kernels.cu` | `iec_energy_blocks_kernel` | Redukcja energii | FEM GPU · A04, kod |
| [M5](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-runner/src/native_fem/mtj_interfaces.rs#L784) | `crates/fullmag-runner/src/native_fem/mtj_interfaces.rs` | `session_key_signature` | Tożsamość stanu interfejsów | FEM · R02, kod |
| [M6](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/mtj.rs#L3034) | `crates/fullmag-plan/src/mtj.rs` | `build_fem_mtj_dg0_material_fields` | Składanie pól elementowych materiału | FEM · B03, kod |
| [T1](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/tests.rs#L4402) | `crates/fullmag-plan/src/tests.rs` | `rkky_unsupported_blocks_runtime_plan` | Wymagane odrzucenie starej ścieżki | Plan · A01, odczyt |
| [T2](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/tests/test_api.py#L4011) | `packages/fullmag-py/tests/test_api.py` | `test_two_object_couplings_example_uses_explicit_exchange_and_rkky` | Deklaracja przykładu z dwiema interakcjami | API · A01, wykonano |
| [T3](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-engine/src/multilayer_mtj.rs#L332) | `crates/fullmag-engine/src/multilayer_mtj.rs` | `mtj_multilayer_energy_gradient` | Kontrola gradientu dyskretnego | FDM CPU · A05, odczyt |
| [T4](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-runner/tests/mtj_m1_1_saf_b1.rs#L373) | `crates/fullmag-runner/tests/mtj_m1_1_saf_b1.rs` | `benchmark_b1_saf_spin_flop_hysteresis_cpu` | Progi B1 z polaryzacją wymienną | FDM CPU · A12, odczyt |
| [T5](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-runner/tests/mtj_m2_1_b1_fem_saf.rs#L900) | `crates/fullmag-runner/tests/mtj_m2_1_b1_fem_saf.rs` | `fem_b1_saf_v3_hysteresis_matches_fdm_multilayer_within_2_percent` | Porównanie FDM i FEM | FEM CPU · A12, odczyt |
| [T6](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fem/tests/fem_mtj_interfaces_variational_fd_test.cpp#L1369) | `backends/fem/tests/fem_mtj_interfaces_variational_fd_test.cpp` | `main` | Uruchamia test_cpu_variational_fd_direct, różnice skończone i odrzucenie sprzężonych węzłów | FEM CPU · A05, odczyt |
| [T7](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/backends/fem/tests/fem_eigen_mtj_analytical_test.cpp#L763) | `backends/fem/tests/fem_eigen_mtj_analytical_test.cpp` | `add_rkky` | Buduje parę dla test_rkky_saf_and_dg0_analytical sprawdzającego mody własne | FEM · A11, odczyt |
| [T8](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-runner/tests/mtj_m1_1_saf_b1.rs#L647) | `crates/fullmag-runner/tests/mtj_m1_1_saf_b1.rs` | `cuda_heun_heterogeneous_dz_no_demag_matches_cpu_reference_with_combined_mtj_terms` | Kontrola niejednakowych grubości i parytetu | FDM GPU · R01, odczyt |
| [T9](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-runner/tests/mtj_m2_1_b1_fem_saf.rs#L1267) | `crates/fullmag-runner/tests/mtj_m2_1_b1_fem_saf.rs` | `cuda_fem_b1_saf_rk4_and_pgbb_match_cpu_within_1e_8_with_zero_warm_transfers` | Próby RK4 i minimalizacji | FEM GPU · R01, odczyt |
| [T10](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/tests/test_mtj_m21_public_script_e2e.py#L325) | `packages/fullmag-py/tests/test_mtj_m21_public_script_e2e.py` | `test_coaxial_cone_save_or_load_and_v3_certificate` | Zapis i odczyt certyfikatu | FEM · B01, wykonano |
| [T11](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/packages/fullmag-py/tests/test_mtj_api.py#L198) | `packages/fullmag-py/tests/test_mtj_api.py` | `test_b1_study_lowering_emits_additive_mtj_ir_and_legacy_ir_stays_clean` | Wpisy MTJ w ProblemIR | API · A01, wykonano |
| [T12](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/scripts/run_mtj_qualification.py#L450) | `scripts/run_mtj_qualification.py` | `_write_receipt` | Tworzenie dowodów kwalifikacji | Proces · R03, odczyt |
| [T13](https://github.com/MateuszZelent/fullmag/blob/63a6e201ceef94d136b14bcde331691c1bfe5803/crates/fullmag-plan/src/mtj.rs#L5425) | `crates/fullmag-plan/src/mtj.rs` | `mtj_m21_fem_admits_v3_tapered_spacer_stack_and_resolves_interfaces` | Plan dla stożka z NM | FEM · B02, odczyt |
