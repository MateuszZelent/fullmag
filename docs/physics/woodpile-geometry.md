# Geometria woodpile i ciągła powłoka ferromagnetyczna

(problem-statement)=
## 1. Co reprezentuje model

Każdy pręt ma eliptyczny przekrój, prostą część i dwa zakończenia
stanowiące połówki elipsoidy obrotowej. Kolejne warstwy biegną wzdłuż
osi X i Y. Geometria opisuje zadane położenie po wciśnięciu. Nie zawiera
modelu odkształcenia mechanicznego. Pełne pręty służą do kontroli
przekroju. W rekonstrukcji powlekanej przypisujemy Ni wyłącznie powłoce.
Ośrodek wewnątrz może mieć tę samą przenikalność co otoczenie w modelu
magnetostatycznym. To przybliżenie nie rozstrzyga przewodnictwa ani
innych własności materiału polimerowego.

(governing-equations)=
## 2. Konstrukcja i niezależne pomiary

Środek pręta wyznaczamy z numeru warstwy i pozycji w szeregu. Przesunięcie
poprzeczne jest dodawane w dwóch ostatnich warstwach każdego okresu.
Warstwa zerowa jest równoległa do X. Współrzędne lokalne obraca i przesuwa
transformacja całego obiektu.

```{math}
:label: eq-woodpile-position
z_k=(k-(N-1)/2)\,s,\qquad
u_{ki}=(i-(M-1)/2)\,a+\delta\,\mathbf{1}_{k\bmod 4\ge 2},\qquad
p=2h-s,\qquad a_z=4s .
```

Na wysokości w połowie odległości między osiami prostopadłych prostych
części wspólny przekrój jest kwadratem. Wynika to z przecięcia dwóch pasów
o szerokości cięciwy elipsy. Styczność oraz dodatnia szczelina dają pole
zerowe. Pomiar dotyczy obrysów przed scaleniem, także dla powłoki.

```{math}
:label: eq-woodpile-crossing
w=2r\sqrt{\max(0,1-(s/(2h))^2)},\qquad S=w^2 .
```

W płaszczyźnie poziomej zewnętrzna powierzchnia ma przekrój stadionu
wokół odcinka o długości $L-2r$. Obrót południka wokół pionowej osi
końca odcinka wyznacza zakończenie, a wyciągnięcie wzdłuż osi pręta
jego prostą część. Wektor normalny wynika z gradientu równania elipsy.
Wewnętrzny południk jest odsunięty wzdłuż tej jednostkowej normalnej.

```{math}
:label: eq-woodpile-offset
\mathbf{q}=(r\cos\theta,h\sin\theta),\qquad
\mathbf{v}=(\cos\theta/r,\sin\theta/h),\qquad
\mathbf{q}_t=\mathbf{q}-t\,\mathbf{v}/\lVert\mathbf{v}\rVert,\qquad
0<t<\min(r,h)^2/\max(r,h).
```

Dla dodatniej grubości sumujemy objętości zewnętrzne, a następnie
odejmujemy całą sumę rdzeni. Przy zerowej grubości obowiązuje osobny
wariant testowy pełnych prętów. Wzór na powłokę dotyczy dodatniej grubości.

```{math}
:label: eq-woodpile-shell
\Omega=\left(\bigcup_j B_j\right)\setminus\left(\bigcup_j C_j\right).
```

Poniżej minimalnego promienia krzywizny każdy pręt zewnętrzny można
odzyskać z rdzenia, odsuwając go o grubość powłoki. Suma Minkowskiego
z kulą rozdziela się względem unii. Dlatego obrys powłoki można zbudować
z prętów zewnętrznych. Odjęcie rdzeni dopiero po sumowaniu usuwa
przegrody w węzłach. W kącie wklęsłym liczy się najkrótsza odległość do
całego szkieletu. Promień wychodzący z jednej ściany może trafić najpierw
w drugą ścianę. Taki pomiar nie jest testem grubości odsłoniętej powłoki.

W próbie R3 mierzymy odpowiedź na wymuszenie harmoniczne zgodnie z równaniem
(1) Guo i in. Sumujemy zespolone amplitudy przed obliczeniem modułu. Osobno
całkujemy po całej powłoce Ni i po części oddalonej do około 255 nm od
bocznych krawędzi próbki. Ta druga definicja jest przybliżeniem maski z pracy.

```{math}
:label: eq-woodpile-intensity
I_D=\left|\int_D m_z\,\mathrm{d}V\right|^2 .
```

Dla liniowych elementów Tet4 całka na całym elemencie to iloczyn jego
objętości i średniej zespolonych wartości w wierzchołkach. Maska zakończeń
wybiera elementy według środka ciężkości. Należy sprawdzić zbieżność maski
na co najmniej dwóch siatkach. Wykresy globalny i zakończeń można dzielić
przez ich własne maksima, zachowując obie krzywe surowe. Osobna normalizacja
wyklucza porównanie bezwzględnych wysokości pików.

Próba C mierzy energię wymiany i moment pełnego kuponu dla tego samego
zadanego stanu. Spirala cykloidalna biegnie wzdłuż X i obraca się w XY.
Pole początkowe nie jest stanem równowagi. Solver ocenia wymianę w chwili
zerowej, bez kroku czasowego. Dla gładkiej spirali gęstość energii wymiany
jest stała i wynosi $A(2\pi/\lambda)^2$. Interpolacja P1 zmienia tę wartość.

```{math}
:label: eq-woodpile-convergence
\begin{aligned}
\mathbf m(x)&=(\cos(2\pi x/\lambda),\,\sin(2\pi x/\lambda),\,0),\\
E_h &= A\int_V \lVert\nabla\mathbf m_h\rVert^2\,\mathrm dV,\qquad
\boldsymbol\mu_h=M_s\int_V\mathbf m_h\,\mathrm dV,\\
\overline{\mathbf m}_W&=\frac{1}{|W|}\int_W\mathbf m_h\,\mathrm dV .
\end{aligned}
```

Całkujemy niezależnie po czworościanach magnetycznych. Gradient w elemencie
jest stały, a średnia pola liniowego równa średniej wartości w wierzchołkach.
Do okna zaliczamy elementy o środku ciężkości do 20 nm od środka kuponu.
Raport zawiera objętość dyskretnego okna, jego aproksymacja zmienia się z siatką.

(symbols-and-si-units)=
## 3. Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka |
|---|---|---|
| $N$ | Liczba warstw | $1$ |
| $M$ | Liczba prętów w warstwie | $1$ |
| $k$ | Indeks warstwy od zera | $1$ |
| $i$ | Indeks pręta od zera | $1$ |
| $z_k$ | Wysokość osi warstwy | $\mathrm{m}$ |
| $u_{ki}$ | Położenie poprzeczne osi | $\mathrm{m}$ |
| $a$ | Okres w płaszczyźnie | $\mathrm{m}$ |
| $\delta$ | Przesunięcie poprzeczne | $\mathrm{m}$ |
| $\mathbf{1}$ | Wskaźnik spełnienia warunku | $1$ |
| $s$ | Pionowy odstęp kolejnych osi | $\mathrm{m}$ |
| $a_z$ | Okres czterech warstw | $\mathrm{m}$ |
| $p$ | Przenikanie obrysów zewnętrznych | $\mathrm{m}$ |
| $r$ | Półoś pozioma i głębokość zakończenia | $\mathrm{m}$ |
| $h$ | Półoś pionowa | $\mathrm{m}$ |
| $L$ | Długość wraz z zakończeniami | $\mathrm{m}$ |
| $w$ | Szerokość części wspólnej | $\mathrm{m}$ |
| $S$ | Pole części wspólnej | $\mathrm{m^2}$ |
| $t$ | Grubość powłoki | $\mathrm{m}$ |
| $\theta$ | Kąt parametryczny południka od $-\pi/2$ do $\pi/2$ | $\mathrm{rad}$ |
| $\mathbf{q}$ | Promień poziomy i wysokość południka zewnętrznego | $\mathrm{m}$ |
| $\mathbf{v}$ | Nienormalizowana normalna | $\mathrm{m^{-1}}$ |
| $\mathbf{q}_t$ | Promień poziomy i wysokość południka wewnętrznego | $\mathrm{m}$ |
| $j$ | Tożsamość pręta w obrębie obiektu | $1$ |
| $B_j$ | Objętość pręta zewnętrznego jako zbiór punktów | $\mathrm{m^3}$ |
| $C_j$ | Objętość rdzenia jako zbiór punktów | $\mathrm{m^3}$ |
| $\Omega$ | Domena powłoki jako zbiór punktów | $\mathrm{m^3}$ |
| $m_z$ | Zespolona składowa dynamiczna magnetyzacji znormalizowanej do nasycenia | $1$ |
| $D$ | Obszar całkowania w niklu | $\mathrm{m^3}$ |
| $I_D$ | Sygnał rezonansowy bez normalizacji do maksimum | $\mathrm{m^6}$ |
| $x$ | Współrzędna wzdłuż dolnych prętów | $\mathrm{m}$ |
| $\lambda$ | Długość fali spirali testowej | $\mathrm{m}$ |
| $\mathbf m$ | Zredukowana magnetyzacja początkowa | $1$ |
| $\mathbf m_h$ | Interpolant liniowy magnetyzacji na siatce | $1$ |
| $A$ | Stała wymiany | $\mathrm{J/m}$ |
| $M_s$ | Magnetyzacja nasycenia | $\mathrm{A/m}$ |
| $V$ | Objętość magnetyczna kuponu | $\mathrm{m^3}$ |
| $W$ | Część magnetyczna w oknie centralnym | $\mathrm{m^3}$ |
| $E_h$ | Energia wymiany na siatce | $\mathrm{J}$ |
| $\boldsymbol\mu_h$ | Moment magnetyczny kuponu | $\mathrm{A\,m^2}$ |
| $\overline{\mathbf m}_W$ | Średnia zredukowana magnetyzacja w oknie | $1$ |

(assumptions-and-validity)=
## 4. Ograniczenia modelu

Graniczne odsunięcie wynika z najmniejszego promienia krzywizny elipsy.
Dla półosi 125 i 350 nm wynosi około 44,64 nm. Dla 30 nm profil pozostaje
regularny. Końce prętów są skończone. Zakładamy skrzyżowania na prostych
częściach, bez zachodzenia równoległych prętów w tej samej warstwie.
Styczność punktowa daje osobliwą domenę. Pokazujemy jej stan i odmawiamy
zbudowania zgodnej objętości w tym położeniu. Użytkownik może zmienić
odstęp i ponownie zweryfikować połączenie. Nie sklejamy wierzchołków
przez arbitralną tolerancję.

(python-api)=
## 5. Parametry i kontrola geometrii

Poniższy skrypt buduje intencję FEM i kontroluje strukturę danych bez uruchamiania Solve.
Parametry magnetyczne dotyczą testowego modelu pełnych prętów. Ostatnia komórka
przygotowuje osobną geometrię powłoki.

```python
# %% Profil testowy, bez uruchamiania solvera
import fullmag as fm

fm.reset()
study = fm.study("woodpile-geometry")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(mode="manual", size=(600e-9, 600e-9, 200e-9))
model = fm.Woodpile(name="crossings")
body = study.geometry(model, name="sample")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.02
body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
body.mesh(maximum_element_size=5e-9)

# %% Oddziaływanie i kontrola geometrii przed budową
study.exchange()
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
entry = study.to_ir(include_geometry_assets=False)["geometry"]["entries"][0]
assert entry["kind"] == "woodpile"
assert len(model.spec.crossings()) == 9
assert abs(model.spec.crossings()[4].area / 1e-18 - 684.0) < 1e-8

# %% Wybrany wycinek powłoki, nie reprodukcja danych autorów
shell = fm.Woodpile(layers=8, rods_per_layer=3, length=4.31e-6,
                    radius=125e-9, half_height=350e-9, pitch=1e-6,
                    axis_spacing=2**0.5 * 1e-6 / 4, stagger=0.5e-6,
                    shell_thickness=30e-9)
assert len(shell.spec.crossings()) == 63
```

### Zmiana przenikania przy zachowanym przekroju

`fm.WoodpileSpec` to typ zwracany przez `model.spec`. Metoda
`penetration_series(depths_m, *, size_fields=())` przyjmuje niepustą sekwencję
skończonych głębokości w metrach oraz opcjonalną listę deskryptorów
`size_fields` jednego obiektu. Poniższe obliczenie działa przed budową FEM.

```python
# %% Przekroje obrysów zewnętrznych ze stałymi półosiami
import fullmag as fm

spec = fm.WoodpileSpec()
rows = spec.penetration_series([-1e-9, 0.0, 1e-9, 2e-9])
assert [row["overlaps"] for row in rows] == [0, 0, 9, 9]
assert [row["valid"] for row in rows] == [True, False, True, True]
assert abs(rows[-1]["area_m2"] / 1e-18 - 684.0) < 1e-8
model = fm.Woodpile(**{**spec.to_dict(), "axis_spacing": rows[-1]["axis_spacing_m"]})
```

Każdy wiersz zachowuje kolejność wejścia i podaje `penetration_m`,
`axis_spacing_m`, `state`, `crossings`, `overlaps`, `width_m`, `area_m2`,
`valid` i `reason`. Liczba nominalnych skrzyżowań wynosi $(N-1)M^2$.
Pole jednego skrzyżowania wynika z równania {eq}`eq-woodpile-crossing`.
Dla szczeliny pozostają te same pary prętów, lecz liczba przenikań spada do
zera. Styczność pozostaje widoczna jako wiersz z `valid=False`. Flaga ocenia
dopuszczalność geometrii do budowy. Dla jednowarstwowego układu seria nie ma
zastosowania. Nieprawidłowe dane, w tym niedodatnia odległość osi, powodują
`ValueError`.

Dla powłoki zapisujemy również `inner_state`. Wnętrza są rozdzielone,
styczne albo połączone w zależności od położenia rozstawu osi względem
podwojonej różnicy półwysokości i grubości powłoki. Dla półwysokości
350 nm i ścianki 30 nm granica wynosi 640 nm, chociaż zewnętrzne
powierzchnie pozostają połączone aż do 700 nm. Zmiana któregokolwiek
stanu wymaga ponownego przypisania reguły. Dla pełnych prętów pole
wewnętrznego styku w selektorze pozostaje nieobecne.

Dla włączonych reguł `crossing` i `layers` słownik `rule_hits` podaje liczbę
trafień po wyłączeniach dla każdego identyfikatora osobno. Nakładające się
reguły mogą obejmować tę samą parę. Lista `rebind_rule_ids` wskazuje reguły
o innym stanie styku, a `missing_rule_ids` wskazuje utracone identyfikatory
lub warstwy. W obu przypadkach liczba rozwiązanych trafień reguły wynosi
zero. Seria zachowuje oryginalną geometrię, reguły i wyjątki. Nie wykonuje
operacji OCC ani symulacji. Wybór wiersza w Inspectorze zmienia rozstaw osi
w szkicu, a wraz z nim okres pionowy. W `ProblemIR` po zatwierdzeniu zmienia
się `geometry.entries[].axis_spacing`. Zbieżność siatki bada się oddzielnie
dla każdej ustalonej geometrii.

(problem-ir)=
## 6. Przekazanie do generatora

`fm.Woodpile` zapisuje parametry w `geometry.entries[]` z `kind="woodpile"`.
Po rejestracji nazwa geometrii jest normalizowana przez `study.geometry`.
Przykład powyżej wygenerował poniższy wpis.

```json
{"name":"sample_geom","kind":"woodpile","layers":2,"rods_per_layer":3,"length":3e-7,"radius":3e-8,"half_height":1e-8,"pitch":9e-8,"axis_spacing":1.8e-8,"shell_thickness":0.0,"stagger":0.0,"mode":"union"}
```

Poniższe parametry są danymi geometrycznymi. Długości są skończone w SI,
indeksy i liczności są całkowite. Pominięte pola otrzymują domyślne
wartości modelu kontrolnego. Obowiązuje limit 2500 prętów zgodny z `MAX_ARRAY_INSTANCES_FEM_OCC`.
Przy co najmniej trzech warstwach odstęp osi musi przekraczać półwysokość.
Cały kwadrat skrajnego skrzyżowania musi mieścić się na prostym odcinku obu prętów.
Do maksymalnego przesunięcia osi pręta dodajemy połowę szerokości przekroju
w płaszczyźnie środkowej. Suma nie może przekraczać połowy długości pręta
pomniejszonej o promień poziomy. Inaczej zaokrąglone końce odcinają narożniki,
a wzór na pole kwadratu i wybór jego obrzeża tracą ważność.
Naruszenie dziedziny zgłasza `ValueError`.

| Pole | Typ | Domyślnie | SI | Walidacja | Znaczenie | Zakres | Pole geometrii |
|---|---|---|---|---|---|---|---|
| `fm.Woodpile.layers` | int | 2 | $1$ | dodatnia | liczba warstw | FEM CPU/GPU | `geometry.entries[].layers` |
| `fm.Woodpile.rods_per_layer` | int | 3 | $1$ | dodatnia | liczba prętów | FEM CPU/GPU | `geometry.entries[].rods_per_layer` |
| `fm.Woodpile.length` | float | 3e-7 | $\mathrm{m}$ | powyżej podwójnego promienia | długość | FEM CPU/GPU | `geometry.entries[].length` |
| `fm.Woodpile.radius` | float | 3e-8 | $\mathrm{m}$ | dodatnia | półoś pozioma | FEM CPU/GPU | `geometry.entries[].radius` |
| `fm.Woodpile.half_height` | float | 1e-8 | $\mathrm{m}$ | dodatnia | półoś pionowa | FEM CPU/GPU | `geometry.entries[].half_height` |
| `fm.Woodpile.pitch` | float | 9e-8 | $\mathrm{m}$ | dodatnia, odstęp w warstwie | okres poziomy | FEM CPU/GPU | `geometry.entries[].pitch` |
| `fm.Woodpile.axis_spacing` | float | 1.8e-8 | $\mathrm{m}$ | dodatnia | odległość osi | FEM CPU/GPU | `geometry.entries[].axis_spacing` |
| `fm.Woodpile.shell_thickness` | float | 0.0 | $\mathrm{m}$ | zero lub regularne odsunięcie | grubość Ni | FEM CPU/GPU | `geometry.entries[].shell_thickness` |
| `fm.Woodpile.stagger` | float | 0.0 | $\mathrm{m}$ | skończona | przesunięcie | FEM CPU/GPU | `geometry.entries[].stagger` |
| `fm.Woodpile.mode` | str | union | $1$ | union, separate, partition | własność | FEM CPU/GPU | `geometry.entries[].mode` |
| `fm.Woodpile.name` | str | woodpile | $1$ | niepusta | nazwa geometrii | FEM CPU/GPU | `geometry.entries[].name` |

(round-trip-and-failure-semantics)=
## 7. Zachowanie po odczycie

Intencja (requested intent) obejmuje wszystkie parametry i tryb.
`union` scala bryły, `separate` wymaga dodatniej szczeliny, `partition` dzieli
objętość wzdłuż powierzchni operandów. Fragment wspólny przypisuje do
pierwszego pręta w kolejności warstwy i indeksu. Zachowuje zgodność ścian
w OCC. Nie przypisuje dodatkowego materiału ani sprzężenia.
Realizacja (resolved execution) odtwarza położenia z indeksów. Do trwałej
tożsamości pary należą ID obiektu i dwa identyfikatory prętów.
Błędy danych (validation errors) przerywają konstrukcję. Kombinacje
nieobsługiwane (unsupported combinations) obejmują wymuszone rozdzielenie
zachodzących brył bez polityki podziału. Po zmianie geometrii należy
unieważnić siatkę i powtórzyć identyfikację celów. Zmiana widoczności nie
wpływa na domenę. Eksport i ponowny import publicznej sceny wymagają
oddzielnego testu ścieżki integracyjnej.

(discrete-realization)=
## 8. Realizacja dyskretna

| Solver | Urządzenie | Zakres |
|---|---|---|
| FEM | CPU | Przygotowanie domeny OCC i wspólnej siatki. Wykonanie solvera wymaga osobnego dowodu. |
| FEM | GPU | Te same wejścia geometryczne. Wykonanie na GPU i zgodność wyników wymagają oddzielnej kwalifikacji. |
| FDM | CPU | Ten generator zgodnych domen nie konstruuje siatki FDM. |
| FDM | GPU | Ten generator zgodnych domen nie wprowadza lokalnego AMR ani wyboru urządzenia. |

OCC operuje w skali przekazanej przez generator domeny. Zewnętrzny południk
jest łukiem elipsy. Wewnętrzny południk interpolujemy z 65 próbek odsunięcia
po normalnej w równych odstępach kąta $\theta$, niezależnie od docelowej
długości krawędzi. Na dodatnim południku końcowe pochodne promienia
po kącie wynoszą odpowiednio $r-t b/r$ i $-(r-t b/r)$, gdzie $r$ i $b$ są
poziomą i pionową półosią, a $t$ grubością ścianki. Pochodne wysokości są
zerowe. Przekazujemy do OCC bieguny i węzły kubicznej krzywej B-sklejanej.
Sprawdzamy monotoniczność wysokości oraz obu ćwiartek promienia na
krzywych utworzonych w OCC. Dwa płaty boczne
powstają z wyciągnięcia łuków, a zakończenia z obrotu południka o pół obrotu.
Zszywamy cztery powierzchnie w zamknięty brzeg jednej bryły przed operacjami
na prętach. Weryfikacja obejmuje oddzielnie profil i dyskretyzację.
Wspólna domena z parametrycznym woodpile wymaga OCC. Po błędzie CAD
lub triangulacji zatrzymujemy budowę z pierwotną przyczyną. Rekonstrukcja
z STL mogłaby zmienić obie granice powłoki i liczbę wnęk.
Siatka podglądu nie kwalifikuje objętości w solverze. Backend `auto` dla woodpile wymaga FEM. Jawnie wybrane FDM i hybrid są
odrzucane. Geometria nie zmienia operatorów MFEM, wyboru urządzenia
ani zasad odmowy dla wymuszonego GPU.

### Przekrój i sonda przez ściankę z geometrią drugiego rzędu

Podstawą pomiaru jest [mapa czworościanu z noty 0100](0100-mesh-and-region-discretization.md)
ograniczona do rzeczywistych ścian komórki. Ta sama geometria obejmuje
materiał i powietrze. Rząd interpolacji magnetyzacji nie określa rzędu
geometrii. Pomiar korzysta z istniejących danych `quadratic_geometry`
i nie zmienia siatki, wyboru urządzenia ani operatora. Dotyczy wyników
FEM z obu urządzeń po odczycie na CPU. Dla FDM ten pomiar nie ma zastosowania.

Na krawędzi przejście od bazy Lagrange'a do bazy Bernsteina polega
na podwojeniu współrzędnych próbki środkowej i odjęciu średniej
współrzędnych naroży. Wynika to z wartości trzech funkcji bazowych
Bernsteina w połowie parametru, równych kolejno 1/4, 1/2 i 1/4.
Każdy punkt ściany jest kombinacją wypukłą trzech naroży i trzech
tak otrzymanych punktów kontrolnych. Odrzucanie na podstawie samych
naroży lub sześciu próbek Lagrange'a może wyciąć wybrzuszenie.

Przekrój poglądowy dzieli każdy bok odniesienia na osiem odcinków.
Na połowiącym podziale odchylenie środka od cięciwy spada czterokrotnie,
ponieważ pozostaje człon kwadratowy mapy. Po trzech podziałach wynosi
1/64 początkowej odchyłki w tym kierunku. Nie jest to ograniczenie błędu
położenia przecięcia przy styczności. Rysujemy ślady ścian rodzica,
bez siatki pomocniczej w jego wnętrzu. Współliniowe odcinki powstałe
przy styczności nie mają pola. Dla tej kontroli porównujemy wyznacznik
dwóch wektorów w płaszczyźnie cięcia z $10^{-14}$ kwadratu najdłuższej
odległości od wybranego końca śladu. Bardzo płytkie przecięcie może
być niewidoczne.

Sonda ilościowa używa oddzielnego podziału ścian w rzucie wzdłuż
prostej, z kontrolą obwiedni Bernsteina. Stosujemy 18 poziomów podziału i limit
4096 pasujących fragmentów na ścianę. Przekroczenie limitu przerywa pomiar.
Rozróżniamy przecięcia odległe o więcej niż 1e-10 długości sondy.
Przy styczności wynik może być niejednoznaczny lub pomijać płytki kontakt.
Pomijamy fragmenty poza końcami sondy. Położenie przecięcia poprawiamy
metodą Newtona na kwadratowej ścianie w lokalnych współrzędnych podziału.
Jeśli obwiednia obejmuje oba końce sondy, sprawdzamy wnętrze w środku
najdłuższego przedziału pomiędzy kolejnymi przecięciami lub końcami.
W tym celu liczymy parzystość przejść na dodatkowym promieniu poprzecznym.
Po uporządkowaniu wejść i wyjść łączymy sąsiadujące fragmenty o wspólnym markerze. W każdym fragmencie
liczymy różne komórki macierzyste. Ten sam czworościan może wystąpić
w dwóch rozłącznych fragmentach. Niepełny rejestr geometrii albo
niejednoznaczny przebieg wzdłuż wspólnej ściany wymaga diagnostyki.
Liczba przeciętych komórek zależy od położenia i kierunku sondy.
Nie odpowiada wprost liczbie regularnych warstw.

(implementation-mapping)=
## 9. Ścieżka realizacji

`WoodpileSpec` generuje listę instancji i przekroje. `add_woodpile_to_occ`
przekazuje objętości do wspólnej fragmentacji z Airboxem. Wnętrza
powłoki wymagają markerów ośrodka niemagnetycznego. Weryfikacja integracji wymaga zapisania wymiarów,
trybu, identyfikatorów, wersji generatora, zrealizowanej topologii i skrótu
siatki w dowodzie budowy. Samo odtworzenie parametrów nie potwierdza
ani siatki użytej w Compute, ani statusu kwalifikacji.

W trybach `partition` i `separate` objętości potomne po przecięciu z Airboxem
dziedziczą właściciela z mapy operandów OCC. Każdy zachowany fragment ma
dokładnie jednego właściciela. Wspólny marker materiału zapewnia tę samą
fizykę na prętach jednego obiektu. Pochodzenie każdego elementu w raporcie
Build i Compute określają wpisy `selector_resolution` rodzaju `woodpile_fragment`.
Para `owner_object_id`, `rod_id` wskazuje pręt. Zakres od `global_ordinal_start`
włącznie do `global_ordinal_start + cell_count` wyłącznie wiąże go z komórkami
również po zmianie kolejności przez planer. Numer `volume_tag` obowiązuje
tylko w danej realizacji OCC. Niejednoznaczna mapa, utrata pręta i pusta
objętość przerywają budowę. Niedozwolone są zastąpienie takiej siatki unią STL
oraz użycie ścieżek CSG lub zamrożonej siatki bez zachowania mapy prętów.

(validation)=
## 10. Kryteria sprawdzenia

- Dla promienia 30 nm, półwysokości 10 nm i przenikania 2 nm pole
  przekroju wynosi 684 nm². Tolerancja arytmetyczna wynosi $10^{-8}$ nm².
  Sprawdzić również szczelinę, styczność i macierz 16 × 16.
- Dla odsunięcia 30 nm sprawdzić długość i prostopadłość wektora względem
  stycznej w próbkach południka z tolerancją względną $10^{-12}$.
  Środek każdego skrzyżowania połączonych rdzeni musi pozostać pusty.
- Dla pojedynczego pełnego pręta porównać objętość z sumą objętości
  walca eliptycznego i elipsoidy. Dla CAD przyjąć względnie $10^{-4}$.
  Dla siatki podglądu przyjąć 2% ze względu na aproksymację cięciwami.
- Przed kwalifikacją sprawdzić w siatce solvera poprawną orientację,
  składowe spójne, zachowanie wnęk, markery, grubość, zbieżność geometrii
  i obserwabli na trzech rozdzielczościach. Kontrola parametrów ani
  poprawna objętość CAD nie zastępują tych pomiarów.

[Procedura pomiarowa](../../tests/fem_woodpile_validation/README.md) rozróżnia
kontrolę źródła R0, wycinek R1, stos R2 i odpowiedź R3. Przyjmujemy dla
R0 wstępne odchylenie obwiedni do 2% i odchylenie osi zakończeń do 5%
odstępu warstw. Progi służą do wykrycia błędu skali i orientacji. W R1–R2
na odsłoniętej ściance wymagamy grubości 30 ± 3 nm. W pierwszej próbie R1
trójkąty nakładały się przy biegunie. Zwiększenie liczby odcinków na
pełen obrót do 20 nie rozwiązało problemu podczas próby diagnostycznej.
Skorygowaliśmy interpolację krzywej. Pomiar powtórzono z pierwotnymi
ustawieniami i tolerancjami. Wyniki węzłów i pomiary
wklęsłości zapisujemy niezależnie od grubości swobodnych ścianek.
Dla każdego skrzyżowania powłoki z połączonymi wnętrzami wyznaczamy
promień wewnętrzny w połowie odległości osi przez odwrócenie monotonicznej
wysokości południka odsuniętego po normalnej. Na czterech przekątnych
porównujemy obie granice pasma Ni z tym promieniem i promieniem zewnętrznym.
Dopuszczamy błąd każdej współrzędnej do lokalnego celu siatki.
Na odsłoniętych ściankach i zakończeniach kontrolujemy również położenie obu
granic wzdłuż normalnej z tolerancją 3 nm. Brak próbki rdzenia, obrzeża,
strefy przejścia, zakończenia, brak pomiaru trafienia lub niekompletne
pokrycie reguły uniemożliwia zaliczenie próby.

Po dwóch przekroczeniach limitu 4096 MiB dla celu 0,5 nm i promienia
20 nm wydzielamy serię Compact. Promień 10 nm odpowiada pionowej półosi pręta
i ogranicza objętość najdrobniejszej siatki. Obejmuje środek połączenia.
Przy wciśnięciu 2 nm narożnik przekroju jest oddalony od środka o około
18,5 nm, a przy 4 nm o 25,5 nm. Zbieżność w środku nie dowodzi więc
zbieżności na całym obrzeżu. Nadal mierzymy błąd na obu przekątnych. W seriach
Compact i F przejście ma szerokość 10 nm. Okno pomiaru pola zachowuje
promień 20 nm. Porównujemy poziomy wewnątrz serii przy stałym wciśnięciu.

Dla nowych pomiarów w `tests/fem_woodpile_validation/qualify.py` funkcja
`analyze` rozdziela rdzeń i przejście według odległości centroidu Tet4 od
środka skrzyżowania. W Compact i F rdzeń sięga 10 nm włącznie, przejście
obejmuje odległości powyżej 10 do 20 nm włącznie, także w tle F. W podstawowym
kuponie A–E rdzeń sięga 12 nm, a przejście obejmuje odległości powyżej 20
do 30 nm. Sonda 12 nm z wcześniejszych pomiarów Compact i F pozostaje
osobną statystyką. Historyczne pasy tła F sięgały od 20 do 30 nm.
Zapisane mediany nie pozwalają odtworzyć wyników dla nowych okien.

Funkcja `compare` sprawdza lokalność B względem A przy każdym wciśnięciu.
W nowych próbach D porównujemy D9 względem D8, więc dodaną regułą jest
narożnik 0/0. Przyjmujemy te same progi jak dla dodania środkowej reguły
w B. W obu przypadkach zmienia się jeden cel 2 nm przy tle 5 nm.
Wymagamy spadku mediany w jego rdzeniu o co najmniej 20% oraz zmiany
median pozostałych ośmiu rdzeni najwyżej o 15%. Percentyl 95 i oba
wskaźniki przejścia są diagnostyczne. Brak próbki w którymkolwiek
porównywanym oknie uniemożliwia zaliczenie pary.

W pierwszym F przy 4 nm okno równe promieniowi pola wraz z przejściem
(20 nm) nie obejmowało powietrza przy narożniku. Przed powtórzeniem F
ustalamy stałe okno przeglądu 30 nm dla pełnych prętów na wszystkich
poziomach, także dla A. Dzięki temu jest większe od odległości do
narożnika przy największym wciśnięciu i mniejsze od połowy okresu.
Pierścień przejścia mierzymy tylko od promienia pola do końca przejścia.
W F0.5 i F1 dla celu 0,5 nm po przekroczeniu pamięci przez Delaunaya
wybieramy najpierw HXT i odnotowujemy algorytm faktycznie zastosowany.
Wyniki przy różnych algorytmach służą ocenie rozdzielczości geometrycznej,
bez wnioskowania o rzędzie zbieżności metody.

Przy aktywnej regule lokalnej i bez jawnego optymalizatora sprawdzamy
objętości liniowych Tet4 przed ekstrakcją siatki OCC. Dla Delaunaya i HXT
dodatni wyznacznik nie większy niż $10^{-30}\,\mathrm{m}^3$ uruchamia
jedną próbę optymalizacji czworościanów Gmsh (trzy iteracje).
Wyznacznik jest sześciokrotnością objętości. Współrzędne robocze
przeliczamy z uwzględnieniem trzeciej potęgi skali. Próg zabezpiecza
również obliczanie gradientów P1 w odpowiedzi częstotliwościowej.
Odrzucamy wynik niespełniający dotychczasowych kontroli. Po niepowodzeniu
obu algorytmów z regułą lokalną zgłaszamy błąd z danymi elementu.
Automatyczne przejście do Frontal w tej sytuacji grozi wyczerpaniem pamięci.
Wybór Frontal przez użytkownika pozostaje dostępny.

W D256 i D289 badamy kompletność przypisania reguł i pomiarów.
Przed próbą ustalamy tło 8 nm, cel 3 nm, promień 12 nm i przejście 10 nm,
aby zmieścić wszystkie węzły w pamięci. Mierzymy każde skrzyżowanie.
Dla tych dwóch prób oraz całego stosu R2
żądamy HXT (Gmsh 10) w celu ograniczenia kosztu generacji dużej siatki.
O zastosowanym algorytmie decyduje raport generatora. Zachowujemy budżet,
tolerancje oraz przypadki bez pełnego pomiaru jako niezaliczone.

W C przyjmujemy wstępnie 13 pJ/m, 800 kA/m i długość fali 300 nm.
Na trzech siatkach B, C1 i C0.5 zmieniamy tylko cel środkowego węzła.
Energia solvera ma zgadzać się z niezależnym całkowaniem P1 w granicach
$10^{-24}$ J i $10^{-5}$ względnie. Dla pary C1 i C0.5 przyjmujemy
2% wartości dokładniejszej siatki plus próg bezwzględny $10^{-22}$ J dla
energii, $10^{-19}$ A m² dla momentu oraz $10^{-3}$ dla średniej
zredukowanej magnetyzacji w oknie i momentu podzielonego przez $M_s V$.
Dla wektorów mierzymy normę euklidesową różnicy.
Progi wykrywają niestabilność pomiaru przy dalszym zagęszczaniu. Zgodność
nie dowodzi zbieżności rozwiązania równowagowego ani wystarczającej
rozdzielczości poza oknem. Wyniki CPU i GPU kwalifikujemy oddzielnie.

W E porównujemy lokalne 2 nm z B z globalnymi 2 nm w materiale przy tym
samym Airboxie. Dla tej samej spirali i tego samego urządzenia sprawdzamy
różnice tych samych czterech obserwabli z progami jak w C. Wartością
odniesienia jest E. Osobno raportujemy ilorazy B/E liczby węzłów, czasu
całej próby i szczytu RSS. Dwie różne siatki i pomiar na obu są niezbędne,
aby ocenić porównywalność. Przekroczenie budżetu E pozostawia porównanie
bez wyniku. Nie zmienia oceny zbieżności trzech poziomów lokalnych.

W R3 przyjmujemy dla niklu 400 kA/m i 8 pJ/m, zgodnie z sekcją
*Micromagnetic Simulations*. Liczbę 193,6 GHz/T interpretujemy jako
współczynnik częstości kołowej w rad/(s T). Mnożymy ją przez przenikalność
próżni przy przekazaniu do `study.solver(gamma=...)` w m/(A s). Weryfikacja
konwencji w pliku MPH pozostaje otwarta. Używamy wymiany, pola zewnętrznego
i demagnetyzacji Poissona z warunkiem Robina. Statyka stosuje minimalizację
energii z początkowym stanem zgodnym z polem. Różni się to od relaksacji
LLG z dużym tłumieniem i nie odtwarza historii przemagnesowania. Dla próby
odpowiedzi przyjmujemy tłumienie 0,008, jednorodną indukcję RF 1 mT wzdłuż
Z i częstotliwość 14,26 GHz. Kąt zerowy jest równoległy do najwyższej
warstwy, w tej rekonstrukcji osi Y. Pomiar pojedynczego pola nie potwierdza
widma. Porównanie lokalizacji rezonansów wymaga zbieżnego skanu pola,
zgodnej normalizacji amplitud i potwierdzonego znaczenia danych źródłowych.

Próba techniczna R3 na CPU wykorzystuje skrzyżowanie R1 albo rekonstrukcję
R2 z lokalnym zagęszczeniem w węzłach i na końcach. Wszystkie siatki R2
wymagały ponowienia z użyciem algorytmu Delaunaya. W R3 wybieramy zatem
bezpośrednio algorytm 1 stosowany w gotowej siatce. Zachowujemy wymiary,
pola, progi i budżety R2. Przed rozwiązaniem
wymagamy testów geometrii oraz grubości z R1 i R2 na użytej siatce.
Dla statyki wymagamy potwierdzonego maksimum normy iloczynu wektorowego
zredukowanej magnetyzacji i pola efektywnego do 0,003 A/m w najwyżej
500 przyjętych krokach. Wymagamy zakończenia przez moment siły oraz
zgodnego pomiaru w ostatnim kroku. Po przeliczeniu z T na A/m obie wartości
muszą spełniać próg i różnić się o najwyżej $10^{-7}$ A/m, tak jak w
[kontroli porównawczej P1 i P2](../validation/2026-12-21-woodpile-native-comparison.md).
Niespełnienie kryterium blokuje obliczenia RF. Sprawdzamy także zgodność certyfikatu ponownego
wyznaczenia pól z końcowym stanem i topologią. Ten certyfikat sam w sobie
nie dowodzi zbieżności.

Pojedynczy punkt kontrolny odpowiedzi przy 0,79 T i 45° wymaga pozostałości
względnej najwyżej $10^{-4}$, potwierdzenia dynamicznej demagnetyzacji
i kartezjańskiego pola zespolonego w kolejności węzłów magnetycznych.
Próg służy wykrywaniu niedokładnego rozwiązania liniowego. Dla źródła
o zerowej normie nie wyznaczamy odpowiedzi. Każda próba ma wspólny
limit 600 s i 4096 MiB RSS, z możliwością zmniejszenia do dostępnych zasobów
grupy. Nieudana próba nie zasila porównań z publikacją. Oddzielna ścieżka
GPU z dynamiczną demagnetyzacją korzysta z rozwiązania hybrydowego
i pozostaje poza zakresem tej kwalifikacji CPU.

Kolejne próby RF wyznaczają najwyżej 512 iteracji z restartem co 128
i żądają tolerancji względnej $10^{-5}$. Rozdzielenie rozmiaru bazy
GMRES od limitu iteracji ogranicza zużycie pamięci. Oprócz progu porównania
$10^{-4}$ sprawdzamy, czy residuum mieści się w tolerancji solvera.
Dlatego w bieżącym R3 obowiązuje ostrzejsza granica $10^{-5}$ lub niższa
przy mniejszej tolerancji. Wymagamy zgodnego residuum w manifeście i punkcie
oraz pola stycznego do magnetyzacji. Dla każdej rzeczywistej i urojonej
części sprawdzamy prostopadłość z tolerancją względną $10^{-8}$ względem
maksymalnej normy odpowiedzi węzłowej. Pozwala to odrzucić np. pomieszanie
składowych lub niezgodną kolejność wektorów.

Te kontrole potwierdzają tylko wynik techniczny. W [badaniu powłoki
z 28 prętów](../validation/2026-12-19-woodpile-mesh-qualification.md)
stwierdzono niezgodność odpowiedzi produkcyjnej FEM CPU z
[pełnym równaniem liniowym](0700-frequency-domain-linearized-llg.md).
Dlatego pomiar RF ma jawny status `physical_validation="NOT VERIFIED"`.
Przed interpretacją potrzebne jest niezależne podstawienie do równania
dla tego samego pola, materiału i siatki, wraz z polem statycznym,
odpowiedzią wymiany i odpowiedzią magnetostatyczną.

(limitations)=
## 11. Granice dowodów

W rekonstrukcji R1–R3 przyjęliśmy pełny przekrój zewnętrzny 250 × 700 nm,
grubość po normalnej 30 nm i stały odstęp osi równy jednej czwartej okresu.
Odczyt [oryginałów z Zenodo](https://zenodo.org/records/18552513) z 19 grudnia
2026 ujawnił istotne różnice. W MPH 14 GHz półosie 125 i 350 nm dotyczą
**wnęki**. Na zewnątrz półosie wynoszą 155 i 380 nm. Dodawanie 30 nm do
obu półosi elipsy nie jest tożsame z odsunięciem po normalnej na całym
obwodzie. Kolejne podwarstwy od dołu mają 4, 4, 3, 3, 4, 4, 3 i 3 pręty,
na przemian wzdłuż Y oraz X. Odstępy osi wynoszą naprzemiennie 350 nm
i około 357,11 nm.

STL i archiwalna siatka MPH dają zgodny schemat warstw i wspólną wnękę
na badanym skrzyżowaniu. Długość zewnętrzna w STL przy założeniu nm
wynosi 4110 nm, w MPH wynosi 4310 nm. Różnica przekracza próg R0.
[Raport z trzech przekrojów](../validation/2026-12-19-woodpile-mesh-qualification.md)
oddziela pomiary plików źródłowych od wyników dla parametrycznych
próbek. Nie potwierdzono odtworzenia widma publikacji.

(scientific-bibliography)=
## 12. Literatura

- H. Guo i in., [Coherent Spin Waves in Curved Ferromagnetic Nanocaps of
  a 3D-Printed Magnonic Crystal](https://doi.org/10.1002/smll.202508983),
  *Small* 22, e08983 (2026), [ryc. 1d i metody](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/).
- M. Gołębiewski, M. Krawczyk, [Dane badawcze, wersja 1](https://zenodo.org/records/18552513).
- [Gmsh, interfejs OpenCASCADE](https://gmsh.info/doc/texinfo/gmsh.html#Namespace-gmsh_002fmodel_002focc).

(source-code-index)=
## 13. Indeks kodu i dowodów

| Ścieżka | Symbol | Odpowiedzialność |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/geometry.py` | `class Woodpile` | publiczna klasa i zapis do IR |
| `packages/fullmag-py/tests/test_woodpile_geometry.py` | `class WoodpileApiTests` | odczyt, eksport i odmowa FDM |
| `packages/fullmag-py/src/fullmag/meshing/_woodpile.py` | `class WoodpileSpec` | położenia, identyfikatory i przekroje |
| `packages/fullmag-py/src/fullmag/meshing/_woodpile.py` | `penetration_series` | przebieg zmian topologii i powiązań |
| `apps/control-room/src/shared/domain/mesh/woodpileSeries.ts` | `woodpilePenetrationSeries` | liczności i ponowne przypisanie w podglądzie |
| `packages/fullmag-py/src/fullmag/meshing/_woodpile.py` | `normal_profile` | profil i odsunięcie |
| `packages/fullmag-py/src/fullmag/meshing/_woodpile.py` | `add_woodpile_to_occ` | objętości FEM i własność |
| `crates/fullmag-runner/src/frequency_response.rs` | `tetra_p1_geometry` | próg wyznacznika w RF |
| `packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py` | `_conformal_occ_degenerate_retry` | wybór algorytmu po degeneracji |
| `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` | `_repair_local_tet_slivers` | optymalizacja cienkich czworościanów |
| `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` | `_woodpile_fragment_rows` | własność komórek po przecięciu z Airboxem |
| `packages/fullmag-py/src/fullmag/meshing/_woodpile.py` | `woodpile_to_trimesh` | aproksymacja podglądu |
| `packages/fullmag-py/src/fullmag/meshing/_quadratic_section.py` | `curved_section` | przekrój ścian rodzica na mapie kwadratowej |
| `packages/fullmag-py/src/fullmag/meshing/_quadratic_section.py` | `_crossings` | lokalizacja przecięć prostej ze ścianą |
| `packages/fullmag-py/src/fullmag/meshing/_section.py` | `line_probe` | odcinki materiałowe i liczba różnych komórek |
| `packages/fullmag-py/src/fullmag/meshing/_section.py` | `minimum_chord` | najkrótszy pełny odcinek w serii |
| `packages/fullmag-py/tests/test_quadratic_section.py` | `class QuadraticSectionTests` | kontrola na analitycznej granicy dwóch materiałów |
| `packages/fullmag-py/tests/test_woodpile_geometry.py` | `class WoodpileGeometryTests` | regresje położenia i grubości |
| `packages/fullmag-py/tests/test_woodpile_geometry.py` | `class WoodpileOccTests` | pomiary w OCC, wymagają Gmsh |
| `crates/fullmag-ir/src/woodpile.rs` | `validate_parameters` | parametry i wymiary IR |
| `crates/fullmag-ir/src/woodpile.rs` | `validate_topology` | kontakt i odmowy |
| `crates/fullmag-ir/src/woodpile.rs` | `bounds` | obwiednia w IR |
| `crates/fullmag-authoring/src/geometry.rs` | `validate_geometry_node_depth` | walidacja szkicu CAD |
| `crates/fullmag-api/src/router_v2/handlers/simulation/commands.rs` | `scene_geometry_entry` | wpis geometrii Build |
| `crates/fullmag-plan/src/validate.rs` | `resolve_auto_backend` | wybór FEM dla trybu auto |
| `crates/fullmag-ir/tests/woodpile_geometry.rs` | `woodpile_ir_preserves_flat_canonical_parameters_and_validates_contact` | walidacja kontraktu Rust |
| `tests/fem_woodpile_validation/qualify.py` | `analyze` | pomiary na elementach Tet4 i sondach |
| `tests/fem_woodpile_validation/qualify.py` | `compare` | lokalność w zgodnych oknach dla B/A i D9/D8 |
| `tests/fem_woodpile_validation/reference.py` | `audit_stl` | kontrola skali, powłok i położeń zakończeń STL |
| `tests/fem_woodpile_validation/reference.py` | `r3_script` | statyka i odpowiedź liniowa rekonstrukcji |
| `tests/fem_woodpile_validation/reference.py` | `response_signal` | całkowanie koherentne na elementach Tet4 |
| `tests/fem_woodpile_validation/r3.py` | `equilibrium_evidence` | zgodność momentu siły, stanu i certyfikatu po relaksacji |
| `tests/fem_woodpile_validation/r3.py` | `response_evidence` | kontrola punktu RF i odczyt zespolonego pola kartezjańskiego |
| `tests/fem_woodpile_validation/convergence.py` | `integrate_p1` | całkowanie energii i momentu na siatce solvera |
| `tests/fem_woodpile_validation/convergence.py` | `run_native` | wiązanie generacji z planem i pomiar statyczny |
| `examples/fem_woodpile_ni_28.py` | `stack` | układ podwarstw powłoki i wnęki według MPH |
| `tests/fem_woodpile_validation/source_sections.py` | `mph_mesh` | odczyt jednostki i powierzchni z archiwum MPH |
| `tests/fem_woodpile_validation/compare_ni_28.py` | `compare` | porównanie granic parametrycznych z węzłami MPH |
| `tests/fem_woodpile_validation/verify_ni_edges.py` | `intersections` | kontrola krzywych przecięć obu powłok eliptycznych |
| `tests/fem_woodpile_validation/verify_ni_edges.py` | `loops` | porównanie długości odcinków na dziewięciu zamkniętych konturach |
