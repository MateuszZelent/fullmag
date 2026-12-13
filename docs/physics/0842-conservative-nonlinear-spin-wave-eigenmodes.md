# Zachowawcze nieliniowe mody własne fal spinowych

- Status: zaimplementowana referencja Tier 2A
- Właściciel kontraktu: dynamika magnetyzacji
- Podstawa: rozdział 02 §1.3, §3.1–3.3 pakietu nonlinear-spinwave-eigensolver-2026-12-10

(problem-statement)=
## Problem fizyczny

Szukamy niestacjonarnej orbity okresowej $\mathbf m(\tau)$ i jej częstotliwości $\omega$ dla ustalonych materiałów, geometrii oraz warunków przestrzennych. Fazę definiujemy jako $\tau=\omega t$ albo $\tau=\omega t-\mathbf k\cdot\mathbf r$ dla fali biegnącej w ośrodku o odpowiedniej symetrii. Zmiana amplitudy może zmieniać cały profil orbity. W dynamice zamkniętej Tier 2A obowiązują $\alpha=0$, statyczne pole oraz brak momentów niekonserwatywnych.

(governing-equations)=
## Równanie i działanie

```{math}
:label: nonlinear-conservative-orbit
\omega \mathbf m_\tau=-\gamma_0\mathbf m\times\mathbf H_{\rm eff}[\mathbf m],
\qquad |\mathbf m|=1,
\qquad \mathbf m(\tau+2\pi)=\mathbf m(\tau).
```

Dla bieguna $\mathbf m_0$ stałego względem fazy i zorientowanej bazy stycznej $E$ przyjmujemy

```{math}
:label: nonlinear-lambert-map
\mathbf m(\mathbf Q)=\sqrt{1-\|\mathbf Q\|^2/4}\,E\mathbf Q
+ (1-\|\mathbf Q\|^2/2)\mathbf m_0,
\qquad \|\mathbf Q\|<2.
```

W modelu dyskretnym ze spinowymi wagami $s_j$ działanie orbity i warunek własny to

```{math}
:label: nonlinear-orbit-action
\mathcal I[\mathbf Q]=\frac{1}{4\pi}\sum_j s_j
\int_0^{2\pi}(Q_{j1}Q'_{j2}-Q_{j2}Q'_{j1})\,d\tau,
\qquad
\delta(\overline{\mathcal E}-\omega\mathcal I)=0.
```


### Modal-ROM-NL dla zachowawczej orbity

Jeżeli zadano rzeczywistą bazę styczną $\Phi$, odtwarzamy
$\mathbf Q(\tau)=\Phi\mathbf z(\tau)$ przed każdym wywołaniem operatora
pola. Pary rzeczywistej i urojonej części modów liniowych mogą posłużyć
jako baza. Równanie dynamiki wciąż używa pola skończonej konfiguracji
magnetyzacji. Macierz wag $W$ zawiera $s_j/\sum_j s_j$ dla obu
współrzędnych każdego spinu. Baza spełnia warunki

```{math}
:label: nonlinear-modal-rom
\mathbf Q=\Phi\mathbf z,\qquad
\Phi^{\mathsf T}W\Phi=I_r,\qquad
\Phi^{\mathsf T}W\mathbf R=0,\qquad
\det(\Phi^{\mathsf T} W J\Phi)\ne 0.
```

Macierz $J$ w każdej płaszczyźnie stycznej odwzorowuje
$(u_1,u_2)$ na $(u_2,-u_1)$. Warunek na wyznacznik określa
niezdegenerowanie formy symplektycznej na podprzestrzeni. Program
sprawdza najmniejszą wartość osobliwą po ortonormalizacji.
Rzutowanie kowektora równania zachowuje wariacyjne pochodzenie
z {eq}`nonlinear-orbit-action`. Liczba współczynników
przestrzennych na harmoniczną spada do $r$. Pole nadal wymaga
obliczeń na całej dyskretyzacji. Rozwiązanie zredukowane przyjmuje
się wyłącznie po sprawdzeniu pełnego residuum LLG poza siatką korektora.
Wymagany wymiar bazy zależy od działania i wybranej gałęzi.

(symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\mathbf v_j$ | Prędkość magnetyzacji spinu $j$ | $\mathrm{s^{-1}}$ |
| $\mathbf F_j$ | Prawa strona pełnego LLG dla spinu $j$ | $\mathrm{s^{-1}}$ |
| $\eta_{\rm LLG}$ | Większy z ważonego i lokalnego błędu LLG | $1$ |
| $\omega$ | Częstotliwość kątowa | $\mathrm{rad\,s^{-1}}$ |
| $t$ | Czas | $\mathrm{s}$ |
| $\tau$ | Faza | $\mathrm{rad}$ |
| $\mathbf m$ | Magnetyzacja zredukowana | $1$ |
| $\mathbf m_0$ | Biegun mapy | $1$ |
| $E$ | Zorientowana baza styczna | $1$ |
| $\mathbf Q$ | Współrzędne kanoniczne Lamberta | $1$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny dla pola w $\mathrm{A\,m^{-1}}$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mathbf H_{\rm eff}$ | Pole efektywne pełnej konfiguracji magnetyzacji | $\mathrm{A\,m^{-1}}$ |
| $s_j$ | Waga działania spinu $j$ | $\mathrm{J\,s}$ |
| $j$ | Indeks spinu | $1$ |
| $\overline{\mathcal E}$ | Średnia energia orbity | $\mathrm{J}$ |
| $\mathcal I$ | Działanie orbity | $\mathrm{J\,s}$ |
| $\mathcal I_{\rm target}$ | Zadane działanie orbity | $\mathrm{J\,s}$ |
| $\theta$ | Kąt stożka precesji | $\mathrm{rad}$ |
| $\mathbf k$ | Wektor falowy | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf r$ | Położenie | $\mathrm{m}$ |
| $K$ | Rząd obcięcia szeregu Fouriera | $1$ |
| $M_{s,j}$ | Magnetyzacja nasycenia spinu $j$ | $\mathrm{A\,m^{-1}}$ |
| $V_j$ | Objętość przypisana do spinu $j$ | $\mathrm{m^3}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $\Phi$ | Ortonormalizowana rzeczywista baza mapy Lamberta | $1$ |
| $\mathbf z$ | Czasowe współrzędne w bazie modalnej | $1$ |
| $W$ | Diagonala ze znormalizowanych spinowych wag działania | $1$ |
| $I_r$ | Macierz tożsamości w przestrzeni modalnej | $1$ |
| $J$ | Antysymetryczna macierz składowych stycznych | $1$ |
| $\mathbf R$ | Bezwymiarowy kowektor residuum korektora | $1$ |
| $r$ | Liczba rzeczywistych wektorów bazowych | $1$ |
| $u_1$ | Pierwsza składowa dowolnego wektora stycznego | $1$ |
| $u_2$ | Druga składowa dowolnego wektora stycznego | $1$ |

(assumptions-and-validity)=
## Założenia

Waga $s_j$ wynosi $\mu_0 M_{s,j}V_j/\gamma_0$. Działanie w ogólnym przypadku zależy od zamkniętej trajektorii na sferze. Z chwilową utratą magnetyzacji wzdłuż $\mathbf m_0$ można je utożsamić dla precesji kołowej o stałym kącie. Dla bieguna w antypodzie atlas wymaga zmiany mapy i ponownej walidacji. Pierwsza implementacja przyjmuje biegun stały oraz odrzuca wyjście poza mapę.

(discrete-realization)=
## Dyskretyzacja i kontrola zbieżności

Szereg Fouriera obcina współrzędne $\mathbf Q$, a pole efektywne liczone jest po dokładnej rekonstrukcji $\mathbf m$. Na siatce fazowej obliczamy pełny gradient energii przez pochodną mapy i pole efektywne. Rozwiązanie zyskuje określoną amplitudę przez warunek działania i określoną fazę przez warunek ortogonalności do pochodnej orbity startowej. Zmienna pomocnicza w kierunku pochodnej fazowej domyka układ Newtona. Jej mała wartość jest kontrolą pomocniczą. Na ustalonej orbicie startowej residuum zależy afinicznie od częstości. Solver może poprawić tę jedną liczbę metodą najmniejszych kwadratów na pełnej nieliniowej orbicie przed iteracją po współczynnikach Fouriera.

O akceptacji decyduje także względne residuum pełnego LLG na niezależnej, zagęszczonej i przesuniętej siatce fazowej, bez zmiennej pomocniczej. Mała norma rzutu Galerkina i wartość ostatniej zachowanej harmonicznej mogą współwystępować z dużym błędem dynamiki. Metody kwadraturowe z $4K+1$ punktami są dobrym wyborem startowym dla skończonych wielomianów trzeciego stopnia. Dokładna rekonstrukcja sferyczna i wyższe człony energii wymagają kontroli zbieżności kwadratury i liczby harmonicznych osobno.

### Pełne LLG w każdym aktywnym węźle

Na przesuniętej siatce faz oznaczmy przez
$\mathbf v_j=\omega\partial_\tau\mathbf m_j$ prędkość,
a przez $\mathbf F_j=-\gamma_0\mathbf m_j\times\mathbf H_{{\rm eff},j}$
prawą stronę LLG. Norma $\|\cdot\|_w$ jest pierwiastkiem ze średniej
kwadratów po fazach i spinach. Fazy mają jednakowe wagi, a udziały
spinów są proporcjonalne do $s_j$. Wartość `relative_llg_residual`
jest większą z dwóch miar błędu.

```{math}
:label: nonlinear-conservative-certificate
\eta_{\rm LLG}=\max\left\{
\frac{\|\mathbf v-\mathbf F\|_w}{\|\mathbf v\|_w},
\max_{j,\tau}
\frac{\|\mathbf v_j(\tau)-\mathbf F_j(\tau)\|_2}
{\max(\|\mathbf v_j(\tau)\|_2,\|\mathbf F_j(\tau)\|_2,\|\mathbf v\|_w)}
\right\}.
```

W referencji Pythona próg obu miar wyznacza `residual_rtol`, a w etapie
FEM CPU `llg_residual_rtol`. Przy zerowej średniej
kwadratowej prędkości nie ma orbity precesyjnej. W węźle chwilowo
nieruchomym skala całej orbity stabilizuje iloraz lokalny. Ta kontrola
obejmuje wszystkie spiny również przy wyznaczaniu korekty w podprzestrzeni
modalnej.

Test z dwoma spinami o stosunku wag $10^{-24}$ pokazuje, dlaczego same
wagi nie wystarczają. Na stożku o kącie $45^\circ$ pole od energii
proporcjonalnej do $-\operatorname{Re}[(m_x+i m_y)^4]$ obraca się
z częstością $-3\omega$. Jego wkład do równań rzutowanych dla $K=1$
zanika. W przykładzie z anizotropią tylko na słabszym spinie pierwsza
miara wynosi około $8{,}66\cdot10^{-14}$, a druga sięga $0{,}1$.
Kandydat nie spełnia pełnego LLG.

Natywny `correct_conservative_orbit_palc` przyjmuje dwa uprzednio certyfikowane punkty tej samej gałęzi przy ustalonym $k$. Zgodność modelu i siatki wiąże wspólny SHA-256. Dla obu punktów normy residuów projekcji i pełnego LLG muszą być skończone, nieujemne i mieścić się w zadanej tolerancji. Korektor najpierw wyrównuje fazy orbit, a potem zastępuje więz stałego działania hiperpłaszczyzną w metryce ważonej spinami. Współrzędne tej metryki to $(\mathbf Q,\omega/\omega_\mathrm{ref},\mathcal I/\mathcal I_\mathrm{scale})$. Nowy punkt przechodzi niezależne sprawdzenie pełnego LLG, działania i hiperpłaszczyzny na gęstej siatce. Natywny test przeszedł przez ekstremum częstości analitycznej gałęzi makrospinu.

### Małe amplitudy i granica mapy w referencji CPU

Referencja Pythona sprawdza względny błąd działania
$|\mathcal I/\mathcal I_{\rm target}-1|$ także na niezależnej siatce fazowej.
Wartość $\mathcal I_{\rm target}$ oznacza zadane działanie w $\mathrm{J\,s}$.
Próg tej kontroli wynosi `residual_rtol`. Dla precesji kołowej dokładna zależność
$\mathcal I=2s_1\sin^2(\theta/2)$ pozwala wyznaczyć działanie pojedynczego spinu
bez odejmowania niemal równych liczb. Kąt $\theta$ wyrażamy w radianach.
Mały bezwzględny błąd dla wąskiego stożka może odpowiadać dużej względnej
zmianie amplitudy nawet przy dokładnie spełnionym równaniu LLG.

Po kontroli normy z tolerancją $10^{-10}$ przywracamy jednostkową długość
wektorów przed sprawdzeniem antypodu. Na przeciwnej półsferze wyznaczamy
promień mapy z kąta względem osi odniesienia, $\|\mathbf Q\|=2\sin(\theta/2)$,
a kierunek z unormowanego rzutu na płaszczyznę styczną. Pozwala to uniknąć
dzielenia przez małe $1+\cos\theta$ pod pierwiastkiem. Przy małej amplitudzie równania
projekcji i fazy skalujemy przez średnią
kwadratową prędkości fazowej współrzędnych startowych. Dla ustalonej orbity
poprawkę częstości wyznaczamy z rzutu residuum na pochodną po częstości.
Przy wyznaczaniu jakobianu ograniczamy próbne przyrosty Fouriera odległością
od brzegu mapy. Rzeczywiste opuszczenie mapy nadal przerywa obliczenia.
Przypadki kontrolne obejmują zmianę działania przy kącie $10^{-11}\,\mathrm{rad}$
i korektę częstości w pobliżu przeciwnego bieguna.

### Małe amplitudy w natywnym FEM CPU

Korektor natywny stosuje ten sam względny warunek działania
$(\mathcal I-\mathcal I_{\rm target})/\mathcal I_{\rm target}$ oraz skaluje
rzutowane równania precesji i fazy przez
$\min(1,\sqrt{\langle\|\partial_\tau\mathbf Q\|^2\rangle_s})$.
Gdy działanie ziarna i zadana wartość są dodatnie i skończone, korektor
przed SNES próbuje przeskalować wszystkie niezerowe harmoniczne
Fouriera współczynnikiem $\sqrt{\mathcal I_{\rm target}/\mathcal I_{\rm seed}}$,
pozostawiając składową średnią bez zmian. Używa tej poprawki, gdy współczynnik
jest skończony i dodatni, a próbna orbita pozostaje wewnątrz mapy Lamberta.
W pozostałych przypadkach korekcję
rozpoczyna od oryginalnego ziarna. Dla ustalonej orbity dopasowuje częstość
metodą ważonych najmniejszych kwadratów przed decyzją o pominięciu SNES, także
gdy bezwzględne residuum ziarna jest małe. PETSc zatrzymuje SNES względnym
kryterium dla przeskalowanego wektora residuum, bez progu bezwzględnego.
Zwracane `projected_residual` jest maksimum elementowym tego przeskalowanego
wektora. O akceptacji nadal decydują też względne działanie i pełne LLG na
niezależnej, gęstej orbicie.

Python stosuje tę samą normalizację działania, równań i fazy oraz analityczną
kolumnę częstości, lecz nie przeskalowuje wstępnie harmonicznych do działania
docelowego. Zamiast PETSc SNES używa `scipy.optimize.root(method="hybr")`
z lokalnym jakobianem różnicowym, którego kroki ogranicza odległość od brzegu
mapy. Natywny korektor zachowuje PETSc SNES bez jawnej macierzy Jacobiego
(iloczyny Jacobiego z wektorem wyznaczane są różnicami skończonymi) i GMRES bez
preconditionera. Dodatkowa poprawka amplitudy daje słabemu, rozwiązywalnemu
stożkowi lepsze ziarno bez budowania gęstego jakobianu. Test natywny sprawdza
działanie i częstość przy $10^{-11}\,\mathrm{rad}$, w tym czterokrotną zmianę
zadanego działania oraz błędną częstość startową.

Obie ścieżki CPU odrzucają ziarno, którego ważona spinami średniokwadratowa
prędkość fazowa $\mathbf Q$ nie przekracza $10^{-12}$. To próg uwarunkowania
korektora przy prawie stacjonarnym ziarnie, a nie warunek fizyczny wynikający
z LLG. W natywnym FEM kontrola następuje po ewentualnym przeskalowaniu do
działania docelowego. Dla wielu spinów próg jest średnią ważoną, więc nie
ustanawia osobnego minimum amplitudy dla każdego spinu.

Natywny korektor pseudołukowy (PALC) orientuje sieczną po wyrównaniu faz
dwóch zaakceptowanych orbit. Metryka używa ważonych spinowo współczynników
Fouriera, częstości podzielonej przez częstość odniesienia oraz działania
podzielonego przez sumę wag spinowych. Końcowy test rzutuje rzeczywistą zmianę
tych trzech wielkości na jednostkową sieczną. Używa działania odtworzonego
niezależnie na siatce walidacyjnej. Błąd rzutu względem zadanego kroku
dzieli przez mniejszą z wartości jedności i długości kroku. Próg
`residual_rtol` obowiązuje także dla tej wielkości. Dzięki temu zaokrąglenie
predyktora do poprzedniego punktu nie wystarcza do certyfikacji kolejnej orbity.

Wyrównanie faz maksymalizuje korelację harmonicznych obu orbit. Pomijamy
składową stałą, która nie zależy od przesunięcia. Porównując dwa bliskie
przesunięcia, liczymy różnicę korelacji bezpośrednio ze wzorów na sinus
i cosinus sumy kątów. Odejmowanie dwóch wartości maksimum mogłoby wytworzyć
pozorną sieczną nawet dla tej samej orbity. Dwie kopie jednej orbity,
również po obrocie fazy o ćwierć okresu, nie wyznaczają kierunku kontynuacji.
Test z małymi stożkami Larmora sprawdza też, czy korektor rozpoznaje
rzeczywistą zmianę kąta o $5\cdot10^{-13}\,\mathrm{rad}$.

### Film i wielowarstwa 1D wzdłuż grubości

Dla ośrodka niezmiennego translacyjnie w płaszczyźnie każda harmoniczna niesie wektor $h\mathbf k$. Warstwę reprezentują komórki o stałym namagnesowaniu w przedziale grubości. Dla $a=|h\mathbf k|>0$ rozwiązanie magnetostatyki w nieograniczonej przestrzeni używa jądra $G_a(z)=\exp(-a|z|)/(2a)$ i średniej pola po komórce docelowej. Pary komórek są sprzęgane również przez niemagnetyczne odstępy. Dla $h\mathbf k=0$ pole jest pionowe i lokalne, $H_{d,z}=-M_z$.

Wymiana wzdłuż grubości używa strumieni na wspólnych ściankach z harmonicznie uśrednionym $A_{\rm ex}$. W płaszczyźnie działa ciągły symbol $-|h\mathbf k|^2$. Nieciągłość podłoża albo odstęp rozłącza strumień wymiany przy zachowaniu sprzężenia magnetostatycznego. Interfejsowe DMI w konwencji Fullmaga oblicza człony $\nabla_\parallel m_z-(\nabla_\parallel\cdot\mathbf m_\parallel)\hat z$ z gradientem $-ih\mathbf k$ i współczynnikiem $2D_{\rm ind}/(\mu_0 M_s)$. Swobodne powierzchnie filmu mają normalne równoległe do osi interfejsowej, więc na tych powierzchniach wkład DMI do naturalnego warunku brzegowego znika.

`LayeredFilmField` przyjmuje przedziały komórek w $\mathrm m$, $M_s$ i statyczne pole polaryzujące w $\mathrm{A\,m^{-1}}$, $\mathbf k$ w $\mathrm{rad\,m^{-1}}$, $A_{\rm ex}$ w $\mathrm{J\,m^{-1}}$ oraz $D_{\rm ind}$ w $\mathrm{J\,m^{-2}}$. Realizacja obejmuje jednorodne parametry wewnątrz komórki, wymianę, pole Zeemana, demagnetyzację i DMI. Pole zwracane jest w $\mathrm{A\,m^{-1}}$ i może być przekazane do `solve_conservative_orbit`.

Dla składowej normalnej pola własnego komórki o grubości $d$ stosujemy
bezpośrednio czynnik $(1-\exp(-ad))/(ad)$ z granicą równą jeden przy $ad=0$.
Pozwala to zachować dokładność małego pola normalnego przy dużym $ad$.
Składowa podłużna ma czynnik dopełniający, dla którego przy małym $ad$
używamy rozwinięcia w szereg. Odległość od sąsiedniej komórki tłumi
przekazywane pole tym samym jądrem wykładniczym co cała droga przez stos.
Z tego powodu sumujemy wkłady z dołu i z góry w dwóch przebiegach,
uwzględniając oddzielnie grubość komórki i szczelinę. Dla każdej
harmonicznej liczba operacji i pamięć rosną liniowo z liczbą warstw.
Kontrola numeryczna porównuje wynik z bezpośrednim sumowaniem wszystkich
par w niejednorodnym stosie 37 warstw dla obu znaków wektora falowego
oraz parzystej i nieparzystej liczby faz.

### Przekrojowe FEM dla fali biegnącej

W modelu przekrojowym $\tau=\omega t-\mathbf k\cdot\mathbf r$ i $\kappa_h=hk$. Współrzędne siatki przekroju zapisuje się w prawoskrętnym układzie $(\mathbf e_u,\mathbf e_v,\mathbf a)$. Stan magnetyczny i pole zachowują trzy składowe globalne. Wymianę wzdłuż $\mathbf a$ opisuje symbol $-\kappa_h^2$. Magnetostatykę opisuje równanie Helmholtza z masą $\kappa_h^2$ i źródłem $\nabla_\perp\cdot\mathbf M_{\perp,h}-i\kappa_h M_{\parallel,h}$. Dla $h=0$ masa osiowa jest dokładnie zerowa. Przy włączonej demagnetyzacji pierwsza realizacja obejmuje jawnie ucięty obszar powietrza z $\phi=0$ na jego zewnętrznym brzegu. Zbliżenie do domeny otwartej wymaga osobnego sprawdzenia zbieżności względem jej rozmiaru.

Dla parzystej liczby faz $M$ próbki nie rozróżniają harmonicznych
$h=\pm M/2$. Przy rekonstrukcji rzeczywistego pola w tych samych punktach
stosujemy średnią obu operatorów pola dla $\kappa_h$ i $-\kappa_h$.
Wkłady mieszane, nieparzyste względem $\kappa_h$, znoszą się.
Składowa osiowa wytwarzana przez magnetyzację osiową zawiera czynnik
$(i\kappa_h)^2=-\kappa_h^2$ i pozostaje w wyniku. Zerowanie obu pochodnych
przed rozwiązaniem równania dla potencjału usuwałoby ten wkład.
Przesunięcie początku jednorodnej siatki fazowej znosi się między
transformacją i rekonstrukcją. Test porównuje wynik w tych samych węzłach
z dwiema niezależnie złożonymi macierzami P1 dla przeciwnych znaków liczby falowej.

Działanie w przekroju jest działaniem na jednostkę długości $\mathcal I_\perp$ w $\mathrm{J\,s\,m^{-1}}$. Zastępuje ono całkę objętościową w działaniu dyskretnym całką po przekroju. Wartość w $\mathrm{J\,s}$ można odzyskać, podając fizyczną długość odcinka. Brak takiej długości zachowuje działanie na jednostkę długości w danych wejściowych i wyniku.

### Natywne FEM CPU

Etap studium `nonlinear_dispersion` opisuje metodę `hbm_s2` i reżim `conservative_nnm`. Początkowa magnetyzacja sceny określa biegun lokalnej mapy. Parametr `seed_angle_rad` zadaje skończony stożek startowy, a `frequency_seed_rad_s` dodatnią częstość początkową. Ograniczenie amplitudy przy korekcji dotyczy działania `action_target_j_s`. Gdy go brak, działanie pochodzi z rzutu Fouriera zadanego stożka. Parametr kąta jest opisem stanu startowego i może różnić się od kąta znalezionej orbity.

Harmoniczne rozwiązania, kwadratura projekcji i kwadratura niezależnego audytu są kontrolowane osobno. `output_phase_count` określa liczbę zapisanych faz i wynosi przynajmniej $2K+1$. Dla dopuszczonego wariantu FEM CPU $\mathbf k=0$ próbkom fazowym można przypisać czas fizyczny $t=\tau/\omega$ w ramach jednego cyklu. Certyfikat przechowuje $\omega$ w $\mathrm{rad\,s^{-1}}$, $\mathcal I$ w $\mathrm{J\,s}$ i obie normy residuum.

Pierwszy etap FEM korzysta z nodalnej dynamiki P1 w stałej przestrzeni dyskretnej. Nieaktywne węzły airboxa pozostają w obrazie całej siatki na potrzeby Poissona, podczas gdy współrzędne orbity i residuum obejmują tylko węzły magnetyczne. Waga działania używa całki masy ważonej $M_s$ z tej samej siatki. Więz sferyczny wymuszamy w węzłach magnetycznych. Interpolacja P1 między węzłami jest częścią dyskretyzacji przestrzennej.

Każde wywołanie residuum dla próbki fazowej wymaga świeżego rozwiązania pola Poissona dla tej magnetyzacji. Wznowienie iteracji liniowej z poprzedniego potencjału jest dozwolone przy zachowaniu wymaganej dokładności rozwiązania. Ponowne użycie pola z innej próbki fazowej narusza kontrakt operatora. Pola i momenty niekonserwatywne oraz wymuszenie czasowe podlegają sprawdzeniu przed startem korektora.

W przekroju falowodu macierz równania potencjału zależy od kwadratu osiowej liczby falowej. Przy zmianie siatki fazowej solver zachowuje macierze i ich preconditionery dla wspólnych harmonicznych. W obliczeniu Blocha wstęgi o dokładnie równych modułach liczb falowych mogą użyć tego samego układu liniowego. Znak liczby falowej pozostaje w źródle i przy odtwarzaniu wektora pola. Każda wstęga ma własną prawą stronę i zaczyna iterację od zerowego potencjału.

(implementation-mapping)=
## Realizacja

| Tor | Zakres |
|---|---|
| FDM CPU | Model referencyjny dla stanów komórkowych, w tym fali biegnącej w wielowarstwie. Integracja z natywnym backendem stanowi kolejny etap. |
| FDM GPU | Planowany solver macierzowo swobodny. |
| FEM CPU | Natywny tor P1/FP64 dla okresowych orbit w pełnej geometrii bez periodycznych par węzłów. Operator przekrojowy P1 obsługuje falę biegnącą przy ustalonym $k$. Kwalifikacja obejmuje oddzielne przypadki dla obu geometrii. |
| FEM GPU | Skończony układ P1 FP64 bez demagnetyzacji. Natywny HBM-S2 w trybie `strict`, z kontrolą fazy i działania oraz osobnym sprawdzeniem pełnego LLG. Przykład i dowody wykonania zawiera [nota 0853](0853-fem-gpu-nonlinear-orbits-and-floquet.md). |


(python-api)=
## Python

Przykład referencyjny wykonuje się z NumPy i SciPy. Operuje na jednym dyskretnym spinie.

```python
# %% Stan początkowy o wychyleniu 60°
import numpy as np
from fullmag.analysis.nonlinear_eigenmodes import solve_conservative_orbit

phase = 2 * np.pi * np.arange(64) / 64
angle = np.pi / 3
seed = np.column_stack((
    np.sin(angle) * np.cos(phase),
    np.sin(angle) * np.sin(phase),
    np.full_like(phase, np.cos(angle)),
))[:, None, :]

# %% Obliczenie orbity i okresu
def zeeman_field(m, phase_rad):
    return np.broadcast_to([0.0, 0.0, 2000.0], m.shape)

orbit = solve_conservative_orbit(
    zeeman_field, seed, reference_m=[[0, 0, 1]], gamma0_m_per_a_s=2.21e5,
    spin_action_j_s=3e-26, frequency_seed_rad_s=4.4e8, harmonics=2,
)
assert np.isclose(orbit.angular_frequency_rad_s, 4.42e8, rtol=1e-12)
assert orbit.relative_llg_residual < 1e-10
```

| Parametr | Typ | Domyślny | SI | Walidacja | Znaczenie | Wykonanie | ProblemIR |
|---|---|---|---|---|---|---|---|
| `effective_field` | Callable | wymagany | $\mathrm{A\,m^{-1}}$ | Skończone pole w kształcie magnetyzacji | Operator pola zachowawczego | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `seed_m` | ArrayLike | wymagany | $1$ | Wektory jednostkowe na równomiernej siatce fazowej od zera | Orbita startowa w postaci [faza, spin, składowa] | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `reference_m` | ArrayLike | wymagany | $1$ | Wektor jednostkowy dla każdego spinu | Stałe bieguny mapy | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `gamma0_m_per_a_s` | float | wymagany | $\mathrm{m\,A^{-1}\,s^{-1}}$ | Dodatni, skończony | Skala precesji | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `spin_action_j_s` | ArrayLike | wymagany | $\mathrm{J\,s}$ | Dodatni skalar albo jedna dodatnia waga na spin | Waga działania w modelu przestrzennym | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `frequency_seed_rad_s` | float | wymagany | $\mathrm{rad\,s^{-1}}$ | Dodatnia, skończona | Przybliżenie startowe częstości | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `harmonics` | int | 8 | $1$ | Co najmniej jeden i co najmniej $2K+1$ próbek startowych | Liczba dodatnich harmonicznych | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `phase_samples` | int lub None | max(8K+1, 64) | $1$ | Przynajmniej $4K+1$ punktów dla całkowitego wejścia | Liczba faz używanych do rzutowania residuum | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `action_j_s` | float lub None | działanie obciętej orbity startowej | $\mathrm{J\,s}$ | Dodatnie, skończone | Zadana wartość działania orbity | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `residual_rtol` | float | 1e-8 | $1$ | W przedziale $(0,1)$ | Tolerancja względna pełnego residuum LLG i działania | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `max_evaluations` | int | 2000 | $1$ | Dodatnia liczba całkowita | Limit wywołań residuum przez korektor MINPACK | Referencja CPU | Wywołanie lokalne poza ProblemIR |

### Natywny etap studium

Wykonywalny przykład autorski [fem_conservative_larmor_orbit.py](../../examples/fem_conservative_larmor_orbit.py) buduje siatkę P1 i ustala pole Zeemana. Podaje do `study.stages.add_nonlinear_dispersion` kąt $65^\circ$ i częstość startową różną od wartości Larmora. Parametry tego etapu mają następujące odwzorowanie.

| Parametr | Typ | Domyślnie | Jednostka SI | Walidacja | Znaczenie | Obsługa | ProblemIR |
|---|---|---|---|---|---|---|---|
| `seed_angle_rad` | float | wymagany | $\mathrm{rad}$ | W przedziale $(0,\pi)$ | Kąt startowego stożka | Natywne FEM CPU | `study.seed_angle_rad` |
| `frequency_seed_rad_s` | float | wymagany | $\mathrm{rad\,s^{-1}}$ | Dodatnia, skończona | Częstość startowego stożka | Natywne FEM CPU | `study.frequency_seed_rad_s` |
| `action_target_j_s` | float lub None | działanie stożka | $\mathrm{J\,s}$ | Dodatnie, skończone | Działanie docelowe orbity | Natywne FEM CPU | `study.action_target_j_s` |
| `harmonics` | int | 8 | $1$ | Co najmniej jeden | Rząd obcięcia współrzędnych kanonicznych | Natywne FEM CPU | `study.harmonics` |
| `phase_samples` | int lub None | max(8K+1, 64) | $1$ | Co najmniej $4K+1$ | Liczba faz projekcji | Natywne FEM CPU | `study.phase_samples` |
| `validation_samples` | int lub None | 2M+1 | $1$ | Co najmniej $2M+1$ dla $M$ faz projekcji | Liczba faz niezależnej kontroli LLG | Natywne FEM CPU | `study.validation_samples` |
| `output_phase_count` | int | 64 | $1$ | Co najmniej $2K+1$ | Liczba zapisywanych faz cyklu | Natywne FEM CPU | `study.output_phase_count` |
| `llg_residual_rtol` | float | 1e-8 | $1$ | W przedziale $(0,1)$ | Próg względnego pełnego residuum | Natywne FEM CPU | `study.llg_residual_rtol` |
| `waveguide` | `WaveguideOrbit lub None` | None | Współrzędne w m, wektor falowy w rad/m, docelowe działanie w J·s/m | Przekrój P1 i prawoskrętny układ, wektor falowy równoległy do osi, magnetyzacja referencyjna zgodna z siatką | Orbita fali biegnącej przy ustalonym $k$ | Natywne FEM CPU | `study.waveguide` |

Przykład [fem_conservative_exchange_waveguide_orbit.py](../../examples/fem_conservative_exchange_waveguide_orbit.py) opisuje falę wymienną o skończonym kącie $\theta$ i podpisanym $k$. Dla jednorodnej precesji w przekroju oczekiwana częstość to $\omega=\gamma_0[H_0+2A_{\rm ex}k^2\cos\theta/(\mu_0M_s)]$. Jednostkę $\mathrm{J\,s/m}$ i wartość $\mathcal I_\perp$ ustala wewnętrzny parametr `waveguide.action_target_j_s_per_m`. Zarr zawiera fazę w radianach i geometrię w `waveguide_section.json`. Wariant [fem_conservative_exchange_waveguide_sweep.py](../../examples/fem_conservative_exchange_waveguide_sweep.py) zadaje trzy punkty o dwóch znakach $k$ i dwóch kątach. Każdy punkt korzysta z własnej referencji przekroju i tworzy osobny zapis fazowy.

Przekazanie `tangent_modes` włącza redukcję modalną dla tego samego
wywołania. Domyślne działanie docelowe pozostaje działaniem seeda po projekcji
Fouriera, obliczonym przed redukcją przestrzenną; ROM rozwiązuje więc przy tym
samym $\mathcal I$ co pełny korektor. Wynik zawiera
`seed_action_projection_delta_j_s`, równy
$\mathcal I_{\mathrm{seed}}^{\mathrm{FOM}}-\mathcal I_{\mathrm{seed}}^{\mathrm{ROM}}$;
wartość dodatnia raportuje działanie usunięte przez rzut modalny. Parametr
`reduced_tangent_dimension` zapisuje użyty wymiar przestrzenny, a dla
niezredukowanego korektora ma wartość `None`. Jeśli wybrany ROM nie potrafi
osiągnąć ani certyfikować działania w swojej mapie Lamberta lub nie przechodzi
pełnego residuum LLG, solver zgłasza `OrbitConvergenceError`; nie zmienia po
cichu działania docelowego na działanie zredukowanego seeda.

| Parametr | Typ | Domyślny | SI | Walidacja | Znaczenie | Wykonanie | ProblemIR |
|---|---|---|---|---|---|---|---|
| tangent_modes | ArrayLike lub None | None | $1$ | Skończone rzeczywiste wektory [wektor, spin, xyz] styczne do biegunów. Parzysty pełny rząd i niezdegenerowana forma symplektyczna. | Opcjonalna podprzestrzeń przestrzenna dla korektora Galerkina. | Referencja CPU | Wywołanie lokalne poza ProblemIR |



```python
# %% Mod koherentny dwóch spinów o różnych wagach
phases = 2 * np.pi * np.arange(48) / 48
theta = 1.15
spin = np.column_stack((
    np.sin(theta) * np.cos(phases),
    np.sin(theta) * np.sin(phases),
    np.full_like(phases, np.cos(theta)),
))
seed = np.repeat(spin[:, None, :], 2, axis=1)

def axial_field(m, phase):
    return (1.0 + 0.6 * m[..., 2])[..., None] * np.array([0.0, 0.0, 1.0])

orbit_rom = solve_conservative_orbit(
    axial_field, seed, reference_m=[[0, 0, 1]] * 2, gamma0_m_per_a_s=2.21e5,
    spin_action_j_s=[1e-26, 2e-26], frequency_seed_rad_s=2.7e5, harmonics=2,
    tangent_modes=[[[1, 0, 0]] * 2, [[0, 1, 0]] * 2],
)
assert orbit_rom.reduced_tangent_dimension == 2
assert np.isclose(orbit_rom.angular_frequency_rad_s, 2.21e5 * (1 + 0.6 * np.cos(theta)))
assert orbit_rom.relative_llg_residual < 1e-10
```

(problem-ir)=
## ProblemIR

Funkcja referencyjna przyjmuje pole jako wywołanie Pythona i działa lokalnie. Odrębny, natywny etap serializuje `StudyIR::NonlinearDispersion` z `kind="nonlinear_dispersion"`, `method="hbm_s2"` dla orbity 3D albo `method="tw_bloch_s2"` dla przekroju, `regime="conservative_nnm"`, `dynamics.kind="llg"` oraz polami z tabeli. `sampling.outputs` jest puste, a liczbę zapisanych faz ustala `output_phase_count`. Parametry opcjonalne pomija się przy braku ustawionej wartości. `stage_id` identyfikuje etap i trafia do metadanych wykonania.

(round-trip-and-failure-semantics)=
## Semantyka wykonania i błędów

Requested intent określa model zachowawczy, działanie i rozdzielczość fazową. Resolved execution wskazuje faktycznie wybrane urządzenie i FEM w FP64. Urządzenie `auto` zachowuje wybór CPU. Dla jawnego żądania GPU wymagane są obsługiwane pola i skończona geometria HBM. Aktywne tłumienie, momenty prądowe i próba uruchomienia TW-Bloch-S2 na GPU powodują odmowę. Zarr zapisuje pełne pole magnetyzacji dla punktów jednego okresu wraz z certyfikatem. Dla HBM zapis zawiera zrealizowany plan pola FEM w `resolved_fem_orbit_plan.json` oraz jego skrót SHA-256 w manifeście. Referencja działa jako lokalna funkcja CPU. Validation errors obejmują niezgodność kształtów i jednostkowej normy, złą częstotliwość początkową lub niepoprawne harmoniczne. Unsupported combinations w tej funkcji obejmują niekonserwatywne pola RF i momenty prądowe. Brak zbieżności albo opuszczenie mapy zgłaszane jest jako `OrbitConvergenceError`.

Przed zapisem orbity FEM program weryfikuje pełną siatkę faz. Dla aktywnych węzłów odchylenie kwadratu normy zredukowanej magnetyzacji od jedności nie może przekraczać $2\times10^{-8}$. W pełnym modelu 3D węzły nieaktywne zachowują wartość referencyjną. Na przekroju falowodu węzły należące wyłącznie do powietrza zachowują wektor zerowy. Próbki niespełniające tych warunków powodują błąd przed publikacją. Program odmawia zapisu w razie kolizji z magazynem lub metadanymi wcześniejszej orbity.

(validation)=
## Weryfikacja

Dla [sesji CLI na GPU](../../examples/fem_floquet_larmor_stability_gpu.py)
z polem 18 mT, stożkiem 0,65 rad i początkowym błędem częstości 2%
otrzymano $3{,}167024212585625\cdot 10^9$ rad/s. Dla pełnego widma
sprawdzono osobno [28 mnożników](../../examples/validation/fem_floquet_larmor_full_gpu.py)
z uwzględnieniem krotności P1. Parametry i granice tych pomiarów podaje
[nota 0853](0853-fem-gpu-nonlinear-orbits-and-floquet.md).

Testy obejmują stożek Larmora, niezależne całkowanie anizotropowej orbity makrospinu, odrzucenie fałszywej zbieżności przy $K=2$, falę wymienną o niezerowym $k$ oraz niezależną integrację wszystkich 24 spinów anharmonicznej fali biegnącej. Dla warstw sprawdzono granicę Kittela, harmoniczne demagnetyzacji i odwrócenie wektora falowego z DMI.

Testy Modal-ROM potwierdzają częstość i działanie koherentnej
precesji dwóch spinów o różnych wagach oraz zachowanie tego samego $\mathcal I$
między pełnym korektorem a ROM, raportując działanie utracone przy projekcji.
ROM odrzuca również działanie przekraczające zakres swojej mapy. Osobny
przypadek ze zróżnicowanym polem polaryzującym przechodzi warunek rzutu
modalnego, lecz odpada na pełnym residuum. Testy odrzucają także bazy zależne,
niestyczne i o zdegenerowanej formie symplektycznej.

Próba FEM CPU w zarządzanym backendzie dla stożka $65^\circ$ z częstością startową równą 96% wartości Larmora zakończyła się z wynikiem $3.167024213\cdot10^9\,\mathrm{rad\,s^{-1}}$. Niezależne różniczkowanie 24 klatek Zarr dało względne residuum pełnego LLG $2.59\cdot10^{-15}$ na 45 węzłach magnetycznych.

Dwie dodatkowe próby FEM CPU z $K_1=1.7\cdot10^4\,\mathrm{J/m^3}$, $M_s=8\cdot10^5\,\mathrm{A/m}$ i $B_0=18\,\mathrm{mT}$ dały $\omega(35^\circ)=9.292394225\cdot10^9\,\mathrm{rad/s}$ oraz $\omega(70^\circ)=5.724546890\cdot10^9\,\mathrm{rad/s}$. Oba wyniki zgadzają się z $\omega=\gamma_0[B_0+2K_1\cos\theta/M_s]/\mu_0$. Niezależne względne residua z eksportów są poniżej $2.5\cdot10^{-15}$. Test natywny z innym działaniem docelowym sprawdza korektę kształtu orbity. Trzy natywne przypadki fali wymiennej sprawdzają znak wektora falowego dla $k=0$ i $k=\pm5\cdot10^7\,\mathrm{rad/m}$. Niezależny test pola porównuje składowe poprzeczne i osiowe z układem P1 dla skończonego obszaru powietrza.

Publiczny skan FEM CPU wykonał trzy etapy w jednym przebiegu. Dla $k=\pm5\cdot10^7\,\mathrm{rad/m}$ i $\theta=0.8\,\mathrm{rad}$ uzyskano $\omega=1.312686144\cdot10^{10}\,\mathrm{rad/s}$, a dla dodatniego $k$ i $\theta=0.5\,\mathrm{rad}$ uzyskano $\omega=1.571258945\cdot10^{10}\,\mathrm{rad/s}$. Wszystkie trzy eksporty zawierają po 24 fazy i dają niezależne względne residua poniżej $2.5\cdot10^{-15}$. Wariant fali biegnącej na GPU pozostaje poza zakresem.

(limitations)=
## Ograniczenia

Wykorzystany korektor gęsty jest przeznaczony dla małych układów. Pojedynczy przebieg koryguje wskazaną gałąź okresową przy dodatnim działaniu w obrębie jednej mapy. Należy sprawdzić zbieżność zmieniając $K$ i liczbę faz. Przypadek niestacjonarny przy skończonym kroku przez biegun przeciwny wymaga innej mapy.
(scientific-bibliography)=
## Źródła


- C. G. Gray, G. Karl, V. A. Novikov, *Progress in Classical and Quantum Variational Principles*, [arXiv:physics/0312071](https://arxiv.org/abs/physics/0312071).
- F. J. Muñoz-Almaraz i in., *Continuation of periodic orbits in conservative and Hamiltonian systems*, [Physica D 181, 1–38](https://doi.org/10.1016/S0167-2789(03)00097-6).


- L. Peng, K. Mohseni, [Symplectic Model Reduction of Hamiltonian Systems](https://doi.org/10.1137/140978922).

(source-code-index)=
## Mapa kodu

| Plik | Symbol | Odpowiedzialność |
|---|---|---|
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `solve_conservative_orbit` | Obliczenie i weryfikacja orbity pełnego LLG. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `_lambert` | Dokładna rekonstrukcja magnetyzacji w otwartej mapie. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `_action_density` | Wyznaczenie działania okresowej orbity. |
| `packages/fullmag-py/tests/test_nonlinear_eigenmodes.py` | `test_anharmonic_travelling_wave_closes_on_ring` | Porównanie pełnej trajektorii fali z integracją czasową. |
| `packages/fullmag-py/tests/test_nonlinear_eigenmodes.py` | `test_larmor_action_and_frequency_are_relative_constraints` | Kontrola względna działania i częstości dla małych i dużych kątów. |
| `packages/fullmag-py/tests/test_nonlinear_eigenmodes.py` | `test_modal_rom_preserves_full_seed_action_and_reports_projection_delta` | Porównanie FOM i Modal-ROM przy tym samym działaniu oraz raport różnicy po projekcji. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_spin_wave_film.py` | `class LayeredFilmField` | Pola we wszystkich sektorach harmonicznych filmu. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_spin_wave_film.py` | `_propagate` | Sumowanie pól dipolowych z tłumieniem między warstwami. |
| `packages/fullmag-py/tests/test_nonlinear_spin_wave_film.py` | `test_nonuniform_stack_matches_direct_pairwise_green_function` | Niezależne sumowanie par komórek dla obu znaków wektora falowego. |
| `backends/fem/cpu/frequency_domain/nonlinear/orbit_chart.hpp` | `inverse_lambert` | Stabilna odwrotna mapa Lamberta i wspólna rama styczna 2A i 2B. |
| `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` | `solve_conservative_orbit` | Natywny korektor PETSc SNES i niezależna weryfikacja całej orbity. |
| `backends/fem/tests/frequency_domain/conservative_orbit_contract.cpp` | `main` | Uruchomienie regresji małego stożka: względne działanie, korekta amplitudy i niezależna korekta częstości. |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `FemOrbitField::evaluate` | Pełne pole FEM dla aktualnej fazy ze świeżą demagnetyzacją. |
| `native/include/fullmag_fem_nonlinear_orbit.h` | `fullmag_fem_backend_solve_conservative_orbit_v1` | Przekazanie warunków startowych i wyników orbity przez C ABI. |
| `crates/fullmag-runner/src/native_fem/nonlinear_orbit.rs` | `valid_conservative_samples` | Kontrola sfery jednostkowej i nieaktywnych węzłów na siatce faz. |
| `crates/fullmag-ir/src/study.rs` | `NonlinearOrbitParametersIR` | Typy, jednostki i kontrola parametrów etapu. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_dispersion` | Autorski etap zachowawczej orbity. |
| `backends/fem/cpu/frequency_domain/nonlinear/waveguide_orbit_field.cpp` | `WaveguideOrbitField::evaluate_batch` | Pole dla pełnej fazowej magnetyzacji P1 ze sztucznym warunkiem Dirichleta na odległej granicy powietrza. |
| `backends/fem/tests/frequency_domain/waveguide_orbit_field_contract.cpp` | `void nyquist_retains_the_even_axial_demagnetizing_field` | Niezależne rozwiązania P1 dla obu znaków liczby falowej przy parzystej liczbie próbek i przesunięciu fazy. |
| `native/include/fullmag_fem_waveguide_orbit.h` | `fullmag_fem_solve_waveguide_orbit_v1` | Wektor falowy, przekrój, próbki fazowe i certyfikat w jednostkach przekrojowych. |
| `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` | `correct_conservative_orbit_palc` | Kontrola obu punktów startowych, rzeczywistego kroku pseudołuku oraz pełnego LLG. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `_motion_defects` | Porównuje normy prędkości i residuum oraz wyznacza największy błąd lokalny. |
| `packages/fullmag-py/tests/test_nonlinear_eigenmodes.py` | `test_light_spin_cannot_hide_a_conservative_fourfold_anisotropy` | Odtwarza przypadek z małą wagą i anizotropią czterokrotną w referencji CPU. |
| `backends/fem/cpu/frequency_domain/nonlinear/orbit_residual.hpp` | `local_relative_defect` | Sprawdza lokalne residuum wektorowe ze skalą całej orbity przy małej prędkości. |
| `backends/fem/tests/frequency_domain/conservative_orbit_contract.cpp` | `bool small_volume_cannot_hide_local_fourfold_error` | Bada odrzucenie odpowiedzi z nierozwiązaną składową od anizotropii czterokrotnej. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/harmonic_balance.cu` | `solve_conservative_orbit` | Korektor CUDA, warunki fazy i działania oraz niezależna weryfikacja. |
| `examples/validation/check_fem_2a_larmor.py` | `check_larmor_2a` | Kontrola próbek, pola wymiany P1 i widma z krotnościami. |
