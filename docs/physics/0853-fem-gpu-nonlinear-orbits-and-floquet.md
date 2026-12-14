# Dynamika magnetyzacji w FEM GPU FP64 — orbity okresowe i stabilność Floqueta

(gpu-orbit-problem-statement)=
## Przedmiot obliczenia

Szukamy **całej zamkniętej trajektorii** magnetyzacji na nieruchomej siatce P1.
Jej częstość wynika z dynamiki w 2A i 2C. W 2B zadaje ją pompa.
Dopiero po przyjęciu trajektorii można obliczyć liniowy wzrost zaburzeń.
Ta nota określa realizację numeryczną i dowody wykonania na CUDA.
Wspólne modele opisują [działanie w 2A](0842-conservative-nonlinear-spin-wave-eigenmodes.md),
[odpowiedź 2B](0843-driven-nonlinear-frequency-response-frc.md),
[LLGS w 2C](0849-autonomous-stno-shno-current-branch.md)
i [wariacje Tier 3](0844-fem-periodic-orbit-floquet-stability.md).
Sesje CLI i ślady CUDA potwierdzają opisane niżej przypadki 2A, 2B i 2C.
Kwalifikacja wydania pozostaje **NOT VERIFIED**.
Samo wskazanie urządzenia w skrypcie nie potwierdza wykonania.

(gpu-orbit-governing-equations)=
## Od równania ruchu do układu Newtona

Dla fazy $\theta=\omega t$ piszemy pełne równanie w postaci jawnej.
Moment prądowy zawiera już przeliczenie Gilberta. Obie kwadratury pola RF
są w osiach laboratoryjnych. Zapis poniżej włącza fazę początkową pompy
do kwadratur przez obrót pary wektorów.

```{math}
:label: gpu-orbit-llgs
\begin{aligned}
 \mathbf H &= \mathbf H_0[\mathbf m]+\mathbf H_c\cos\theta+\mathbf H_s\sin\theta,\\
 \mathbf F &=-\frac{\gamma_0}{1+\alpha^2}\left[
 \mathbf m\times\mathbf H+\alpha\,\mathbf m\times(\mathbf m\times\mathbf H)
 \right]+\mathbf T(\mathbf m,J),\\
 \omega\partial_\theta\mathbf m&=\mathbf F,\quad
 \mathbf m(\theta+2\pi)=\mathbf m(\theta),\quad \|\mathbf m\|=1.
\end{aligned}
```

Rekonstrukcję Lamberta wykonujemy dla każdej pary fazy i aktywnego węzła.
Każdy z dwóch współczynników lokalnych jest niezależnym szeregiem Fouriera
w bazie rzeczywistej $1,\sqrt2\cos(h\theta),\sqrt2\sin(h\theta)$.
Dla $s>0$ macierz $D$ ma pełny rząd i przekształca przyrost współrzędnych
w styczne zaburzenie magnetyzacji.

```{math}
:label: gpu-orbit-chart
 s=\sqrt{1-\mathbf q^\mathsf T\mathbf q/4},\qquad
 \mathbf m=s E\mathbf q+(1-\mathbf q^\mathsf T\mathbf q/2)\mathbf m_0,\qquad
 D=sE-\left(\mathbf m_0+\frac{E\mathbf q}{4s}\right)\mathbf q^\mathsf T .
```

Niech $b_h$ oznacza jeden element bazy, a $\langle\cdot\rangle$ średnią
po fazach. W 2A stosujemy postać wariacyjną działania, w 2B wciągnięcie
residuum Gilberta, a w 2C cofnięcie jawnej prędkości LLGS do mapy.
Skale dodatnie normalizują wiersze Newtona. Poniżej pominięto wspólny
dodatni mnożnik wierszy stożka 2A. Prim oznacza pochodną po fazie.

```{math}
:label: gpu-orbit-hbm
\begin{aligned}
 \mathbf R_h &= \langle b_h\mathbf r\rangle=0,\qquad
 S=\begin{pmatrix}0&-1\\1&0\end{pmatrix},\\
 \mathbf r_{2A}&=(-\gamma_0D^\mathsf T\mathbf H+\omega S\mathbf q')/\omega_0+\nu\mathbf q',\\
 \mathbf r_{2B}&=D^\mathsf T(\mathbf m'-\alpha\mathbf m\times\mathbf m'
          +\gamma_0\mathbf m\times\mathbf H/\omega),\\
 \mathbf r_{2C}&=(\omega\mathbf q'-(D^\mathsf T D)^{-1}D^\mathsf T\mathbf F)/\omega_0.
\end{aligned}
```

W 2A wyznaczamy też częstość i pomocnicze rozwinięcie fazowe $\nu$.
Poniższe dwa wiersze ustalają początek czasu i działanie. Pierwszy wiersz
pozostaje w 2C, gdzie zamiast więzu działania mamy ustalony prąd kotwicy
albo równanie pseudołuku. W 2B fazę określa wyłącznie pompa.

```{math}
:label: gpu-orbit-constraints
 \sum_j w_j\langle(\mathbf q_j-\mathbf q_{*,j})^\mathsf T\mathbf q'_{*,j}\rangle=0,\qquad
 \frac12\sum_j a_j\langle q_{j1}q'_{j2}-q_{j2}q'_{j1}\rangle=\mathcal I,\qquad
 a_j=\frac{\mu_0 M_{s,j}V_j}{\gamma_0},\quad w_j=\frac{a_j}{\sum_i a_i}.
```

Gdy użytkownik nie podaje działania, wyznacza je rzut orbity startowej.
Dla dwóch przyjętych kotwic $\mathbf x_0,\mathbf x_1$ kontynuacja dodaje
hiperpłaszczyznę prostopadłą w metryce masowej do zorientowanej siecznej.
Po wyrównaniu faz w 2C składowe stanu obejmują współczynniki, częstość
i podpisany prąd podzielone przez stałe skale kotwic. W 2B stan obejmuje
współczynniki i częstość. Metryka przypisuje obu współrzędnym mapy wagę
$w_j$ w 2B oraz $w_j/(2K+1)$ w 2C, gdzie $K$ oznacza liczbę dodatnich
harmonicznych orbity. W 2C uśredniamy więc także po współczynnikach.
Skalary bezwymiarowe mają wagę jeden w obu reżimach.

```{math}
:label: gpu-orbit-palc
 \mathbf p=\frac{\mathbf x_1-\mathbf x_0}{\|\mathbf x_1-\mathbf x_0\|_W},
 \qquad\mathbf p^\mathsf T W(\mathbf x-\mathbf x_1)=\Delta l .
```

Weryfikacja obejmuje pełną prędkość w trzech osiach na gęstszej, przesuniętej
siatce. Sprawdzamy maksimum błędu lokalnego oraz błąd średniokwadratowy,
z mianownikami określonymi oddzielnie w notach 0842, 0843 i 0849.
W 2C dodatkowo mierzymy względną składową radialną momentu oraz bilans mocy.
Praca prądu ma znak ujemnego iloczynu pola z momentem, a strata Gilberta
jest nieujemna. Prawidłowa orbita równoważy obie średnie.

```{math}
:label: gpu-orbit-power
 P_J=-\gamma_0\sum_j a_j\langle\mathbf H_j\cdot\mathbf T_j\rangle,\qquad
 P_\alpha=\gamma_0^2\sum_j a_j\frac{\alpha_j}{1+\alpha_j^2}
 \langle\|\mathbf m_j\times\mathbf H_j\|^2\rangle,\qquad P_J=P_\alpha .
```

### Korektor pompy i kontrola w trzech składowych

W 2B oznaczmy $v=D\mathbf q'$, $h=\gamma_0\mathbf H/\omega$
oraz $g=v-\alpha\mathbf m\times v+\mathbf m\times h$.
Dla zaburzenia współczynników i częstości liczymy na każdej fazie
$\delta\mathbf m=D\delta\mathbf q$,
$\delta v=\delta D\,\mathbf q'+D\delta\mathbf q'$ oraz
$\delta h=\gamma_0\delta\mathbf H/\omega-h\,\delta\omega/\omega$.
Różniczkujemy również macierz używaną do rzutu.
Wariacja $\delta\mathbf r_{2B}$ jest sumą
$\delta D^\mathsf T g$ oraz
$D^\mathsf T[\delta v-\alpha(\delta\mathbf m\times v+\mathbf m\times\delta v)
+\delta\mathbf m\times h+\mathbf m\times\delta h]$.
Zmiana częstości przy zadanej fazie pozostawia obie kwadratury RF bez zmian.
Kierunki przestrzenne są wspólne dla wszystkich harmonicznych. Na urządzeniu
składamy osobno pochodne względem $\mathbf q$ i $\mathbf q'$,
następnie stosujemy tablice $b_h$ i $b'_h$. Test różnic centralnych
obejmuje też kolumnę częstości i ostatni wiersz pseudołuku.

Podczas narastania RF utrzymujemy częstość pierwszej kotwicy. GPU zachowuje
współczynniki ostatniej zaakceptowanej orbity jako stan początkowy kolejnego
kroku pompy. Drugą kotwicę rozwiązujemy przy pełnym RF. Wspólny algorytm
gałęzi steruje krokami, wywołuje właściwy korektor i przekazuje na wyjście
tylko zatwierdzone rozwiązania. Nieudana próba PALC nie nadpisuje żadnej
z dwóch kotwic. Na karcie pozostają obydwa wektory oraz zorientowana sieczna.
Po przyjęciu rozwiązania na host trafiają próbki do zapisu, skalarne
diagnostyki i dane kotwic potrzebne do ustalenia pierwszej długości łuku.
Statystyki całej gałęzi obejmują również próby odrzucone oraz czas obsługi
synchronicznych wywołań odbiorcy.

Przy zerowym RF sprawdzamy stacjonarność względem skali $\gamma_0\|\mathbf H\|$.
Przy każdym niezerowym RF mianownik stanowi norma trzech szybkości
$\omega v$, $\alpha\omega\mathbf m\times v$ i $\gamma_0\mathbf m\times\mathbf H$
z dokładnością ograniczoną przez arytmetykę FP64 jak w 0843. Na niezależnej
siatce stosujemy większą z miar lokalnej i ważonej globalnej. Każda wyznaczona
częstość musi być dodatnia i skończona.

### Kontynuacja po prądzie i niezależna certyfikacja LLGS

Dla 2C używamy osobnej kotwicy fazowej dla każdej początkowej próby przy
ustalonym prądzie. Nieznaną częstość startową można skorygować projekcją
residuum na styczną początkowej orbity, gdyż dla ustalonej magnetyzacji
i prądu równanie HBM jest afiniczne względem $\omega/\omega_0$.
Po tym kroku sprawdzamy pełny układ nieliniowy. Zerowa amplituda i ruch
nierozróżnialny w precyzji FP64 nie mogą określić początku czasu.

Dla skrócenia zapisu niech $G=D^\mathsf T D$, $u=G^{-1}D^\mathsf T\mathbf F$.
Macierz $G$ jest bezwymiarowa, a $u$ ma jednostkę $\mathrm{s^{-1}}$.
Zróżniczkowanie równania $G u=D^\mathsf T\mathbf F$ daje
$\delta u=G^{-1}[(\delta D)^\mathsf T(\mathbf F-Du)
+D^\mathsf T(\delta\mathbf F-(\delta D)u)]$.
W części magnetycznej wariacji różniczkujemy oba iloczyny wektorowe,
pole i zależność kątową momentu. Kolumna częstotliwości to $\mathbf q'$.
Kolumnę prądu otrzymujemy z liniowości momentu względem podpisanej
gęstości $J$ na ustalonej gałęzi. Dla współrzędnej $J/J_0$ używamy
$J_0\mathbf T/J$ przy $J\ne0$, gdzie $J_0$ jest dodatnią skalą
w $\mathrm{A\,m^{-2}}$. W problemie Hilla prąd jest ustalony.

Dwie niezależnie rozwiązane kotwice wyrównujemy jednym przesunięciem
fazowym maksymalizującym korelację wszystkich harmonicznych niezerowych
z wagami $w_j$. Następnie sprawdzamy obie w tej samej sekcji fazowej,
wspólnej skali częstości i wspólnej skali prądu. Skale są większymi
z modułów odpowiednich wielkości obu kotwic. Na kolejnych krokach
styczna fazowa pochodzi z ostatniej zaakceptowanej orbity. Wiersz fazy
dzielimy przez normę tej stycznej. Do oceny zbieżności dzielimy normę
maksimum równań HBM i fazy przez ważoną prędkość RMS w jednostkach
$\omega_0$. Odchylenie hiperpłaszczyzny 2C dzielimy przez $\Delta l$.
Największa z tych miar nie może przekraczać najmniejszej z trzech granic
obejmujących próg Newtona, 1% tolerancji LLGS i 1% tolerancji mocy.

Na siatce kontrolnej liczymy bezpośrednio
$\omega\mathbf m'-\mathbf F$ w trzech składowych z odrębnymi normami
lokalną i globalną oraz ograniczeniem błędu arytmetycznego z 0849.
Miara styczności ma postać $|\mathbf m\cdot\mathbf T|/\|\mathbf T\|$
(zero dla zerowego momentu). Zapisana praca Gilberta wynosi $-P_\alpha<0$,
a praca prądu $P_J>0$. Względny błąd bilansu wynosi
$|P_J-P_\alpha|/\max(P_J,P_\alpha)$. Dla okresu podstawowego
największy wspólny dzielnik indeksów harmonicznych o mocy powyżej
$10^{-20}$ maksimum niezerowego widma współczynników ma wynosić jeden.
Sprawdzamy ponadto zachowanie znaku $J$, skończoność częstości i dodatnią
orientację każdego zaakceptowanego kroku względem siecznej.

Operator Hilla związany z zaakceptowanym punktem $i$ korzysta z jego
prądu $J_i$ zarówno w $\mathbf T$, jak i w $D_{\mathbf m}\mathbf T$.
Porównanie z $J_0$ z planu dotyczy znaku. Wartość $|J_i|$ może się
zmienić podczas kontynuacji. W teście kontrolnym celowo przygotowujemy
plan z prądem $0{,}97 J_i$ i zadajemy orbitę przy $J_i$. Zamiana tych
wartości w którymkolwiek wywołaniu zmienia równanie LLGS lub pochodną
kierunku fazowego. Osobna próba z przeciwnym znakiem prądu ma zakończyć
się odmową przed obliczaniem widma.

W granicy wyłączonej wymiany równania czterech jednakowych spinów są
niezależne. Dowolny obrót początku czasu każdego oscylatora zachowuje
rozwiązanie. Przy różnych początkach czasu kontrolujemy zatem cztery
niezależne kierunki neutralne i cztery poprzeczne. Dla dwóch oddzielnych
obszarów z wymianą wewnętrzną oczekujemy dwóch niezależnych faz.
Przy minimum $J$ pojedynczego oscylatora krotność algebraiczna dwa
z jednym wektorem własnym oznacza kierunek uogólniony. Nie uprawnia do
wystawienia certyfikatu rozdzielonego modu poprzecznego.

### Identyfikacja kierunku fazy w dwóch pasmach

Dla fazy autonomicznej wyznaczamy $u$ jako nienormowaną DFT współrzędnych
$\mathbf m'$ w okresowej bazie stycznej. Niech $B$ oznacza macierz Hilla
w jednostkach $\mathrm{s^{-1}}$, a $P$ liczbę faz operatora. Kontrolujemy
zarówno stratę energii
$|\|u\|^2/(P\sum_p\|\mathbf m'_p\|^2)-1|$ w tej bazie,
jak i $r_\varphi=\|Bu\|/(\omega\|u\|)$. Wartość $r_\varphi$ ogranicza
zadana tolerancja residuum Hilla. Test wykonujemy przed kwalifikacją
poprzeczną osobno dla $K$ i $K+1$.

Jeśli strata energii jest co najwyżej $64\epsilon_{64}$ i
$\|Bu\|/\|u\|\leq64\epsilon_{64}\|B\|_F$, można odseparować blok fazowy
odbiciem Householdera. Podzielenie przez $\|u\|$ usuwa zależność od
normalizacji transformaty, liczby próbek i amplitudy kierunku. Weryfikacja
pary własnej używa pierwotnej macierzy. Blok skalarny zachowuje wartość
Rayleigha. Liczenie pierwiastków przed wyborem harmonicznych i sprawdzenie
rzędu po wyrównaniu replik chronią przed zastąpieniem zlanego kierunku
amplitudy silniej tłumionym modem.

Jeżeli styczna spełnia tolerancję fizyczną, ale nie warunek arytmetyczny,
w 2C rozwiązujemy pierwotny problem własny. Wymagamy pojedynczego
pierwiastka w otoczeniu $|\mu|\leq10^{-8}\omega$ w surowym paśmie
centralnym, certyfikowanej pary własnej $(\mu,v)$ i niezależnej kontroli

$$
 \frac{\|u-v(v^\dagger u)/(v^\dagger v)\|}{\|u\|}
 \leq\min(10^{-8},\mathrm{hill\_residual\_rtol}).
$$

Obliczenie różnicy wektorów na urządzeniu omija utratę cyfr przy
odejmowaniu kwadratu korelacji od jedności. W tym przypadku rzeczywisty
wykładnik fazy pochodzi z pełnego widma bez modyfikacji macierzy.
Niejednoznaczny wybór, błędna polaryzacja lub brak wiarygodnej pary powodują
odmowę. Odbicie i kontrola projekcji pozostawiają różne ślady w CUPTI.
Łącznie muszą rozliczyć oba pasma każdego wywołania 2C.

W niezależnej rekonstrukcji skryptu CPP z poprzecznym polem z sesji CPU
na drzewie `695383ba8ed6d9fa14241ac883ab62de183eb9c0` otrzymano
$r_\varphi=3{,}79\cdot10^{-9}$ w obu pasmach $8,9$. Residuum kierunku
wyniosło $7{,}51\cdot10^{-10}$. Najbliższa kolejna linia jest oddalona
od zera o $0{,}00341\,\omega$. Wymuszenie bloku dokładnego w takiej
sytuacji naruszałoby kryterium błędu zaokrągleń. To pomiar odniesienia
na zapisanej orbicie CPU.

Dodatkową kontrolę dla każdego z pięciu skryptów można uruchomić przez
`python3 -B examples/validation/check_fem_autonomous_2c_floquet.py <zarr> --expected-device gpu --check-phase-direction`.
Dla sesji CPU należy podać `--expected-device cpu` lub pominąć opcję
urządzenia. Z kartezjańskich ramek Zarr kontrola odtwarza prędkość,
bazę okresową, człon od ruchomej bazy i działanie pochodnej LLGS metodą
kroku zespolonego. Osobno diagonalizuje obie macierze Hilla bez deflacji
i mierzy odległość stycznej od prostej własnej. W pięciu sesjach CPU
referencja przeszła dla 44 pasm z 22 orbit. Największa odległość wyniosła
$7{,}52\cdot10^{-10}$ po zaokrągleniu w górę. Sprawdzenie odrzuca m.in.
bliską zeru linię o błędnym kierunku i nierozdzieloną parę Jordana.

Dla tych pięciu przykładów opcja `--check-phase-direction` obejmuje też widmo poprzeczne.
Po podzieleniu wykładników przez $\omega$ wybiera w obu pasmach po jednym
przedstawicielu na kierunek. W tych próbach środek ciężkości energii
harmonicznych przedstawiciela leży ściśle między $-1/2$ i $1/2$.
Wymagamy $2N$ takich kolumn w każdej macierzy. Linia na granicy tego
przedziału lub brak pełnej bazy oznacza, że ta kontrola nie rozstrzyga próby.

Dopasowanie wzajemnie jednoznaczne minimalizuje łączną odległość
wykładników z uwzględnieniem replik. Każdy opublikowany wykładnik oraz
każdy mnożnik musi zgadzać się z oboma pasmami do $10^{-8}$ odpowiednio
w jednostkach $\omega$ i w mierze bezwzględnej. Osobno dopasowujemy całe
$2N$ linii między pasmami. Dla każdej grupy o średnicy
najwyżej $10^{-8}\omega$ wyrównujemy indeksy harmonicznych. Wspólna
część obu zbiorów harmonicznych musi zawierać co najmniej połowę mocy
każdego wektora. Dwa rozkłady SVD wyznaczają rząd i bazy ortonormalne
$U,V$. Utrata rzędu oznacza iloraz najmniejszej i największej
wartości osobliwej nieprzekraczający $10^{-6}$. Odrzucamy utratę rzędu oraz $\|(I-UU^\dagger)V\|_2>10^{-8}$.
Ten sinus największego kąta głównego kontroluje każdą polaryzację
niezależnie od kolejności i obrotu bazy wewnątrz podprzestrzeni.
Jest to dodatkowe kryterium konkretnych prób, niezależne od tolerancji
produkcyjnego estymatora.

### Niezależny punkt zwrotny osiowego CPP

W przykładzie osiowym obliczamy oddzielnie minimum podpisanego prądu.
Układ obraca się wokół osi $z$. Każdy z $N$ spinów ma własne
$u_j=m_{jz}$ oraz azymut $\varphi_j$. Częstość skaluje się dodatnią
częstością odniesienia, a prąd dodatnią skalą prądu. Współrzędne stanu
$y$ zawierają $2N$ zmiennych kierunku i jedną częstość bezwymiarową.
Warunek $\varphi_1=0$ ustala fazę. Równania $R=0$ wymagają dla każdego
węzła stałości $m_{jz}$ oraz prędkości azymutu równej $\omega$.
Prędkości obliczamy z całego LLGS z wymianą złożoną na zapisanej siatce P1.
Mianownik prędkości azymutalnej to $1-u_j^2$. Wymagamy, by był dodatni.

Przy $j_c=J/J_0$ rozwiązujemy jednocześnie $R(y,j_c)=0$,
$(\partial_y R)v=0$ oraz $N^{-1}\sum_{a=1}^N v_a=1$, gdzie pierwszych
$N$ składowych wektora jądra $v$ odpowiada zmianom $u_a$.
Daje to $4N+3$ niewiadome. Pochodne weryfikatora obliczamy metodą kroku
zespolonego na analitycznym przedłużeniu równań. Wektor lewego jądra $w$
sprawdza poprzeczność $w^\mathsf T\partial_{j_c}R\ne0$ i nieznikanie
$w^\mathsf T(\partial^2_{yy}R)[v,v]$. Stosunek drugiej z tych wielkości
do pierwszej, pomnożony przez $-J_0$, musi być dodatni dla minimum.
Sprawdzamy rangę jakobianu oraz zgodność rozwiązań z kilku par różnych
punktów startowych. Jednorodność nie jest więzem korektora.
Zastosowanie tego opisu do nieosiowego CPP wymagałoby odrębnego
uzasadnienia.

Trójka kolejnych próbek na gałęzi opisuje zmianę kierunku prądu.
Para próbek ze zmianą znaku wzrostu dotyczy stabilności poprzecznej.
Wartość skorygowana pochodzi z powyższych rozszerzonych równań.
W samym punkcie zwrotnym połączenie amplitudy i fazy w jeden blok Jordana
oznacza brak drugiego niezależnego wektora własnego przy mnożniku jeden.
Pełna analiza wymagająca obu kierunków musi wtedy odmówić certyfikacji.
Przy dwóch niezależnych oscylatorach liczbę neutralnych kierunków
wyznaczamy z rzędu ich przestrzeni, także po wyrównaniu replik czasowych.

Przy odczycie widma 2C rozróżniamy tolerancję przyjęcia mnożnika
fazowego i rozdzielczość jego tempa wzrostu. Dla zmierzonej odległości
$\delta=|\rho_{\rm faza}-1|$ nierówność trójkąta daje
$1-\delta\le|\rho_{\rm faza}|\le1+\delta$. Po przeliczeniu na
$\mathrm{s^{-1}}$ poszerzamy oba krańce o zapisaną rozdzielczość
$\epsilon_g$. Mod o tempie mniejszym od
$(\omega/2\pi)\log(1-\delta)-\epsilon_g$ albo większym od
$(\omega/2\pi)\log(1+\delta)+\epsilon_g$ jest rozdzielony od fazy,
także gdy mieści się w zadanym dysku tolerancji wokół jedności.
Przy kilku nierozróżnialnych kierunkach neutralnych silnie tłumiony
mod nie może posłużyć do potwierdzenia stabilności poprzecznej.

### Perturbacja w jednym sektorze przestrzennym

Przy ustalonym prądzie i fazie RF pochodna obejmuje zmianę obu czynników
iloczynu wektorowego oraz sprawności kątowej CPP. Dla każdej kolumny
stycznej pola wyznaczamy z przyrostu magnetyzacji, bez odejmowania dużego
stałego pola. Dla komórki 2B operator wykorzystuje tę samą fazę Blocha dla
wszystkich harmonicznych czasowych. Orbita bazowa korzysta z sektora zerowego.

```{math}
:label: gpu-orbit-bloch
\begin{aligned}
 C_{i,r(i)}&=\exp[-\mathrm i\mathbf Q\cdot(\mathbf r_i-\mathbf r_{r(i)})],\\
 M_Q&=C^\dagger M C,\quad K_Q=C^\dagger K C,\quad
 \delta\mathbf H_{\rm ex}=-2 M_Q^{-1}K_Q\,\delta\mathbf m/\mu_0,\\
 P_Q&=C_\phi^\dagger P C_\phi,\quad B_Q=C_\phi^\dagger B C,\\
 \delta\mathbf H_{\rm d}&=-W_m^{-1}B_Q^\dagger P_Q^{-1}B_Q\,\delta\mathbf m .
\end{aligned}
```

Dla magnetyzacji rozszerzenie działa osobno na każdą składową.
Masa wymiany ma wariant zgodny z planem. W redukcji potencjału zewnętrzne
klasy Dirichleta są usunięte, a klasy krawędzi P2 zachowują translacje.
Wariant skończony pomija więzy okresowe. Dla każdej prawej strony wymagane
jest sprawdzenie rozwiązania Poissona.

Dla skalarnego $M_s$ i rzeczywistego sektora $\Gamma$ powyższy
operator daje bezpośrednio macierz odzyskiwania pola fizycznego

$$
 R_{(i,a),p}=-\frac{B_{p,(i,a)}}{W_{m,i}},\qquad
 W_{m,i}=M_s\sum_{j\in i}\int_{\Omega_m} N_j\,\mathrm dV .
$$

Indeks $a$ oznacza składową kartezjańską, a $i$ klasę węzłów.
Masa z `compute_ms_weighted_nodal_mass` zawiera już $M_s$.
W obszarze magnetycznym obie całki sprzęgające korzystają z tych
samych $N_j\,\partial_a\phi_p$. Znak minus pochodzi z
$\mathbf H_{\rm d}=-\nabla\phi$. To pozwala zbudować $R$ przez
transpozycję z dzieleniem przez masę, bez oddzielnej kwadratury gradientu
dla każdego wektora bazowego potencjału. Stąd też
$W_mD=-B^\mathsf T P^{-1}B$ jest symetryczna i ujemnie półokreślona dla
$D=R P^{-1}B$. Dla siatki 13,9 GHz porównujemy tę postać z osobnym
całkowaniem gradientu na 242 swobodnych stopniach P2. Test kontroluje
również działanie na stycznej o 50 składowych przestrzennych.
Dla $M_s$ zadawanego węzłowo lub elementowo zachowujemy oddzielną
kwadraturę odzyskiwania pola z wagą materiałową źródła.
Wizualizacja pola w powietrzu wymaga całki w całym obszarze.
Wzór na $R$ obejmuje wyłącznie pole w równaniu ruchu.
Przy odczycie prawych stron lub macierzy MFEM na hoście wymagamy
aktualnej kopii hosta. Zapis całej kolumny potencjału musi
unieważnić poprzednią kopię na urządzeniu.

Dla $Q\ne0$ wymóg jednorodnego $M_s$ dotyczy aktywnych elementów
DG0 albo węzłów P1. Wartość skalarna planu jest punktem odniesienia
tylko wtedy, gdy materiał zadano skalarnie. W teście z masą skupioną
element magnetyczny ma $600\,\mathrm{kA/m}$, powietrze ma $M_s=0$,
a niewykorzystane pole skalarne ma $800\,\mathrm{kA/m}$. Porównujemy
pole i działanie pochodnej dla pięciu sektorów z równoważnym
materiałem skalarnym $600\,\mathrm{kA/m}$ na CPU.

Dla diagonalnej masy wymiany każda aktywna klasa musi mieć skończoną,
dodatnią masę. Przy pełnej macierzy masy w komórce wymagamy symetrii
lub hermitowskości i dodatniej określoności. Ta własność wynika z
$z^\dagger M_Q z=(Cz)^\dagger M(Cz)>0$ dla $z\ne0$, jeżeli macierz
$M$ jest dodatnio określona na aktywnych węzłach oraz kolumny $C$ są
liniowo niezależne. Na urządzeniu wykonujemy faktoryzację Cholesky’ego
i rozwiązujemy układ dla kolumn sztywności. Sprawdzamy status `potrf`
i `potrs` dla macierzy rzeczywistej w $\Gamma$ oraz zespolonej
w pozostałych sektorach. Niedodatni pivot zatrzymuje obliczenia.
Dodatkowe pary węzłów o związanym potencjale wymagają ich uwzględnienia
w $C_\phi$. Oba warianty odrzucają tę kombinację. Sama eliminacja węzłów
Dirichleta lub utożsamienie klas szwu nie realizuje dodatkowego więzu.

Operator potencjału wymaga oddzielnej kontroli względem żądanej
konfiguracji integratora. W rozpatrywanym przykładzie plan statyczny podaje
CG z AMG i tolerancją względną $10^{-12}$. Dla partii prawych stron
operator nieliniowy korzysta z jednej faktoryzacji LU na macierz.
Dla układu rzeczywistego wykonawcą jest `cusolverDnDgetrf_getrs`, dla
zespolonego `cusolverDnZgetrf_getrs`. Przy $Q\ne 0$ wynik Hilla wymienia
oba rozwiązania. Pole orbity pozostaje rzeczywiste w $\Gamma$, a wariacja
pola ma zespoloną fazę Blocha. Przy $Q=0$ obie części zespolonego kierunku
stycznego przechodzą przez ten sam rzeczywisty operator. Dla 25 klas
magnetycznych i 33 faz oznacza to $33(1+2\cdot50)=3333$ rzeczywiste
prawe strony w $\Gamma$. Każdy sektor niezerowy wymaga
$33$ rzeczywistych i $33\cdot50=1650$ zespolonych prawych stron.

Wartość `poisson_requested_policy_honored`
dla takiego planu jest fałszywa. Parametry żądane pozostają w zapisie
`requested_execution`. Porównujemy wynik z oryginalnym równaniem, przed
faktoryzacją. Dla każdej kolumny $P_Q\phi=b$ wymagamy
$\|P_Q\phi-b\|_\infty/\max(\|b\|_\infty,10^{-300}\,\mathrm{A\,m})\leq 10^{-8}$.
Wektor $b$ jest obciążeniem w $\mathrm{A\,m}$, a $\phi$ potencjałem w amperach.
Wynik natywny zachowuje liczbę sprawdzonych kolumn, próg i największy iloraz.
Wpisy ABI GPU v2 przekazują te dane oddzielnie, zachowując układ rekordu
wykonania v1. Licznik rozwiązań liniowych obejmuje każdą taką kolumnę,
każdą prawą stronę rozwiązania z pełną macierzą masy, każdy zakończony
krok rozwiązania układu Newtona i każde zadanie własne
dla jednego obcięcia Hilla.

```{math}
:label: gpu-orbit-hill
\begin{aligned}
 \mathbf g&=\mathbf m\times\mathbf H,\quad
 \delta\mathbf g=\delta\mathbf m\times\mathbf H+\mathbf m\times\delta\mathbf H,\\
 \delta\mathbf F&=-\frac{\gamma_0}{1+\alpha^2}
 [\delta\mathbf g+\alpha(\delta\mathbf m\times\mathbf g+
 \mathbf m\times\delta\mathbf g)]+\delta\mathbf T,\\
 A&=U^\mathsf T D_{\mathbf m}\mathbf F\,U-\omega U^\mathsf T U',\\
 \sum_{k=-K_f}^{K_f} A_{h-k}\mathbf v_k-\mathrm i h\omega\mathbf v_h
 &=\mu\mathbf v_h,\qquad \rho=\exp(2\pi\mu/\omega).
\end{aligned}
```

Weryfikujemy obcięcia $K_f$ i $K_f+1$, błąd pary własnej w oryginalnym
operatorze i obie sąsiednie repliki czasowe. Kierunki tego samego wykładnika
po wyrównaniu przesunięć muszą być liniowo niezależne. Porównujemy całe
podprzestrzenie, gdy kierunki nie są jednoznaczne. Próg grupowania zespolonych
wykładników wynosi $10^{-8}\omega$. Kryterium rozstrzygania znaku wzrostu
pozostaje osobne. Odległość wykładników dzielimy przez $\omega$ również dla
bardzo powolnej precesji. W 2A i 2C weryfikujemy dodatkowo rzeczywistą styczną
fazową $U^\mathsf T\mathbf m'$ w pierwotnym układzie. Nierozdzielona faza
i amplituda wykluczają certyfikację kierunku poprzecznego. Nie wolno usuwać
drugiej niezależnej fazy. W 2B test Goldstone’a nie ma zastosowania.

Na stożku Larmora w okresowej bazie dwa kierunki kołowe w paśmie
zerowym mogą mieć wykładniki $+\mathrm i\omega$ i $-\mathrm i\omega$.
Rzeczywista styczna fazowa z wykładnikiem zerowym zawiera wówczas ich
kombinację w pasmach $+1$ i $-1$. Surowe wektory w rozszerzonej przestrzeni
mają rząd trzy. Po sprowadzeniu do wspólnej repliki pozostają dwa kierunki.
Przesunięcie stycznej do wykładnika $+\mathrm i\omega$ przenosi jej
składowe do pasm 0 i $-2$. Filtr po środku ciężkości harmonicznych jest
odpowiedni przy wyborze reprezentanta, lecz może usunąć potrzebny kierunek
z przestrzeni replik. W tej próbie projekcja na samą składową w paśmie
zerowym pozostawia błąd względny $1/\sqrt{2}$. Podczas testu rzędu
rozszerzamy przesunięte współczynniki zerami i dwukrotnie stosujemy
zmodyfikowaną ortogonalizację Grama i Schmidta.

(gpu-orbit-symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $\mathbf m$ | Zredukowana magnetyzacja | $1$ |
| $t$ | Czas | $\mathrm{s}$ |
| $\theta$ | Faza | $\mathrm{rad}$ |
| $\omega$ | Częstość kątowa orbity | $\mathrm{rad\,s^{-1}}$ |
| $\omega_0$ | Stała skala częstości | $\mathrm{rad\,s^{-1}}$ |
| $\gamma_0$ | Dodatnia stała żyromagnetyczna dla pola H | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\alpha$ | Tłumienie Gilberta | $1$ |
| $\mathbf H$ | Pole całkowite | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_0$ | Pole statyczne wraz z oddziaływaniami wewnętrznymi | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_c$ | Kwadratura kosinusowa | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_s$ | Kwadratura sinusowa | $\mathrm{A\,m^{-1}}$ |
| $\mathbf T$ | Moment prądowy w jawnej postaci LLGS | $\mathrm{s^{-1}}$ |
| $J$ | Podpisana gęstość prądu | $\mathrm{A\,m^{-2}}$ |
| $\mathbf F$ | Pełna prędkość z równania ruchu | $\mathrm{s^{-1}}$ |
| $\mathbf q$ | Współrzędne w mapie Lamberta | $1$ |
| $s$ | Czynnik poprzeczny mapy | $1$ |
| $E$ | Para ortonormalnych wektorów stycznych do bieguna | $1$ |
| $\mathbf m_0$ | Ustalony biegun mapy | $1$ |
| $D$ | Jakobian mapy | $1$ |
| $b_h$ | Rzeczywista funkcja bazowa | $1$ |
| $h$ | Indeks harmonicznej lub funkcji bazowej | $1$ |
| $\mathbf r$ | Bezwymiarowe residuum punktowe właściwego reżimu | $1$ |
| $\mathbf R_h$ | Współczynnik rzutu residuum | $1$ |
| $S$ | Obrót w płaszczyźnie o kąt prosty | $1$ |
| $\nu$ | Dodatkowa niewiadoma fazowa 2A | $1$ |
| $j$ | Indeks aktywnego spinu | $1$ |
| $i$ | Indeks węzła albo spinu w sumie | $1$ |
| $w_j$ | Znormalizowana waga spinu | $1$ |
| $a_j$ | Waga działania spinu | $\mathrm{J\,s}$ |
| $\mathbf q_{*,j}$ | Współrzędne fazowej orbity odniesienia | $1$ |
| $\mathcal I$ | Docelowe działanie | $\mathrm{J\,s}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $M_{s,j}$ | Magnetyzacja nasycenia | $\mathrm{A\,m^{-1}}$ |
| $V_j$ | Objętość węzłowa | $\mathrm{m^3}$ |
| $\mathbf p$ | Zorientowana sieczna | $1$ |
| $W$ | Metryka kontynuacji | $1$ |
| $\mathbf x$ | Stan korektora po skalowaniu | $1$ |
| $\mathbf x_0$ | Poprzednia kotwica | $1$ |
| $\mathbf x_1$ | Bieżąca kotwica | $1$ |
| $\Delta l$ | Krok pseudołuku | $1$ |
| $P_J$ | Średnia moc dostarczona przez prąd | $\mathrm{W}$ |
| $P_\alpha$ | Średnia moc tracona przez tłumienie | $\mathrm{W}$ |
| $\mathbf Q$ | Wektor Blocha perturbacji | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf r_i$ | Położenie węzła | $\mathrm{m}$ |
| $r(i)$ | Reprezentant klasy węzła | $1$ |
| $C$ | Rozwinięcie magnetyzacji z klas periodycznych | $1$ |
| $C_\phi$ | Rozwinięcie potencjału z klas swobodnych | $1$ |
| $M$ | Masa magnetyczna ważona magnetyzacją nasycenia | $\mathrm{A\,m^2}$ |
| $K$ | Sztywność z materiałowym współczynnikiem wymiany | $\mathrm{J}$ |
| $P$ | Sztywność skalarnego potencjału | $\mathrm{m}$ |
| $B$ | Operator obciążenia równania Poissona | $\mathrm{A\,m}$ |
| $W_m$ | Skupiona masa magnetyczna klas | $\mathrm{A\,m^2}$ |
| $\delta\mathbf H_{\rm ex}$ | Przyrost pola wymiany | $\mathrm{A\,m^{-1}}$ |
| $\delta\mathbf H_{\rm d}$ | Przyrost pola demagnetyzacyjnego | $\mathrm{A\,m^{-1}}$ |
| $\mathbf g$ | Iloczyn wektorowy magnetyzacji i pola | $\mathrm{A\,m^{-1}}$ |
| $U$ | Okresowy reper styczny | $1$ |
| $A$ | Generator w ruchomej bazie | $\mathrm{s^{-1}}$ |
| $k$ | Indeks harmonicznej w splotach | $1$ |
| $K_f$ | Obcięcie harmoniczne Hilla | $1$ |
| $\mathbf v_h$ | Harmoniczna stycznego wektora Floqueta | $1$ |
| $\mu$ | Wykładnik Floqueta | $\mathrm{s^{-1}}$ |
| $\rho$ | Mnożnik Floqueta | $1$ |
| $\mathrm i$ | Jednostka urojona | $1$ |
| $\langle\cdot\rangle$ | Średnia po fazie, zachowuje jednostkę argumentu | $1$ |
| $\delta$ | Wariacja przy ustalonym prądzie i fazie, zachowuje jednostkę argumentu | $1$ |
| $\dagger$ | Sprzężenie hermitowskie, zachowuje jednostkę argumentu | $1$ |

Indeks dolny na polu lub materiale oznacza wartość w węźle. Indeks $Q$ oznacza działanie w sektorze Blocha, z zachowaniem jednostek macierzy pierwotnej. Transpozycja i zmiana indeksu harmonicznego nie zmieniają jednostek.

(gpu-orbit-assumptions-and-validity)=
## Założenia i zakres

| Realizacja | Zadanie i dowód |
| --- | --- |
| FEM CPU | Wzorzec MFEM i PETSc/SLEPc z własnymi bramkami walidacji. Pozostaje domyślną realizacją dla urządzenia `auto`. |
| FEM GPU | Pojedyncze urządzenie, FP64, `strict`, jawne HBM-S2 P1 dla 2A, 2B i 2C oraz odpowiadający im operator Hilla. Każda konfiguracja wymaga osobnego dowodu wykonania. |
| FDM CPU | Poza kontraktem. Nie ma siatki MFEM, mas i odwzorowania klas P1. |
| FDM GPU | Poza kontraktem. Operatory przestrzenne CUDA FDM mają inny nośnik i dyskretyzację. |

Wymagamy dodatnich mas aktywnych węzłów i spójnych danych na szwach.
2A oznacza skończoną domenę, brak tłumienia i momentu prądowego.
W 2B tłumienie jest nieujemne i dodatnie w przynajmniej jednym węźle.
Dopuszczamy jednorodny RF i skończony układ lub komórkę z pełną orbitą
w $\Gamma$. W 2C wymagamy skończonego układu z jednym źródłem stałym
CPP v2 albo SOT v1 i sektora $\mathbf Q=0$. Wariant periodyczny 2B
z demagnetyzacją wymaga jednorodnego materiału magnetycznego, powietrza
i zewnętrznego jednorodnego warunku Dirichleta. Nie istnieje w tym zakresie
dopuszczenie GPU dla TW-Bloch-S2, dyspersyjnego NEP ani skojarzonej mechaniki.

(gpu-orbit-python-api)=
## Python i znaczenie parametrów

Skrypt 2A pokazuje pełny przepływ dla pola 18 mT. Częstość Larmora służy
do zbudowania niedokładnego przybliżenia i porównania po rozwiązaniu.
Korektor nie otrzymuje wzoru analitycznego. Kolejność komórek odpowiada
`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`.
Zapis próbek i widma należy do zadeklarowanych etapów.

```python
"""Strict double-precision FEM GPU Larmor orbit and Floquet stability example."""

import math

import fullmag as fm

# %% Small FEM P1 model with an exact conservative Larmor orbit.
study = fm.study("fem_floquet_larmor_stability_gpu")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(20e-9, 20e-9, 20e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=20e-9)
body = study.geometry(fm.Box(8e-9, 8e-9, 8e-9), name="macrospin_cube")
body.Ms = 8.0e5
body.Aex = 1.3e-11
body.alpha = 0.0
body.m = fm.texture.uniform(0.0, 0.0, 1.0)
body.mesh(maximum_element_size=8e-9, order=1)
study.disable_demag()
study.exchange()
bias_t = 0.018
study.b_ext(0.0, 0.0, bias_t)
study.build_domain_mesh()

# %% Solve the full periodic orbit, then certify its neutral multiplier.
omega = fm.LLG().gamma * bias_t / (4.0e-7 * math.pi)
study.stages.add_nonlinear_dispersion(
    stage_id="larmor_orbit",
    seed_angle_rad=0.65,
    frequency_seed_rad_s=0.98 * omega,
    harmonics=1,
    output_phase_count=24,
)
study.stages.add_floquet_stability(
    stage_id="larmor_stability",
    orbit_stage_id="larmor_orbit",
    hill_harmonics=3,
    num_exponents=2,
)
```

Przedrostki 2A, 2B, 2C i 3 w tabeli odpowiadają metodom `study.stages.add_nonlinear_dispersion`,
`add_nonlinear_frequency_response`, `add_nonlinear_auto_oscillator` i `add_floquet_stability`.
Pola materiałowe i SI zachowują semantykę not 0842, 0843, 0849 i 0844.
Rozszerzenie wyboru urządzenia nie dodaje drugiego konstruktora ani metody użytkownika.

| Python | Typ | Domyślnie | SI | Walidacja | Znaczenie | Zakres | ProblemIR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `study.engine` | str | auto | $1$ | fem | Rodzina solvera | FEM P1 | `backend_policy.requested_backend` |
| `study.device` | str | auto | $1$ | gpu lub cpu albo auto | Intencja urządzenia | FEM P1 | `problem_meta.runtime_metadata.runtime_selection.device` |
| `study.device.precision` | str | double | $1$ | double | Precyzja wykonania | FEM P1 | `backend_policy.execution_precision` |
| `study.mode` | str | strict | $1$ | strict dla GPU | Polityka wykonania | FEM P1 | `problem_meta.runtime_metadata.runtime_selection.execution_mode` |
| `stage_id` | str lub None | None | $1$ | Unikalny identyfikator lub automatyczny | Nazwa etapu w grafie | FEM P1 | `stages[].stage_id` |
| `2A.seed_angle_rad` | float | wymagany | $\mathrm{rad}$ | W przedziale $(0,\pi)$ | Kąt startowego stożka | FEM P1 FP64 | `study.seed_angle_rad` |
| `2A.frequency_seed_rad_s` | float | wymagany | $\mathrm{rad\,s^{-1}}$ | Dodatnia, skończona | Częstość startowego stożka | FEM P1 FP64 | `study.frequency_seed_rad_s` |
| `2A.action_target_j_s` | float lub None | działanie stożka | $\mathrm{J\,s}$ | Dodatnie, skończone | Działanie docelowe orbity | FEM P1 FP64 | `study.action_target_j_s` |
| `2A.harmonics` | int | 8 | $1$ | Co najmniej jeden | Rząd obcięcia współrzędnych kanonicznych | FEM P1 FP64 | `study.harmonics` |
| `2A.phase_samples` | int lub None | max(8K+1, 64) | $1$ | Co najmniej $4K+1$ | Liczba faz projekcji | FEM P1 FP64 | `study.phase_samples` |
| `2A.validation_samples` | int lub None | 2M+1 | $1$ | Co najmniej $2M+1$ dla $M$ faz projekcji | Liczba faz niezależnej kontroli LLG | FEM P1 FP64 | `study.validation_samples` |
| `2A.output_phase_count` | int | 64 | $1$ | Co najmniej $2K+1$ | Liczba zapisywanych faz cyklu | FEM P1 FP64 | `study.output_phase_count` |
| `2A.llg_residual_rtol` | float | 1e-8 | $1$ | W przedziale $(0,1)$ | Próg względnego pełnego residuum | FEM P1 FP64 | `study.llg_residual_rtol` |
| `2A.waveguide` | WaveguideOrbit lub None | None | $\mathrm{m},\ \mathrm{rad\,m^{-1}},\ \mathrm{J\,s\,m^{-1}}$ | Przekrój P1 i prawoskrętny układ, wektor falowy równoległy do osi, magnetyzacja referencyjna zgodna z siatką | Orbita fali biegnącej przy ustalonym $k$ | FEM CPU | `study.waveguide` |
| `2B.method` | Literal["hbm_s2"] | "hbm_s2" | $1$ | Jedyna dozwolona wartość to `"hbm_s2"` | Metoda bilansu harmonicznych we współrzędnych sferycznych | FEM P1 FP64 | `study.method` |
| `2B.frequency_start_hz, frequency_stop_hz` | float | wymagane | $\mathrm{Hz}$ | Skończone, dodatnie, różne, także $2\pi f$ musi być skończone, kolejność wyznacza kierunek gałęzi | Zakres częstotliwości i kierunek śledzenia gałęzi | FEM P1 FP64 | `study.driven_response.{frequency_start_hz,frequency_stop_hz}` |
| `2B.excitation_field_a_per_m` | tuple[float,float,float] | wymagane | $\mathrm{A\,m^{-1}}$ | Skończone składowe, razem z wektorem sinusowym pole nie może być zerowe | Kosinusowy wektor pola RF w osiach laboratoryjnych | FEM P1 FP64 | `study.driven_response.excitation_field_a_per_m` |
| `2B.excitation_quadrature_field_a_per_m` | tuple[float,float,float] \| None | None (normalizowane do (0,0,0)) | $\mathrm{A\,m^{-1}}$ | Skończone składowe | Sinusowy wektor RF, razem z kosinusem definiuje polaryzację | FEM P1 FP64 | `study.driven_response.excitation_quadrature_field_a_per_m` |
| `2B.excitation_phase_rad` | float | 0.0 | $\mathrm{rad}$ | Skończona wartość | Wspólne przesunięcie fazy obu kwadratur RF | FEM P1 FP64 | `study.driven_response.excitation_phase_rad` |
| `2B.continuation` | fm.PalcContinuationPolicy \| Mapping[str, object] \| None | `None` (polityka domyślna) | $1$ | `0 < min_arc_step <= initial_arc_step <= max_arc_step <= 2`, `max_steps` 1–10000, `newton_rtol` $(0,1)$, iteracje 1–200 | Predyktor-korektor PALC | FEM P1 FP64 | `study.driven_response.continuation` |
| `2B.continuation.initial_arc_step, min_arc_step, max_arc_step` | float | `0.01`, `1e-5`, `0.05` | $1$ | Skończone, spełniają wspólny porządek i górny limit 2 | Początkowa, minimalna i maksymalna długość łuku | FEM P1 FP64 | `study.driven_response.continuation.*` |
| `2B.continuation.max_steps` | int | 160 | $1$ | Liczba całkowita 1–10000 | Górna granica zaakceptowanych kroków kontynuacji | FEM P1 FP64 | `study.driven_response.continuation.max_steps` |
| `2B.continuation.newton_rtol` | float | 1e-10 | $1$ | Skończone w $(0,1)$ | Względna tolerancja korektora Newtona | FEM P1 FP64 | `study.driven_response.continuation.newton_rtol` |
| `2B.continuation.max_newton_iterations` | int | 20 | $1$ | Liczba całkowita 1–200 | Limit iteracji korektora | FEM P1 FP64 | `study.driven_response.continuation.max_newton_iterations` |
| `2B.harmonics` | int | 5 | $1$ | Dodatnia liczba całkowita wspierana przez solver | Najwyższy rząd współczynników harmonicznych | FEM P1 FP64 | `study.harmonics` |
| `2B.phase_samples` | int \| None | `None` (domyślnie $\max(8K+1,64)$) | $1$ | Co najmniej $4K+1$ | Siatka fazowa projekcji harmonicznej | FEM P1 FP64 | `study.phase_samples` |
| `2B.validation_samples` | int \| None | `None` (domyślnie $2M_t+1$) | $1$ | Gęsta niezależna siatka, co najmniej $2M_t+1$ z przesunięciem fazy | Niezależny audyt pełnego LLG | FEM P1 FP64 | `study.validation_samples` |
| `2B.output_phase_count` | int | 64 | $1$ | Co najmniej $2K+1$ | Liczba faz zapisywanych dla orbity każdego zaakceptowanego punktu | FEM P1 FP64 | `study.output_phase_count` |
| `2B.llg_residual_rtol` | float | 1e-8 | $1$ | Skończone w $(0,1)$ | Próg certyfikacji względnego pełnego residuum LLG | FEM P1 FP64 | `study.llg_residual_rtol` |
| `2C.seed_angle_rad` | float | wymagany | $\mathrm{rad}$ | Kąt skończony w $(0,\pi)$. | Kąt stożka startowego pierwszej kotwicy. | FEM P1 FP64 | `study.seed_angle_rad` |
| `2C.frequency_seed_rad_s` | float | wymagany | $\mathrm{rad\,s^{-1}}$ | Wartość skończona i dodatnia. | Przybliżona częstość kątowa pierwszej kotwicy. Solver dobiera częstość orbity. | FEM P1 FP64 | `study.frequency_seed_rad_s` |
| `2C.current_density_a_per_m2` | float | wymagany | $\mathrm{A\,m^{-2}}$ | Skończona, niezerowa i zgodna z wybranym źródłem momentu. | Gęstość prądu stałego ze znakiem w pierwszej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.current_density_a_per_m2` |
| `2C.power_balance_rtol` | float | 1e-6 | $1$ | Wartość skończona w $(0,1)$. | Górna granica względnego niezbilansowania mocy. | FEM P1 FP64 | `study.auto_oscillator.power_balance_rtol` |
| `2C.second_current_density_a_per_m2` | float lub None | None | $\mathrm{A\,m^{-2}}$ | Skończona, niezerowa, inna niż pierwsza, o tym samym znaku. | Gęstość prądu w drugiej, niezależnej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.second_current_density_a_per_m2` |
| `2C.second_seed_angle_rad` | float lub None | None | $\mathrm{rad}$ | Kąt skończony w $(0,\pi)$. | Kąt startowy drugiej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.second_seed_angle_rad` |
| `2C.second_frequency_seed_rad_s` | float lub None | None | $\mathrm{rad\,s^{-1}}$ | Wartość skończona i dodatnia. | Przybliżona częstość kątowa drugiej kotwicy. | FEM P1 FP64 | `study.auto_oscillator.second_frequency_seed_rad_s` |
| `2C.continuation` | PalcContinuationPolicy lub Mapping lub None | None | $1$ | Wymaga kompletu parametrów drugiej kotwicy i poprawnych granic kroków. | Korektor pseudołukowy i sterowanie krokiem. | FEM P1 FP64 | `study.auto_oscillator.continuation` |
| `2C.harmonics` | int | 8 | $1$ | Liczba całkowita $K\geq 1$. | Liczba zachowanych harmonicznych dodatnich współrzędnych na sferze. | FEM P1 FP64 | `study.harmonics` |
| `2C.phase_samples` | int lub None | None | $1$ | $M\geq 4K+1$. Domyślnie $\max(8K+1,64)$. | Liczba faz projekcji harmonicznej. | FEM P1 FP64 | `study.phase_samples` |
| `2C.validation_samples` | int lub None | None | $1$ | Co najmniej $2M+1$, domyślnie $2M+1$. | Liczba niezależnych próbek do sprawdzenia pełnego LLGS. | FEM P1 FP64 | `study.validation_samples` |
| `2C.output_phase_count` | int | 64 | $1$ | Co najmniej $2K+1$. | Liczba zapisanych równomiernych faz bez powtórzenia początku okresu. | FEM P1 FP64 | `study.output_phase_count` |
| `2C.llg_residual_rtol` | float | 1e-8 | $1$ | Wartość skończona w $(0,1)$. | Próg względnego residuum pełnego trójskładowego LLGS. | FEM P1 FP64 | `study.llg_residual_rtol` |
| `3.orbit_stage_id` | str | wymagany | $1$ | Niepusty identyfikator wcześniejszego etapu HBM 2A, 2B, 2C albo TW-Bloch-S2 2A. | Źródło okresowego stanu FEM. Dla 2B natywny runner ponownie wiąże obie kwadratury RF, skrót parametrów fizycznych, właściwą siatkę MeshIR i `periodic_mesh_certificate_v6`. | FEM P1 FP64 | `study.orbit_stage_id` |
| `3.arc_step_selector` | str \| Sequence[int] | last | $1$ | last, all albo rosnąca lista indeksów FRC lub gałęzi prądowej 2C. | Wybór punktów z kontynuacji PALC. | FEM P1 FP64 | `study.arc_step_selector` |
| `3.modulation_q_grid` | Sequence[Sequence[float]] | [(0, 0, 0)] | $\mathrm{rad\,m^{-1}}$ | Wektory muszą być skończone i różne. W falowodzie 2A TW każdy wektor jest osiowy. W skończonym HBM jedynym sektorem jest Q=0. W periodycznym 2B wektor leży w przestrzeni translacji komórki P1. | Sektor zaburzenia wykorzystuje pełną transformację węzłową $C(Q)$. W 2B Q pozostaje stałe dla wszystkich harmonicznych czasowych. | FEM P1 FP64 | `study.modulation_q_grid` |
| `3.hill_harmonics` | int \| None | None | $1$ | 1..31, co najmniej rząd źródła, ograniczenie pamięci FEM. | Obcięcie szeregu Floqueta. | FEM P1 FP64 | `study.hill_harmonics` |
| `3.num_exponents` | int | 12 | $1$ | 1..256 i najwyżej rozmiar przestrzeni stycznej. | Liczba wiodących wykładników. | FEM P1 FP64 | `study.num_exponents` |
| `3.goldstone_multiplier_tol` | float | 1e-06 | $1$ | (0, 1e-2]. | Tolerancja neutralnego mnożnika dla autonomicznych 2A i 2C przy Q=0. Wymuszona 2B nigdy nie żąda mnożnika Goldstone’a, także w Γ. | FEM P1 FP64 | `study.goldstone_multiplier_tol` |

(gpu-orbit-problem-ir)=
## ProblemIR

Poniżej podano serializację obu pól `study` z `to_ir(include_geometry_assets=False)`
oraz wspólny fragment `problem_meta.runtime_metadata.runtime_selection`.
Identyfikatory etapów należą do otaczającego je grafu. `backend_policy.requested_backend`
zachowuje `fem`, `execution_precision` zachowuje `double`. Dla metody HBM
bez falowodu dopuszczalne jest pominięcie `orbit_method` w etapie analizy.

```json
[
  {
    "kind": "nonlinear_dispersion",
    "dynamics": {
      "kind": "llg",
      "gyromagnetic_ratio": 221100.0,
      "integrator": "auto",
      "fixed_timestep": null
    },
    "method": "hbm_s2",
    "regime": "conservative_nnm",
    "seed_angle_rad": 0.65,
    "frequency_seed_rad_s": 3103683728.333913,
    "harmonics": 1,
    "output_phase_count": 24,
    "llg_residual_rtol": 1e-08,
    "sampling": {
      "outputs": []
    }
  },
  {
    "kind": "floquet_stability",
    "dynamics": {
      "kind": "llg",
      "gyromagnetic_ratio": 221100.0,
      "integrator": "auto",
      "fixed_timestep": null
    },
    "orbit_stage_id": "larmor_orbit",
    "arc_step_selector": "last",
    "modulation_q_grid": [
      [
        0.0,
        0.0,
        0.0
      ]
    ],
    "hill_harmonics": 3,
    "num_exponents": 2,
    "goldstone_multiplier_tol": 1e-06,
    "sampling": {
      "outputs": []
    }
  },
  {
    "backend": "fem",
    "device": "gpu",
    "gpu_count": 1,
    "device_index": null,
    "cpu_threads": null,
    "execution_mode": "strict",
    "execution_precision": "double",
    "parallel_execution": {
      "mode": "serial",
      "max_cpu_percent": 90.0,
      "max_memory_percent": 80.0,
      "memory_reserve_bytes": 1073741824,
      "max_workers": null,
      "threads_per_worker": 1
    }
  }
]
```

(gpu-orbit-round-trip-and-failure-semantics)=
## Odtwarzanie i odmowy

**Requested intent** obejmuje metodę, parametry SI, kolejność i identyfikatory
etapów, indeksy łuku, wektory ze znakiem, urządzenie, precyzję i tryb.
Eksport do edytowalnego skryptu zachowuje te pola.
**Resolved execution** opisuje faktyczny silnik, identyfikator urządzenia i ABI,
zachowując powiązanie ze źródłową orbitą, jej planem i siatką.
**Validation errors** obejmują błędne liczby próbek, utratę normy, zmianę
materiału na szwie, niespójny prąd, nieskończone dane lub niezbieżny wynik.
**Unsupported combinations** obejmują wymuszone GPU bez obsługi danego etapu,
niewłaściwy operator pola i brak CUDA. Odmowa musi poprzedzić uruchomienie
nieobsługiwanego etapu. Wynik CPU nie jest dopuszczalny w jego miejsce.

W 2B i 2C atrybuty `.zattrs` oraz manifesty punktów pochodzą z okresu
przed zakończeniem obliczeń gałęzi. Zachowują pełną tożsamość modelu,
planu, etapu i urządzenia z tego okresu. Dopiero zamknięta gałąź GPU ma
obowiązkowe potwierdzenie `provenance.execution` w
`frc_manifest.json` lub `auto_oscillator_manifest.json`.
Walidator porównuje wcześniejsze rekordy
z tym samym opisem po wyłączeniu wyłącznie tego końcowego pola z wzorca.
Kopia potwierdzenia w punkcie, modyfikacja metadanych i podmiana
pojedynczej próbki magnetyzacji powodują odmowę.

(gpu-orbit-discrete-realization)=
## Realizacja dyskretna

Pełny układ HBM ma dwie niewiadome na aktywny spin i każdą rzeczywistą
funkcję Fouriera, powiększone o potrzebne skalarne więzy.
Kwadratura projekcji obejmuje co najmniej cztery próbki na najwyższą
harmoniczną i jedną dodatkową próbkę. Oddzielna siatka walidacji jest
ponad dwukrotnie gęstsza. Relacja ta nie gwarantuje braku aliasingu
dla nieliniowej mapy sferycznej. Zbieżność należy sprawdzać także przy
zwiększeniu liczby harmonicznych. Zbliżenie się do antypody wymaga
zmiany mapy albo odmowy.

Korektor gęsty jest przewidziany dla małych siatek walidacyjnych.
Dla wszystkich faz naraz obliczamy pole i kierunkową pochodną pola
dla wielu prawych stron. Zmienna lokalna węzła ma tylko dwie składowe
na fazę. Jej zmiana wpływa przez wymianę i potencjał również na inne węzły.
Rzut z powrotem do współczynników Fouriera uwzględnia zmianę mapy i jej
pochodnej. Korektor na urządzeniu używa faktoryzacji z wyborem elementu
głównego, kontroli skończoności i skracania kroku. Przekroczenie budżetu
pamięci nie upoważnia do ukrytego rozwiązania na hoście.

Dla większych problemów działanie jakobianu na pojedynczy kierunek
zastępuje przechowywanie wszystkich jego kolumn. Koszt pamięci wektorów
rośnie wtedy liniowo z liczbą współczynników przy stałym rozmiarze
podprzestrzeni. Przybliżeniem blokowym może być zamrożony operator
na każdą harmoniczną z osobnym małym dopełnieniem Schura dla więzów.
W pobliżu rezonansu lub punktu zwrotnego wymaga porównania prawdziwych
residuów i iteracji z korektorem bez przybliżenia. Samo działanie pola
na wielu kierunkach nie kwalifikuje solvera Kryłowa.

Próba CPU na zapisanym stożku 2A porównuje GMRES(32) dla tego samego
niejednorodnego wektora prawej strony (ziarno 785, pięć cykli, tolerancja
względna $10^{-9}$). Iloczyn jakobianu i wektora korzysta z rzadkiej
sztywności P1 oraz różniczkowania w fazie. W przybliżeniu blokowym
zastępujemy $D^\mathsf{T}D$ średnią po pełnym obrocie. Dwa więzy
i odpowiadające im kolumny zachowujemy dokładnie w pierwszej harmonicznej.
Wariant diagonalny pozostawia tylko przekątną przestrzennego operatora
wymiany. Wariant pełny zachowuje sprzężenia przestrzenne. Każdy blok
rozwiązujemy gęstą faktoryzacją LU. Sprawdzamy pochodną względem centralnej
różnicy pełnego residuum oraz liczymy normę rzeczywistego błędu równania
liniowego po odwróceniu preconditionera. Jednorodność precesji jest
założeniem tej próby. Wynik nie określa zbieżności dla orbit 2B lub 2C.

### Próba macierzowo swobodna dla 2B z demagnetyzacją

Dla przyjętej orbity RF przy 13,9 GHz odtwarzamy z próbek źródłowych
współrzędne Lamberta $q=(m_x,m_y)/\sqrt{(1+m_z)/2}$. Zaczynamy
od rzutowania na rzeczywiste funkcje $1,\sqrt{2}\cos(k\theta)$
i $\sqrt{2}\sin(k\theta)$ dla $1\le k\le K$. Znormalizowana reszta
w każdej fazie ma postać $D^\mathsf{T}r$, gdzie $D=\partial m/\partial q$,
$v=Dq'$ oraz

$$
 r=v-\alpha\,m\times v+\frac{\gamma_0}{\omega}m\times(H_{\rm RF}+H_0+A m).
$$

Iloczyn z kierunkiem $u$ wyznaczamy stosując kolejno
$\delta m=Du$, $\delta v=(\delta D)q'+Du'$ i $\delta H=A\,\delta m$.
Uwzględniamy także $(\delta D)^\mathsf{T}r$. W tym doświadczeniu
na CPU operator przestrzenny $A$ otrzymujemy z niezależnego złożenia
P1/P2 dla $\Gamma$. Przechowujemy go w postaci gęstej. Nie składamy
pełnego jakobianu w przestrzeni harmonicznych.

Dla preconditionera przyjmujemy $m=\hat z$, $v=0$ i pomijamy pole
zmienne w czasie. Niech $S$ działa w płaszczyźnie jako $\hat z\times$,
zaś $H_z$ zawiera lokalną składową pola stałego i pola próbki
magnetyzowanej wzdłuż $\hat z$. Dla pary cosinus–sinus zapisanej
jako $u_c-i u_s$ rozwiązujemy układ z macierzą

$$
 B_k=\frac{\gamma_0}{\omega}S\big(A_{xy}-\operatorname{diag}(H_z)\big)
      +ik(I-\alpha S).
$$

Każdą wartość $H_z$ powtarzamy dla dwóch składowych. Badamy pełny $A$
oraz wariant, w którym zarówno operator, jak i $H_z$ pomijają udział
Poissona. Trzeci wariant pomija całe przybliżenie odwrotności.
Właściwy iloczyn jakobianu i wektora zawiera zawsze pełne pole.
Stosujemy GMRES(32) dla tego samego wektora losowego w obrębie każdego
obcięcia, ziarno 793, co najwyżej pięć cykli. Sprawdzamy względne
residuum bez preconditionera i porównujemy pochodną kierunkową
z centralną różnicą pełnego residuum. Ten eksperyment dotyczy korektora
przy ustalonej częstości. Wpływ dodatkowego wiersza PALC przy zagięciu
gałęzi wymaga osobnego badania.

### Układ liniowy w sąsiedztwie minimum prądu CPP

Dla osiowego CPP można odróżnić złe uwarunkowanie przy ustalonym
prądzie od problemu rozwiązania układu PALC. Ten eksperyment używa
współrzędnych $x=(m_z,\varphi)$ wszystkich węzłów w układzie obracającym
się z częstością $\omega$. Ogranicza się do gałęzi zgodnej z tym
obrotem. Zaburzenia mogą zależeć od fazy i od węzła. Jednostki i skale
$\Omega=\omega/\omega_0$ oraz $j=J/J_0$ są takie jak w niezależnej
korekcie minimum. Dla $f$ oznaczającego dwa pierwsze bloki równań
w układzie obracającym się, różniczkujemy

$$
 \mathcal R = f(x,\Omega,j) - \Omega\,\partial_\theta x .
$$

Na badanej orbicie $x$ jest stałe względem fazy.
Iloczyn z jakobianem powstaje przez krok zespolony bez tworzenia
macierzy dla wszystkich harmonicznych. Sekcja $\varphi_1=0$ i
hiperpłaszczyzna prostopadła do znormalizowanej siecznej z próbek
5 i 6 działają na blok stały. Sieczna używa tu normy euklidesowej
w bezwymiarowych współrzędnych diagnostyki. Metryka robocza PALC
w karcie Lamberta pozostaje opisana powyżej.

W bloku stałym porównujemy najmniejsze wartości osobliwe
przy stałym prądzie oraz po dodaniu kolumny prądu i wiersza siecznej.
Przybliżenie odwrotności korzysta z rozkładów LU z próbki 5. Zawiera
pełny blok stały z obydwoma warunkami oraz po jednej macierzy zespolonej
$D_xf-i k\Omega I$ dla $1\le k\le K$. Znak odpowiada reprezentacji
$c_k-i s_k$ rzeczywistych współczynników kosinusa i sinusa.
Testujemy je w próbkach 6, 7 i w niezależnie rozwiązanym minimum.
Dla tych samych prawych stron porównujemy prawdziwe residuum po
GMRES(32) z limitem pięciu cykli. Próbę na CPU należy odróżniać od
korektora CUDA działającego na gęstym jakobianie.

### Pełne widmo 2A dla przykładu Larmora

Wariant `fem_floquet_larmor_full_gpu.py` zachowuje tę samą
geometrię, równania i siatkę. Przy 14 aktywnych węzłach żąda wszystkich
28 mnożników dla obcięć 9 i 10. Ich rozmiary zespolone wynoszą 532 i 588.
Na każdej z 41 faz GPU oblicza jedno pole i 28 analitycznych pochodnych
kierunkowych. CPU dla tej samej liczby kierunków wymagałby 56 próbek
różnicy centralnej i jednej próbki bazowej na fazę. Limit 512 współrzędnych
zespolonych pozostaje po stronie CPU. Dla GPU obowiązują rozmiar tablic,
zakres indeksowania i preflight pamięci urządzenia oraz hosta.

W obracającym się układzie odniesienia pole statyczne kompensuje pochodną
obrotu. Każda wartość własna uogólnionego problemu sztywności wymiany
i diagonalnej masy P1 daje dwie przeciwne polaryzacje. Mnożniki są
eksponentami zespolonymi z fazą równą częstości wymiany pomnożonej przez
okres, z obydwoma znakami. Dopasowanie minimalizuje największą odległość
przy pojedynczym użyciu każdej linii odniesienia. Dla dwóch żądanych modów
sprawdzamy dwie różne pozycje w całym widmie, a dla 28 porównujemy cały
multizbiór. Próba wymaga `--full-spectrum` w `check_fem_2a_larmor.py`
oraz wskazania `--reference-run` na zachowany przypadek CPU.

Dla Larmora opcjonalna kontrola `--check-eigenspaces` korzysta z ramek P1
i odtwarza obie macierze Hilla w równolegle przenoszonej bazie okresowej.
Niezależna baza odniesienia pochodzi z operatora dodatnio półokreślonego w iloczynie skalarnym z masą P1
$S=2A M^{-1}K_\mathrm{P1}/(\mu_0 M_s)$ w jednostkach $\mathrm{A/m}$.
W układzie obracającym się z polem Zeemana równanie wariacji ma postać
$\dot{\delta\mathbf m}=\gamma_0\mathbf m\times S\delta\mathbf m$.
Każdy wektor własny $v$ o wartości $s$ daje polaryzacje
$v(\mathbf e_\varphi\mp i\mathbf m\times\mathbf e_\varphi)/\sqrt2$
z wykładnikami $\pm i\gamma_0 s$, gdzie $\mathbf e_\varphi$ jest
jednostkowym kierunkiem ruchu. Wartości $s$ i wektory obliczamy
z symetrycznego zadania o wagach masowych. W bazie użytej w równaniu
Hilla wyznaczamy współczynniki Fouriera obu polaryzacji.

Szczególny jest jednorodny dublet przy $s=0$. Zawiera kierunek fazy
oraz kierunek zmiany kąta stożka przy tej samej częstości. Obrót bazy
tego dubletu zmienia środki ciężkości energii harmonicznych poszczególnych
wektorów. Dlatego dla tej jednej grupy wybieramy obie linie z surowym
$|\mu|/\omega\le10^{-8}$ i sprawdzamy rząd dwa. Dla pozostałych grup
wystarcza opisane wyżej kryterium położenia środka energii. Sprawdzamy
kąty główne w parach $K,K+1$ oraz między każdym z pasm a rozwiązaniem
P1, włącznie z grupami dwu- i trójwymiarowymi. Nawet przy dwóch
zamówionych liniach wykorzystujemy tu pełne widmo kontrolne. Dodatkowo dla każdego $n=\pm1$ dopasowujemy
bez zwijania częstości $\mu+i n\omega$ do całego widma surowego.
Przesunięcie bazy to wtedy $-n$, gdyż iloczyn
$\exp[(\mu+i n\omega)t]\,\exp(-i n\omega t)$ zachowuje ten sam stan.
Wykładniki i podprzestrzenie obu replik muszą przejść te same kontrole.
Z wyników CLI odczytujemy opublikowane wartości własne. Odpowiadające
im kierunki odtwarzamy niezależnie z próbek orbity.

(gpu-orbit-implementation-mapping)=
## Granice wykonania i pomiary

Host odpowiada za plan, maski i odwzorowanie węzłów, odczyt danych MFEM,
kontrolę kroku, przerwanie i publikację. Macierze, pola, residua, działanie
jakobianu i operator Hilla pozostają na GPU podczas iteracji. Małe redukcje
decydują o zbieżności. Dane wynikowe opuszczają urządzenie w celu
certyfikacji i publikacji. Czas całkowity, przygotowanie, składanie, iteracje
i rozwiązywanie układów mają jednostkę sekundy. Czas rozwiązań może zawierać
się w czasie iteracji. Zliczamy bajty jawnych transferów w każdym kierunku
i szczyt buforów roboczych. Ten ostatni nie obejmuje wewnętrznych alokacji
bibliotek ani stałego stanu CUDA. Dlatego osobno mierzymy szczyt VRAM.
Konieczne są zgodne źródła, biblioteka, urządzenie, licznik zakończonych
kerneli i zerowa liczba przejść na CPU.

Korektor rozwiązujemy w FP64 funkcjami `cusolverDnDgetrf` i `cusolverDnDgetrs`.
Dwóm kierunkom w każdym węźle odpowiadają dwie kolumny pochodnej na każdej
fazie. Mnożenie przez wartości funkcji bazy i ich pochodnych daje pozostałe
kolumny w dziedzinie Fouriera. Przyjęcie kroku wymaga spadku normy maksimum
residuum lub osiągnięcia zadanej tolerancji. W 2A składowe gradientu działania
obliczamy w bazie ortonormalnej za pomocą tożsamości Parsevala. Działanie
sprawdzamy niezależnie w dziedzinie czasu z przesunięciem o 0,37 kroku walidacji.

Dla niesymetrycznej macierzy Hilla wywołujemy `cusolverDnXgeev` w zespolonej
podwójnej precyzji. [Dokumentacja NVIDIA](https://docs.nvidia.com/cuda/cusolver/index.html#cusolverdnxgeev)
opisuje algorytm hybrydowy z przestrzenią roboczą na hoście i urządzeniu.
Ta część wykorzystuje CPU także przy poprawnej realizacji GPU. Przydział
pamięci oraz transfery wewnętrzne biblioteki nie wchodzą do licznika
jawnych kopii. W celu ich pomiaru opcjonalny ślad CUPTI w CLI zapisuje
aktywność całego etapu, w tym inicjalizację kontekstu. Weryfikacja obejmuje
skrót pliku, identyfikatory sesji i etapu oraz statystyki brakujących rekordów.
Ślad przycięty limitem rozmiaru lub czasu pozwala opisać wyłącznie próbkę.
Czasy bez profilera i z włączonym zbieraniem zdarzeń rozpatrujemy oddzielnie.

Pierwsze sesje 2A z limitem 256 MiB rejestrowały także wywołania API hosta.
Dla długich serii punkty wejścia śladu urządzenia ograniczają rejestrowane
rodzaje zdarzeń do kerneli, kopii, inicjalizacji i alokacji pamięci.
Limit etapu wynosi 512 MiB i 120 s. Kontrola odrzuca utratę rekordów,
przekroczenie budżetu, niespójny identyfikator karty oraz brak kerneli
właściwych dla danego etapu. Porównujemy również SHA-256 źródłowego
manifestu orbity i parametrów fizyki z zapisem analizy Hilla.

Ślad każdej próby powstaje w katalogu właściwego etapu. Porównujemy liczbę
wywołań kerneli przestrzeni `fullmag::fem::nonlinear::gpu` ze sprzętowym
licznikiem zapisanym w wyniku. Kopie obejmują cały etap oraz operacje bibliotek,
w tym zwracane wyniki. Szczyt nowych alokacji urządzenia wyznaczamy z ich
czasów utworzenia i zwolnienia, rozróżniając kontekst oraz adres. Wykluczamy
pamięć hosta i zarządzaną. Wynik nie obejmuje rezerwacji sprzed początku
śladu. Próbki zajętości zewnętrznej całej karty zawierają także pozostałe
procesy, a pomiędzy próbkami mogą wystąpić krótsze maksima.

Kolejne kompilacje w tej samej grupie DEV mogą zachować identyfikator
kontenera. W pliku `.cli.json` pole `attempt` wskazuje uruchomienie grupy,
a `runtime.attempt` i `runtime.phase` identyfikują ostatnią zweryfikowaną
publikację pakietu. Dla zapisywanej sesji porównujemy skróty SHA-256
potwierdzenia budowy i programu CLI oraz dołączonej biblioteki FEM
przed i po wywołaniu. Ślad nieliniowego FEM wymaga tej biblioteki.
Wynik końcowej kontroli zapisuje `runtime_verified_after`.
Identyfikator commita i skrót źródeł odnoszą się do publikacji pakietu.
Zestawiamy je z prefiksami w wersji Fullmaga zapisanej w Zarr, która
zawiera skrót źródeł przy lokalnych zmianach. Starsze sesje bez `runtime`
wymagają osobnego dowodu identyfikacji pakietu. W każdym pomiarze
kwalifikującym dodatkowo sprawdzamy ścieżkę rozwiązania zależności
`libfullmag_fem.so` przez linker dynamiczny i skrót wskazanego pliku.

Po uruchomieniu grupy DEV sesję profilowaną 2A można odtworzyć w jej
worktree. Zmienna `port` wskazuje port grupy, a `group` nową nazwę próby
w jej katalogu danych użytkownika. Polecenie kończy się błędem przy kolizji.
W próbie czasowej wybieramy inną nazwę i ostatni argument `false`.
Zmienna `result` oznacza ścieżkę do Zarr próby profilowanej obok zapisanego
skryptu i rekordu CLI.

```sh
just docker-dev-mpi-script 1 examples/fem_floquet_larmor_stability_gpu.py "$PWD" "$port" "$group" true
python3 -B examples/validation/check_fem_nonlinear_cuda_trace.py "$result"
OPENBLAS_NUM_THREADS=1 python3 -B examples/validation/analyze_fem_2a_preconditioner.py "$result"
```

(gpu-orbit-validation)=
## Próby rozstrzygające

1. Dla 2A porównać działanie i częstość, pełny defekt, kierunek fazy,
   mnożniki i ich krotności. Zmienić początek czasu, kąt, działanie,
   pole i stosunek częstości wymiany do precesji na czworościanie P1.
2. Dla 2B porównać rozwiązania przy obu kwadraturach i kierunek łuku.
   Przy 13,9 GHz i okresie 40 nm sprawdzić punkt zero w czterech sektorach
   z osobnym składaniem P2 i całkowaniem monodromii. Wymagać wszystkich
   24 dopasowań, odrzucić złą fazę, krotność i skalę pola 0, −1 lub 2.
   Przy zmianie jednostki czasu od 0,001 do $10^9$ na sekundę odrzucić
   jeden mod przeciwnej polaryzacji i sprawdzić odległość
   $2{,}99880048\cdot10^{-6}$ dla dwóch kierunków.
3. Dla 2C sprawdzić 22 przyjęte orbity CPP i SOT, styczność, składowe
   LLGS, domknięcie, moc i osobne widmo każdego punktu. Zmiana
   stabilności między próbkami 6 i 7 jest przedziałem na łuku.
   Położenie minimum z równania osobliwego jakobianu wymaga oddzielnego
   obliczenia. Sprawdzić również dwa niezależne oscylatory i zlanie kierunków.
4. Sprawdzić tożsamość każdego wykonawcy i odrzucenie artefaktu CPU
   przy żądanym GPU. Wyraźnie oddzielić kwalifikację wydania, wykonanie
   CLI, pomiar fizyczny i regresje źródeł.

### Początek rampy RF w komórce z powietrzem

Sprawdzamy pierwszą iterację z zerowym RF przed kontynuacją w 13,9 GHz.
Jednorodny stan $+\mathbf e_z$ nie jest równowagą tej siatki.
W 25 niezależnych węzłach niezależne złożenie P1/P2 daje
$\max|H_x|=825{,}855334224\ \mathrm{A/m}$,
$\max|H_y|=17085{,}326283632\ \mathrm{A/m}$ i przedział
$H_z\in[187394{,}48864621,\ 203725{,}33096905]\ \mathrm{A/m}$.
Uwzględniamy pole stałe $0{,}32/\mu_0$ w kierunku $z$.
Dla $K=3$ i 17 faz początkowe równania dzielone przez $\omega$
mają $\|r\|_2=0{,}115453091235476$ i $\|r\|_\infty=0{,}04325311112725$.

Aby otrzymać niezależny wzorzec jakobianu, niech $P$ wstawia współrzędne
$x,y$ do wektora trójskładowego w każdym węźle, $[a]_\times b=a\times b$,
$A$ będzie macierzą pola od wymiany i demagnetyzacji w $\Gamma$,
a $D_\theta$ oznacza pochodną w rzeczywistej bazie Fouriera. Przy
$\mathbf m=\mathbf e_z$ styczna płaszczyzna jest pozioma. Pochodna
rzutu działa wtedy na wektor styczny i znika. Otrzymujemy

$$
 J_0=I_7\otimes\left[\frac{\gamma_0}{\omega}
 P^\mathsf T\left([\mathbf m]_\times A-[\mathbf H]_\times\right)P\right]
 +D_\theta\otimes\left[P^\mathsf T
 \left(I-\alpha[\mathbf m]_\times\right)P\right].
$$

Dla macierzy $350\times350$ otrzymujemy $\|J_0\|_F=408{,}421594011129$
i $\max|J_{0,ij}|=33{,}50372092472$. Równanie $J_0\,\Delta q=-r$
daje największą składową stałą $0{,}002578285870124$ i zerowe składowe
zmienne z dokładnością zaokrąglenia. Te wartości sprawdzają zarówno
pole, jak i znak oraz skalę jego wariacji. W obliczeniu wzorcowym
rozwinięcie Fouriera i jakobian tworzymy z macierzy elementów
wygenerowanych przez `_fem_p1_p2_reference.assemble`. W teście natywnym
porównujemy także cztery kierunki z różnicami centralnymi pełnego residuum.
Test odczytuje z urządzenia macierz i wektory tego przykładu. Solver
pozostawia je w pamięci karty.

### Kierunek pompy i polaryzacja w 2B

W próbie z jednym spinem $\mathbf m=\hat{\mathbf z}$ przyjmujemy
$\gamma_0 H_z/\omega=b=1{,}5\cdot10^{-6}$, $\alpha=0{,}02$,
$d=1+\alpha^2$ oraz $p=0{,}003$. W tej samej normalizacji poprzeczna
pochodna pola ma wiersze
$p(\cos 3\theta,-s\sin 3\theta)$ i $p(-s\sin 3\theta,-\cos 3\theta)$.
Znak $s=\pm1$ określa kierunek obrotu pompy. Dla tej rzeczywistej
pochodnej odwrócenie przestrzennego wektora Blocha zachowuje macierz.

W bazie kołowej $u=\delta m_x+i\delta m_y$ oraz
$v=\delta m_x-i\delta m_y$ składowa $u$ o indeksie zero sprzęga się
z $v$ o indeksie $3s$. Przy $K=2$ druga składowa leży poza pasmem.
Po rozszerzeniu do $K=3$ wyznacznik bloku dwóch składowych daje
$\operatorname{Re}\mu/\omega=-\alpha b/d$ oraz
$\operatorname{Im}\mu/\omega=s\sqrt{(3s/2+b/d)^2-p^2/d}-3s/2$.
Początkowa część urojona wynosi $b/d$ w jednostkach $\omega$.
Dla $s=+1$ zmienia znak. Sam wybór linii o ujemnej części urojonej
zmienia wtedy polaryzację, więc porównanie jednego kierunku musi zawieść.
Pełna para daje błąd $2{,}998800479808\cdot10^{-6}$.
Dla $s=-1$ część urojona rośnie do $4{,}498206714933\cdot10^{-6}$.
Polaryzacja pozostaje ta sama i dla jednego oraz dwóch kierunków
oczekujemy błędu $2{,}998806475029\cdot10^{-6}$.
Sprawdzamy oba przypadki odrębnie dla
$\omega\in\{0{,}001;\ 0{,}5;\ 1;\ 10^9\}\,\mathrm{s^{-1}}$.

### Wzrost liczby niewiadomych korektora CUDA

Dodatkowa próba natywna izoluje wpływ obcięcia czasowego w 2A.
Dla jednego czworościanu z czterema spinami i stosunkiem częstości
wymiany do częstości precesji 7,3 zadajemy wyjściowy kąt 0,65 rad,
fazę początkową $-1{,}2$ rad i częstość $0{,}98\omega_\mathrm{L}$.
Działanie odpowiada kątowi 1,04 rad. Przy $K=16,32,64$ układ z dwiema
dodatkowymi niewiadomymi ma odpowiednio $266,522,1034$ wiersze.
Próbki wejścia i wyjścia zachowują 257 faz. Projekcja ma $8K+1$ faz,
a niezależna weryfikacja $16K+3$ faz.

Dla każdego obcięcia sprawdzamy pełny przebieg, częstość, działanie
i wektorowe residuum LLG. Mierzymy szczyt jawnych buforów, transfery
i czasy. Suma jawnych kopii w obu kierunkach musi być mniejsza niż
rozmiar jednej macierzy Newtona w FP64. To kontrola przenoszenia
danych przez implementację Fullmaga. Nie obejmuje operacji wewnątrz
bibliotek CUDA. Ta próba dotyczy Tier 2 i rozdzielczości czasowej
przy stałej liczbie węzłów. W Tier 3 obowiązują osobne ograniczenia
liczby faz wejściowych i obcięcia Hilla.

Próba natywna na jednej RTX 4080 SUPER w FP64 wykonała po jednym
rozwiązaniu układu liniowego i po 33 wywołania własnych kerneli.
Szczyt i jawne kopie w tabeli podano w bajtach. Czasy w milisekundach
dotyczą pojedynczych wywołań. Czas rozwiązania wchodzi do czasu
iteracji. Szczególnie długi czas rozwiązania przy $K=32$ nie pozwala
wyznaczyć prawa skalowania czasu z tych trzech próbek.

| $K$ | Wiersze | Defekt LLG | Szczyt | H2D | D2H | Przygotowanie | Składanie | Iteracja | LU i podstawienia | Całość |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 16 | 266 | $5{,}21\cdot10^{-16}$ | 1 573 768 | 25 296 | 27 028 | 5,396 | 0,178 | 1,980 | 1,404 | 8,623 |
| 32 | 522 | $1{,}44\cdot10^{-14}$ | 4 570 120 | 25 296 | 29 204 | 5,664 | 0,660 | 39,417 | 38,354 | 46,749 |
| 64 | 1034 | $9{,}94\cdot10^{-14}$ | 14 888 488 | 25 296 | 33 556 | 5,932 | 4,243 | 10,957 | 6,243 | 19,129 |

Przy $K=64$ jawne kopie zajęły 58 852 B wobec 8 553 248 B dla
pojedynczej macierzy. Gęsta macierz pozostaje głównym ograniczeniem
skali przestrzennej. Pomiar pochodzi z próby natywnej
`5fd7f167168c45fea685b004ad1e1306` na migawce źródeł
`b9cdffb57119eedbb2230686e758a6bc22cc1349978eaf304be910947a511b4e`.

### Pomiary 2A na jednej karcie

Pierwsza aktywacja DEV z 13 grudnia 2026 r. użyła RTX 4080 SUPER, celu
`89-real` i biblioteki FEM o SHA-256
`9599315e8fe0d545bf00dc6335185fd68a5d43b0fc744fa4e609d9d3636df4a8`.
Identyfikator migawki źródeł to
`85f1c6286d7d30e481e9e824166bb0c906eb74a62d7f1c71986047e2959d3709`.
Sprawdzono skrót biblioteki z bramki natywnej oraz biblioteki wskazanej
przez dynamiczny linker CLI. Każdy wariant wykonano osobno z CUPTI i bez
profilowania. Poniżej pojedyncze czasy bez profilera w ms. Czas solvera
liniowego mieści się w czasie iteracji. Dla HBM czas składania jakobianu
również mieści się w czasie iteracji.

| Etap | Przygotowanie | Składanie | Iteracje | Rozwiązywanie liniowe | Łącznie |
| --- | ---: | ---: | ---: | ---: | ---: |
| HBM-S2 w próbie z dwoma modami | 25,67 | 0,41 | 9,92 | 8,56 | 37,12 |
| Hill dla K=3 i 4 | 3,52 | 4,26 | 362,89 | 252,70 | 371,55 |
| Hill dla K=9 i 10 | 4,93 | 6,87 | 1121,07 | 790,98 | 1143,08 |

Kompletne ślady CUPTI v28 zawierają operacje bibliotek. Liczba własnych
kerneli zgadzała się z licznikiem urządzenia. Jednostką pamięci w tabeli
jest bajt. Szczyt obejmuje nowe alokacje urządzenia w granicach etapu.

| Etap | Kernele Fullmag / wszystkie | H2D | D2H | Szczyt |
| --- | ---: | ---: | ---: | ---: |
| HBM-S2 | 30 / 56 | 25 648 | 9 768 | 49 238 847 |
| Hill dla K=3 i 4 | 36 / 7782 | 5 920 296 | 8 934 788 | 54 942 161 |
| Hill dla K=9 i 10 | 36 / 29 301 | 25 336 232 | 47 459 716 | 85 790 289 |

Dla pełnej sesji GPU odtworzono z próbek względny defekt LLG
$3{,}48\cdot10^{-15}$ i defekt stycznej fazowej $2{,}15\cdot10^{-14}$.
Dla 28 mnożników maksymalna odległość od niezależnego widma P1 wyniosła
$2{,}36\cdot10^{-11}$, błąd między pasmami $5{,}16\cdot10^{-12}$,
a większy z błędów obu replik $9{,}12\cdot10^{-12}$. Sesja CPU z tym samym
układem węzłów zapisała dwie linie. Maksymalna różnica tych dwóch mnożników
w analogicznym wariancie GPU wyniosła $2{,}10\cdot10^{-9}$. Próbki pokazują
koszt tej konkretnej realizacji. Nie wyznaczają przyspieszenia względem CPU
ani zakresu kwalifikacji wydania.

Dla zapisanej trajektorii sesji z pełnym widmem przeprowadzono powyższą
próbę macierzowo swobodną na CPU. Przy obcięciach 1, 3 i 9 największy
względny błąd różnicowej kontroli pochodnej nie przekroczył
$4{,}58\cdot10^{-11}$. W tabeli podano liczbę iteracji i zmierzoną normę
względną residuum układu. Każdy wpis z 160 iteracjami oznacza wyczerpanie
budżetu bez osiągnięcia tolerancji.

| K | Rozmiar | Bez preconditionera | Diagonalna wymiana | Bloki ze średnią metryką |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 86 | 160 / 1,08e−5 | 41 / 9,02e−10 | 3 / 2,25e−14 |
| 3 | 198 | 160 / 1,28e−1 | 160 / 1,95e−6 | 5 / 2,94e−14 |
| 9 | 534 | 160 / 6,29e−2 | 160 / 3,59e−2 | 6 / 3,85e−13 |

Bloki zachowujące pełne sprzężenia wymiany są kandydatem do badania
zastąpienia gęstego LU. Ich koszt pamięci i wrażliwość na niejednorodną
precesję wymagają odrębnych pomiarów.

### Podprzestrzenie odtworzone z zapisanych przebiegów

Dla obu powyższych sesji Larmora na GPU niezależna rekonstrukcja
dała w każdym paśmie 12 linii pojedynczych, pięć dubletów i dwa
tryplety, razem 28 kierunków. Maksymalny sinus kąta głównego między
rozwiązaniem P1 a odtworzonymi kierunkami wyniósł $2{,}46\cdot10^{-12}$,
a między kolejnymi obcięciami $2{,}78\cdot10^{-12}$. Dla obu sąsiednich
replik surowy błąd częstości zespolonej podzielony przez $\omega$
był mniejszy od $8{,}43\cdot10^{-12}$, a sinus kąta po przeciwnym
przesunięciu indeksów harmonicznych od $2{,}54\cdot10^{-12}$.

Dla 22 przebiegów 2C z opisanej niżej serii CPP i SOT zachowano po
20 kierunków w każdym z dwóch obcięć. Wszystkie 176 opublikowanych
linii na GPU miało odpowiednik w obu odtworzonych widmach.
Maksymalna różnica wykładników po uwzględnieniu replik i podzieleniu
przez $\omega$ wyniosła $3{,}57\cdot10^{-10}$. Największa różnica
zespolonych mnożników wyniosła $2{,}24\cdot10^{-9}$, maksymalny sinus
kąta między podprzestrzeniami $4{,}83\cdot10^{-10}$, a błąd rzutu
stycznej fazowej $7{,}52\cdot10^{-10}$. Dla 22 przebiegów z referencyjnej
serii CPU analogiczne granice to odpowiednio $4{,}24\cdot10^{-9}$,
$2{,}46\cdot10^{-9}$, $5{,}58\cdot10^{-10}$ oraz $7{,}52\cdot10^{-10}$.
Są to błędy względem niezależnie odtworzonego operatora w każdym paśmie.
Bezpośrednie porównanie mnożników CPU i GPU podajemy osobno.

### Wyniki wymuszonej precesji na GPU

Trzy pary sesji z 13 grudnia 2026 r. wykonały ten sam pakiet dla
architektury `89-real`. Skrót SHA-256 źródeł to
`3a7153ac5ac9fdf2f1c48fa98e7fe6acfebef2db6ab233d93628ec7196ee90de`,
a dynamicznie załadowanej biblioteki FEM
`aebe87352e7243f484889e9ed304cec41a28a63fceca9fae27e65dad5b990b39`.
Porównanie z CLI CPU na drzewie `695383ba8ed6d9fa14241ac883ab62de183eb9c0`
wymagało takich samych parametrów i siatki po obu stronach. Poniżej podano
maksima z całej gałęzi, dla magnetyzacji największą odległość euklidesową
spinów w tym samym węźle i fazie RF, a dla mnożników największą odległość
zespoloną po dopasowaniu jeden do jednego w obrębie punktu i sektora.

| Przypadek | Orbity | Widma | Mnożniki | Różnica względna częstości | Różnica wektora m | Odległość mnożników |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Skończony RF | 492 | 3 | 18 | 5,84e−10 | 4,93e−9 | 2,16e−9 |
| Periodyczny RF | 492 | 20 | 120 | 5,84e−10 | 4,93e−9 | 3,99e−9 |
| RF z polem Poissona | 5 | 4 | 24 | 3,49e−16 | 6,13e−14 | 3,40e−11 |

W geometrii skończonej trzy widma dla punktów 32, 320 i 460 zawierają
po jednym dublecie. Promienie wynoszą odpowiednio 0,900373, 1,080881
i 0,889671. Dla punktu 140 układu periodycznego największy moduł przy
$\Gamma$ wynosi 0,909863, dla długości fali 480 nm rośnie do 1,185845,
a dla 160 nm wynosi 0,868277. Niezależne równanie wariacyjne daje
względny błąd mnożników do $1{,}78\cdot10^{-12}$ w pierwszej geometrii
i $1{,}04\cdot10^{-12}$ w drugiej. Największy względny defekt LLG
z certyfikacji orbit w obu gałęziach wynosi $5{,}67\cdot10^{-10}$.
Żadna z trzech gałęzi nie wymaga neutralności fazowej.

Dla punktu 0 przy 13,9 GHz w komórce o długości 40 nm rozwiązano
osobno każdy sektor. Tabela zawiera maksymalny błąd sześciu mnożników
GPU wobec zamrożonej referencji oraz niezależnie ponowionego złożenia
P1/P2 i całkowania monodromii. Próg odrzucenia wynosi $2{,}5\cdot10^{-10}$.

| Q [rad/m] | Promień GPU | Błąd względem tabeli | Błąd po reintegracji | Prawe strony Poissona w analizie Hilla |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 0,917244672217021 | 3,76e−14 | 3,83e−14 | 3333 |
| 100 | 0,917244672233367 | 7,79e−14 | 7,72e−14 | 1683 |
| $+\pi/(2L)$ | 0,894639255041765 | 1,31e−13 | 1,29e−13 | 1683 |
| $-\pi/(2L)$ | 0,894639255041754 | 1,39e−13 | 1,37e−13 | 1683 |

Zarówno bezpośrednie wywołanie ABI GPU, jak i CLI podały te same 24 pary
liczb. Maksymalny względny błąd różnicy $\rho(100)-\rho(0)$ po śledzeniu
sześciu odrębnych linii wyniósł 0,00843%. Wymiana z prawidłowym $Q$
w połączeniu z potencjałem liczonym przy $\Gamma$ daje błąd
$1{,}83\cdot10^{-9}$. Odwrócenie małego $Q$ daje $9{,}18\cdot10^{-7}$.
Test wykrył również podstawienie pełnego sektora $\Gamma$ i przemnożenie
odpowiedzi Poissona przez 0, $-1$ lub 2. Maksymalne względne residuum
samych układów Poissona wyniosło $7{,}29\cdot10^{-15}$.
Dla przykładu z demagnetyzacją w śladzie są 38 uruchomień kernela
jakobianu wymuszonego, cztery złożenia operatora Hilla i osiem analiz
błędu wstecznego par własnych.

Czasy etapów w ms pochodzą z przebiegów bez profilera. Dla analizy
Hilla zsumowano czasy poszczególnych widm. Przygotowanie obejmuje
budowę operatorów. Iteracje HBM zawierają składanie jakobianu i
rozwiązywanie układów. Czas całkowity obejmuje również przekazanie
każdego zaakceptowanego punktu przez ABI i synchroniczną publikację
próbek. Kolumny częściowe mogą się nakładać.

| Etap | Przygotowanie | Składanie | Iteracje | Układy liniowe | Łącznie |
| --- | ---: | ---: | ---: | ---: | ---: |
| Skończony RF HBM | 27,35 | 356,07 | 2746,41 | 1734,33 | 80563,75 |
| Skończony RF Hill | 405,13 | 41,69 | 2433,37 | 2156,77 | 2884,79 |
| Periodyczny RF HBM | 47,64 | 378,87 | 4612,01 | 3556,63 | 74815,82 |
| Periodyczny RF Hill | 4943,78 | 1096,79 | 15674,24 | 11875,60 | 21743,61 |
| RF z polem Poissona HBM | 185,97 | 955,70 | 1116,69 | 846,97 | 2259,69 |
| RF z polem Poissona Hill | 2955,20 | 489,68 | 2586,77 | 2448,75 | 6039,80 |

Poniżej podano pomiary z osobnych przebiegów z CUPTI, w bajtach.
Transfery i szczyt nowych alokacji obejmują biblioteki. Ostatnia
kolumna podaje największą łączną wielkość aktywnych buforów
roboczych solvera w jednym wywołaniu.
Różnica w analizie Hilla wiąże się m.in. z pracą bibliotecznego
`cusolverDnXgeev` z pamięcią hosta.

| Etap | Kernele Fullmag / wszystkie | H2D | D2H | Szczyt CUPTI | Bufory solvera |
| --- | ---: | ---: | ---: | ---: | ---: |
| Skończony RF HBM | 16 744 / 27 558 | 26 032 | 4 013 688 | 47 246 669 | 411 432 |
| Skończony RF Hill | 60 / 41 063 | 31 888 984 | 52 619 908 | 59 592 929 | 12 752 800 |
| Periodyczny RF HBM | 19 560 / 30 374 | 62 986 | 7 133 272 | 48 090 641 | 1 211 908 |
| Periodyczny RF Hill | 876 / 348 420 | 276 034 606 | 485 787 536 | 67 179 611 | 20 295 828 |
| RF z polem Poissona HBM | 1 819 / 22 617 | 1 797 370 | 960 096 | 70 094 799 | 4 250 808 |
| RF z polem Poissona Hill | 616 / 75 866 | 69 909 150 | 101 885 904 | 82 091 115 | 24 762 932 |

W przebiegach z CUPTI zmierzono również przerwy od końca ostatniej
operacji urządzenia do startu kolejnego `secant_predictor`.
Po uporządkowaniu kerneli, kopii i wypełnień pamięci według czasu
startu użyto największego dotychczasowego czasu końcowego. Przed
każdym z 490 predyktorów w obu długich gałęziach była to kopia
na urządzeniu. Łącznie przerwy zajęły 68,82 s z 72,52 s etapu HBM
w geometrii skończonej i 69,32 s z 75,21 s w periodycznej. Przerwy
obejmują sprawdzenie próbek przez hosta, zapis Zarr, aktualizację
indeksu, manifestu i narzut planowania. Do oszacowania czasu samej
publikacji potrzebny jest odrębny pomiar zegarem hosta.

Czas sesji obejmuje także operacje poza solverem. Obie kolumny czasowe
pochodzą z pojedynczych sesji w różnych warunkach obciążenia i wersjach
kodu. Nie wyznaczają przyspieszenia. Próbki zajętości pamięci obejmują
całą kartę, łącznie z innymi procesami, i mogą pomijać krótkie maksima.

| Przypadek | Sesja CPU [s] | Sesja GPU [s] | Szczyt zajętości karty [MiB] | Przyrost od pierwszej próbki [MiB] |
| --- | ---: | ---: | ---: | ---: |
| Skończony RF | 83,005 | 89,442 | 6818 | 409 |
| Periodyczny RF | 135,595 | 100,247 | 6783 | 332 |
| RF z polem Poissona | 63,408 | 14,270 | 6797 | 397 |

### Polaryzacja i krotność przy zmianie obcięcia

Dla $K$ i $K+1$ sprawdzamy pełny zbiór niezależnych kierunków
z odległością zespolonych wykładników po zawinięciu co najwyżej
$10^{-8}\omega$ od badanej linii. Do tego zbioru wchodzą także
kierunki poza granicą żądanej liczby wyników. Nierówne krotności
oznaczają błąd 1. Próbka skończona i komórka periodyczna wymagają tej
samej kontroli zarówno dla jednej polaryzacji, jak i dla degeneracji.

Wyznaczamy przesunięcie pomiędzy reprezentantami grup w strefie głównej
przez resztę symetryczną z dzielenia różnicy częstości przez $\omega$.
Po odjęciu tej różnicy od częstości grupy porównawczej przesuwamy
środki kolejnych okien Fouriera o zaokrąglone różnice częstości
surowych w jednostkach $\omega$. Jeżeli środek przesuwa się o $s_j$,
współczynnik $p_{j,k}$ trafia do bloku $k+s_j$. Zmiana cechowania
$\mu_j\to\mu_j+i n\omega$, $p_j(\theta)\to e^{-i n\theta}p_j(\theta)$
daje ten sam blok. Pomijamy odcinki indeksów puste w obu bazach.
Duże przesunięcie częstości wymiany względem pompy nie powoduje
obcięcia wektora ani alokacji tylu bloków, ile wynosi przesunięcie.

Porównujemy część wspólną sum okien obu grup. Dla każdej kolumny
wymagamy zachowania co najmniej połowy kwadratu normy. Dla jednego
kierunku miarą jest $\eta=1-|u^\dagger v|/(\lVert u\rVert\lVert v\rVert)$
na tym przecięciu. Przy wielokrotnej wartości własnej po dwukrotnej
ortogonalizacji Grama–Schmidta odrzucamy utratę rzędu. Dla dwóch baz
ortonormalnych $U,V$ o $r$ kolumnach mierzymy

$$
 \eta=1-\frac{\lVert U^\dagger V\rVert_F^2}{r}
      =\frac{\lVert UU^\dagger - VV^\dagger\rVert_F^2}{2r}.
$$

W dopasowaniu jeden do jednego kosztem jest suma $\eta$ i odległości
wykładników podzielonej przez $\omega$. W certyfikacie używamy
większej z tych miar. Dla testu trzech zgodnych mnożników, w tym
jednego odsuniętego w częstości o $50000\omega$, unitarny obrót
dubletu pozostawia $\eta=0$ z dokładnością zaokrąglenia.
Podmiana trzeciego kierunku na ortogonalny daje $\eta=1/3$ dla
jednego i trzech żądanych modów. Zastąpienie go kopią pierwszego
kierunku daje błąd 1. Wykonujemy test przy
$\omega=0{,}001,\ 0{,}5,\ 1,\ 10^9\ \mathrm{s^{-1}}$.

W obliczeniu GPU limit 256 MiB stosujemy osobno do danych zespolonych
wybranych wektorów własnych w danym paśmie oraz do tabeli kosztów
wraz z dwiema bazami wyrównanymi i ich dwiema kopiami ortonormalnymi
dla bieżącej pary grup. Przed przydziałem miejsca dla tych czterech
macierzy bierzemy pod uwagę liczbę zajętych wspólnych indeksów,
liczbę składowych stycznych i krotność. Przekroczenie budżetu oznacza
odmowę certyfikacji. Ten limit nie wyznacza całkowitego użycia RAM
procesu. W szczególności nie obejmuje indeksów, metadanych i odrębnej
przestrzeni roboczej biblioteki obliczającej widmo.

W tej samej próbie natywnej co pomiary wzrostu układu HBM
wykonano 56 rozwiązań widmowych dla jednego, dwóch i trzech spinów
z użyciem macierzy Hilla złożonych na GPU i procedury Xgeev.
Dla jednego spinu przy $s=+1$ kontrola pojedynczej polaryzacji
odrzuciła zamianę kierunków przy wszystkich czterech skalach.
Błąd pary wynosił od $2{,}99880047979\cdot10^{-6}$ do
$2{,}99880047992\cdot10^{-6}$. Przy $s=-1$ dla pary uzyskano
$2{,}9988064751\cdot10^{-6}$ z dokładnością $10^{-16}$.
Spośród 32 porównań dla większych krotności 16 dotyczyło układów
bez pompy. W tych 16 porównaniach błąd nie przekroczył $1{,}12\cdot10^{-16}$. Gdy pompa zmieniała
polaryzację jednego z dwóch lub jednego z trzech kierunków, dla
jednego żądanego modu otrzymano odpowiednio $1/2$ i $1/3$
z błędem bezwzględnym poniżej $4{,}0\cdot10^{-13}$.

### Czas publikacji w kontynuacji PALC

Dodatkowy rekord `execution.host_point_publication` opisuje część czasu
wywołania GPU spędzoną w synchronicznych funkcjach zwrotnych 2B i 2C.
`point_count` liczy poprawnie opublikowane punkty. `wall_seconds`
sumuje przedziały z monotonicznego zegara hosta od przekazania
próbek do kodu publikacji w Rust do powrotu po aktualizacji manifestu
punktu. Obejmuje kontrolę danych, obliczenie charakterystyk oraz trwały
zapis. Nie obejmuje poprzedzającego pobrania wektorów z karty,
rozpakowania periodycznych klas po stronie C++ ani końcowego zamknięcia
całej gałęzi. Czas publikacji zawiera się w całkowitym czasie wywołania.
Dla 2C rekord publikacji na GPU jest obowiązkowy. Wcześniejsze wyniki
2B na GPU mogą go nie zawierać. W takim przypadku czas publikacji
pozostaje nieznany. Jeżeli rekord istnieje, liczba punktów musi być
dodatnią liczbą całkowitą równą długości zakończonej gałęzi. Czas
publikacji w sekundach musi należeć do domkniętego przedziału od zera
do `receipt.total_seconds`. Odrzucamy wartości logiczne w polach
liczbowych, potwierdzenie publikacji gałęzi w analizie Hilla oraz
rozbieżny skrót SHA-256 próbek punktu, nawet po ponownym obliczeniu
skrótu całego wiersza w manifeście widm.

### Uwarunkowanie przy 13,9 GHz

Wyniki poniżej uzyskano na CPU z próbek sesji GPU bez profilera.
Każdy wpis podaje liczbę iteracji GMRES i normę względną błędu
równania liniowego. Tolerancja wynosiła $10^{-9}$. Dla każdego
obcięcia bez przybliżenia odwrotności solver wyczerpał limit
160 iteracji. Pełne zamrożone bloki z polem Poissona wystarczyły
do zbieżności w trzech iteracjach.

| K | Rozmiar | Bez preconditionera | Wymiana | Wymiana i Poisson |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 150 | 160 / 1,02e−1 | 7 / 1,31e−10 | 3 / 1,08e−12 |
| 3 | 350 | 160 / 1,53e−1 | 11 / 1,01e−10 | 3 / 1,57e−11 |
| 7 | 750 | 160 / 9,37e−2 | 12 / 2,58e−10 | 3 / 1,53e−11 |

Dla tych samych trzech obcięć na zapisanej orbicie CPU liczby iteracji
były identyczne. Maksymalny względny błąd kontroli różnicowej dla
obu orbit wyniósł $5{,}11\cdot10^{-12}$. Przy $K=7$ wartości gęstego
jakobianu FP64 zajęłyby 4 500 000 B, a wartości bloków LU zajmują
300 000 B. Rachunek pomija indeksy permutacji, macierze przestrzenne,
przestrzeń Kryłowa i bufory robocze. Próba wspiera dalsze badanie bloków
z polem Poissona. Nie mierzy czasu GMRES na GPU i nie zastępuje badań
silnie niejednorodnej gałęzi w pobliżu rezonansu.

Aby powtórzyć pomiar dla wyniku RF z włączoną demagnetyzacją, należy
wskazać katalog główny zakończonej sesji.

```bash
OPENBLAS_NUM_THREADS=1 python3 -B examples/validation/analyze_fem_2b_preconditioner.py "$result" --expected-device gpu
```

### Stabilność cykli podtrzymywanych prądem na GPU

Pięć przykładów CPP i SOT z 13 grudnia 2026 r. uruchomiono po dwa razy
na tej samej karcie (`89-real`) z włączonym i wyłączonym CUPTI.
Skrót SHA-256 źródeł to
`7ee0646d900fe7ed75c2da45a589cc6aa162f6a181016af2ba2c2fb7111d05c4`,
programu CLI `de10010d4c832a8b8967254b7e8b90462c3fb0e9e2c3dd7858ef3c8e7397f83c`,
a załadowanej biblioteki FEM
`1369029b2cccee991313d7697674b476026e6f9fbf55c438e127cd95569a9e3d`.
Każda para dała identyczne rekordy punktów, w tym skróty 32 próbek
magnetyzacji, oraz identyczne liczbowe wyniki analizy Hilla.

Zestawienie obejmuje 22 orbity i 176 zespolonych mnożników. Dla każdej
orbity na tym samym planie co CPU (`695383ba8ed6d9fa14241ac883ab62de183eb9c0`)
porównujemy cały okres po jednym wspólnym przesunięciu czasu dla wszystkich
spinów. Tabela podaje maksimum normy różnicy wektorów w węźle po tym
przesunięciu. Przypisanie mnożników jest wzajemnie jednoznaczne w obrębie
danego punktu.

| Przypadek | Orbity | Widma | Mnożniki | Różnica względna częstości | Różnica wektora m | Odległość mnożników |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| CPP osiowy | 18 | 18 | 144 | 3,31e−13 | 5,98e−13 | 1,00e−9 |
| CPP w polu poprzecznym | 1 | 1 | 8 | 3,08e−14 | 1,49e−13 | 4,53e−10 |
| CPP z gradientem | 1 | 1 | 8 | 1,82e−16 | 3,54e−15 | 4,49e−10 |
| CPP z demagnetyzacją | 1 | 1 | 8 | 1,02e−14 | 5,09e−14 | 4,73e−10 |
| SOT | 1 | 1 | 8 | 1,10e−13 | 1,46e−13 | 4,68e−10 |

Na gałęzi osiowego CPP promień poprzeczny rośnie od $0{,}998822402328$
w punkcie 6 do $1{,}000704096675$ w punkcie 7. Odpowiadające mu tempo
wzrostu zmienia się z $-2{,}647864\cdot10^6$ na
$1{,}560856\cdot10^6\,\mathrm{s}^{-1}$. Jest to przedział wzdłuż
łuku. Wartości prądu w punktach 6, 7 i 8 wynoszą kolejno
$-10{,}337426608$, $-10{,}337889559$ i $-10{,}334684449\,\mathrm{GA/m^2}$.
Najniższy zapisany prąd przypada w punkcie 7.

Niezależne rozwiązanie 43 równań z warunkiem osobliwości, z parami
startowymi (6, 7), (5, 8) i (7, 8), daje
$-10{,}338143542\,\mathrm{GA/m^2}$ przy
$2{,}228646668\,\mathrm{GHz}$ i $\langle m_z\rangle=1/12$.
Minimum leży o $253\,983\,\mathrm{A/m^2}$ poniżej próbki 7.
Obliczenie macierzy powrotu daje jeden kierunek fazy i jeden kierunek
uogólniony, z błędem relacji Jordana poniżej $1{,}34\cdot10^{-12}$.
Promień pozostałych 18 mnożników wynosi $0{,}01421538$ po zaokrągleniu
w górę. Rozróżnienie między pierwiastkiem podwójnym a dwiema niezależnymi
fazami sprawdzono również w teście natywnym GPU. W minimum oraz dla
$m_z=1/12\pm10^{-7}$ obie szerokości pasma zwracają dwa pierwiastki
i tylko jeden niezależny kierunek neutralny. Solver odmówił certyfikacji
we wszystkich trzech próbach. Dla dwóch i czterech niezależnych
oscylatorów zachował odpowiednio dwie i cztery fazy.

Odczyt wszystkich 22 orbit i ponowne całkowanie pełnego LLGS dla
każdego punktu dały maksymalny błąd domknięcia $1{,}57\cdot10^{-11}$
oraz odchylenie długości zapisanego spinu od jedności do
$2{,}23\cdot10^{-16}$. Względny defekt LLGS z rekonstrukcji przebiegu
nie przekroczył $6{,}67\cdot10^{-10}$, a względna różnica między zyskiem
i stratą mocy $7{,}81\cdot10^{-14}$. Największa różnica w wektorze
magnetyzacji względem niezależnie rozwiązanej trajektorii wyniosła
$1{,}17\cdot10^{-10}$. W teście z poprzecznym polem kształt odbiega
od koła, a w próbach z gradientem i z demagnetyzacją wykryto zmienność
przestrzenną. W tej ostatniej próbie solver wykonał na GPU 3257 podstawień
dla prawych stron Poissona na etapie orbity i 861 na etapie Hilla.
Maksymalne względne residuum wyniosło $2{,}84\cdot10^{-15}$.

W niezależnej kontroli kierunków Newtona poza rozwiązaniem względny błąd
nie przekroczył $1{,}21\cdot10^{-9}$ dla stałego prądu oraz
$8{,}88\cdot10^{-10}$ w korektorze PALC. W trzech testach momentów
prądowych błąd kierunkowy względem różnic centralnych pozostał poniżej
$1{,}51\cdot10^{-9}$. Dla gałęzi CPP przesunięcie wspólnej fazy
o $0{,}31$, $-1{,}21$ i $\pi-10^{-7}$ rad zmieniło znormalizowane
rzuty kroków na sieczne o najwyżej $5{,}0\cdot10^{-15}$.
Przesunięcie wyłącznie próbki 7 o $0{,}017$ rad zwiększyło błąd
warunku fazowego z poziomu $7\cdot10^{-17}$ do $0{,}0172$.

Poniżej podano czasy natywne w milisekundach, bez profilera.
Wiersz Hilla obejmuje wszystkie zlecone widma, każde w obu pasmach.
Czas rozwiązań może zawierać się w czasie iteracji. Dla 18 punktów CPP
sam synchroniczny zapis i kontrola publikowanych punktów zajęły
$2{,}371$ z $2{,}456$ s etapu HBM. Pozostałe $0{,}085$ s
obejmują też transfery i obsługę hosta.

| Etap | Przygotowanie | Składanie | Iteracje | Układy liniowe | Łącznie |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPP osiowy HBM | 25,25 | 6,18 | 40,17 | 19,70 | 2455,50 |
| CPP osiowy Hill | 1563,58 | 48,13 | 4201,74 | 2404,31 | 5822,72 |
| CPP w polu poprzecznym HBM | 25,82 | 0,94 | 14,52 | 12,17 | 172,63 |
| CPP w polu poprzecznym Hill | 4,31 | 6,82 | 520,73 | 425,63 | 533,49 |
| CPP z gradientem HBM | 450,15 | 0,82 | 10,97 | 9,24 | 597,17 |
| CPP z gradientem Hill | 4,86 | 4,13 | 241,42 | 162,51 | 251,12 |
| CPP z demagnetyzacją HBM | 68,79 | 31,26 | 43,98 | 41,23 | 299,98 |
| CPP z demagnetyzacją Hill | 31,76 | 17,30 | 778,35 | 682,30 | 828,99 |
| SOT HBM | 93,91 | 1,04 | 13,98 | 11,18 | 237,89 |
| SOT Hill | 3,61 | 4,07 | 249,51 | 167,77 | 257,68 |

W całych sesjach uwzględniono również przygotowanie modelu oraz wyników.
Pojedyncze pomiary z różnych sesji nie wyznaczają stałego współczynnika
przyspieszenia. Zajętość karty to próbki dla całego urządzenia.

| Przypadek | Sesja CPU [s] | Sesja GPU [s] | Szczyt zajętości karty [MiB] | Przyrost od pierwszej próbki [MiB] |
| --- | ---: | ---: | ---: | ---: |
| CPP osiowy | 10,248 | 11,277 | 6747 | 426 |
| CPP w polu poprzecznym | 4,889 | 5,783 | 6742 | 359 |
| CPP z gradientem | 4,179 | 5,426 | 6694 | 298 |
| CPP z demagnetyzacją | 12,099 | 6,004 | 6713 | 238 |
| SOT | 4,868 | 5,456 | 6730 | 336 |

W pięciu profilowanych sesjach sprawdzono 162 064 rekordy CUPTI,
w tym 142 810 uruchomień kerneli, z których 2051 pochodziło bezpośrednio
z modułu nieliniowego Fullmag. Rozmiary transferów, szczyt nowych
alokacji w śladzie i szczyt jawnych buforów solvera podano w bajtach.
Transfery zawierają też kopie hybrydowego solvera widma.

| Etap | Kernele Fullmag / wszystkie | H2D | D2H | Szczyt CUPTI | Bufory solvera |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPP osiowy HBM | 849 / 1 343 | 29 504 | 143 480 | 47 119 247 | 288 344 |
| CPP osiowy Hill | 630 / 95 805 | 55 088 440 | 86 900 584 | 51 302 625 | 4 467 088 |
| CPP w polu poprzecznym HBM | 72 / 134 | 21 776 | 8 848 | 47 892 783 | 1 061 880 |
| CPP w polu poprzecznym Hill | 25 / 14 636 | 11 627 592 | 20 525 324 | 60 760 001 | 13 924 464 |
| CPP z gradientem HBM | 60 / 110 | 21 776 | 8 764 | 47 119 209 | 288 344 |
| CPP z gradientem Hill | 35 / 5 513 | 3 054 840 | 4 822 324 | 51 302 625 | 4 467 088 |
| CPP z demagnetyzacją HBM | 183 / 1 481 | 320 052 | 163 528 | 67 009 193 | 2 376 288 |
| CPP z demagnetyzacją Hill | 64 / 18 138 | 14 260 732 | 24 970 276 | 75 842 145 | 19 725 464 |
| SOT HBM | 98 / 172 | 21 700 | 8 924 | 47 119 171 | 288 344 |
| SOT Hill | 35 / 5 478 | 3 106 396 | 4 806 596 | 51 302 549 | 4 467 088 |

### Uwarunkowanie układu osiowego CPP

Dla dziesięciu węzłów P1 w sesji referencyjnej CPU na drzewie
`695383ba8ed6d9fa14241ac883ab62de183eb9c0`
widać utratę rzędu przy minimum prądu w bloku o stałym prądzie.
Prawidłowo dobrany warunek siecznej pozwala przechodzić przez minimum.
Przy obu obcięciach działanie jakobianu różniło się od różnicy centralnej
w fazach przesuniętych o $0{,}37$ kroku o mniej niż $5{,}78\cdot10^{-12}$
w normie względnej.

| Stan | $\sigma_{\min}$ przy stałym $j$ | $\sigma_{\min}$ z sieczną | Residuum po 5 iteracjach, $K=3$ | Residuum po 5 iteracjach, $K=7$ |
| --- | ---: | ---: | ---: | ---: |
| 6 | $1{,}09\cdot10^{-4}$ | 0,03182 | $2{,}97\cdot10^{-11}$ | $3{,}41\cdot10^{-11}$ |
| 7 | $6{,}40\cdot10^{-5}$ | 0,03151 | $3{,}32\cdot10^{-10}$ | $4{,}46\cdot10^{-10}$ |
| Minimum | $6{,}41\cdot10^{-15}$ | 0,03163 | $1{,}15\cdot10^{-10}$ | $1{,}57\cdot10^{-10}$ |

Wszystkie sześć układów z przybliżoną odwrotnością z punktu 5
osiągnęło próg $10^{-9}$ w pięciu iteracjach. Bez niej po 160
iteracjach względne residua mieściły się między 0,263 a 0,293.
Dla $K=7$ i 302 niewiadomych wartości bloków zajmują 48 672 B wobec
729 632 B gęstego jakobianu. Pomijamy permutacje, bufory i bazę Kryłowa.
Wynik zależy od symetrii osiowej przykładu. Dla pola poprzecznego
lub demagnetyzacji trzeba oddzielnie zbadać sprzężenia harmonicznych.

Ta sama próba na CPU, po odczytaniu orbity wyznaczonej na GPU,
dała w minimum $\sigma_{\min}=1{,}42\cdot10^{-14}$ przy stałym prądzie
i $0{,}03163$ z sieczną. We wszystkich sześciu układach liczby iteracji
były takie same jak dla danych CPU. Maksymalna różnica najmniejszej
wartości osobliwej bloku PALC między obydwoma zestawami wyniosła
$2{,}60\cdot10^{-15}$. Wyniki dotyczą działania preconditionera
na odtworzonym układzie. Czasu GMRES na urządzeniu tu nie mierzono.

```bash
OPENBLAS_NUM_THREADS=1 python3 -B examples/validation/analyze_fem_2c_preconditioner.py "$result" --expected-device cpu
OPENBLAS_NUM_THREADS=1 python3 -B examples/validation/analyze_fem_2c_preconditioner.py "$result_gpu" --expected-device gpu
```

(gpu-orbit-clean-qualification)=
### Wspólny pomiar po połączeniu 2A, 2B i 2C

Skrypty z tabeli źródeł wykonano przez CLI dwukrotnie na jednej karcie
RTX 4080 SUPER (FP64, cel `89-real`). Każda para obejmuje przebieg
z CUPTI oraz przebieg bez profilowania. Wszystkie użyły tej samej wersji
źródeł `3797046b465f490a5e6ccfcfce18373c0d13b3f3`, bez zmian w indeksie
i katalogu roboczym. W każdej sesji sprawdzono przed i po wykonaniu
tożsamość bieżącego pakietu. Identyfikator aktywacji kontenera różni się
od identyfikatora iteracji, w której opublikowano ten pakiet.

| Składnik | Identyfikator lub SHA-256 |
| --- | --- |
| Iteracja | `0f39e67deb844690b28b2d9b24604a89` |
| Migawka źródeł | `52bcf9874f72810e77f91ada686422bad9f899f5c263b4249af23f09ef4d02cc` |
| Program CLI | `2d28acfcefa384d3c67c73c443a36eded63dce781fd63e26b91bb9cdae43916c` |
| Załadowana biblioteka FEM | `2ed4f4de3b6182e177142b9d010883b516057a9734e92ee8a4d82bbb20bab0ee` |
| Dziennik testów natywnych | `4256219b1f81aa885679057f8c20c8df76976de9441e40651a8896e58d63e919` |

W jednej serii dziesięciu przypadków przyjęto 1 013 orbit i obliczono
51 widm zawierających 368 mnożników. Pomiędzy seriami porównano bajty
24 528 klatek magnetyzacji oraz części rzeczywiste i urojone wszystkich
wykładników i mnożników w podwójnej precyzji. Były identyczne.
W porównaniu z wcześniejszymi pomiarami opisanymi wyżej wszystkie
klatki magnetyzacji pozostały identyczne. W 2B i 2C zgadzały się
również wykładniki i mnożniki. W obu testach 2A różnica względem
wcześniejszych mnożników GPU po dopasowaniu wyniosła najwięcej
$1{,}85\cdot10^{-11}$. Dla aktualnego pełnego widma Larmora
największa odległość 28 opublikowanych mnożników od wartości
odtworzonych z pasm P1 była mniejsza od $4{,}20\cdot10^{-11}$.

Zliczono 801 478 rekordów CUPTI, w tym 726 603 uruchomień
jąder, z czego 41 856 należało do nieliniowego solvera Fullmag.
Ten pomiar potwierdza wykonanie dla wymienionych danych. Nie jest
gwarancją powtarzalności bitowej między sterownikami lub urządzeniami.

Wartości w sekundach poniżej pochodzą z przebiegów bez profilowania.
Publikacja obejmuje synchroniczne wywołania hosta po przyjęciu kolejnych
punktów. Zawiera się w czasie HBM. Czas rozwiązywania układów zawiera
się w czasie iteracji. Kolumn nie sumuje się. Dla każdej gałęzi liczba
zakończonych wywołań publikacji była równa liczbie przyjętych punktów.

| Przykład | Punkty | HBM łącznie | Publikacja | Iteracje | Układy liniowe | Hill łącznie |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2b-finite | 492 | 74,185 | 70,438 | 2,601 | 1,662 | 3,521 |
| 2b-periodic | 492 | 77,856 | 71,752 | 4,671 | 3,592 | 23,823 |
| 2b-demag | 5 | 2,920 | 0,792 | 1,713 | 1,512 | 11,718 |
| 2c-cpp-fold | 18 | 3,818 | 3,476 | 0,045 | 0,021 | 5,499 |

Na obu gałęziach RF po 492 punkty dominuje publikacja wyników.
Przy ocenie następnej optymalizacji trzeba oddzielnie mierzyć koszt
zapisu, koszt iteracji i czas całego przebiegu. Gęsty solver Hilla
korzysta z hybrydowego `cusolverDnXgeev`. Łączna liczba transferów
CUPTI obejmuje pracę bibliotek i może przekraczać liczbę jawnych kopii
w kodzie Fullmag. Wyniki dotyczą zarządzanego środowiska DEV.

(gpu-orbit-limitations)=
## Ograniczenia i kryteria odbioru

Wynik dotyczy tylko zbadanych siatek, obcięć i sektorów. Ograniczony wycinek
widma nie dowodzi stabilności wobec wszystkich zaburzeń. Wielokrotne
wartości własne mogą rozszczepiać się przy małym błędzie wstecznym.
Należy wtedy sprawdzić rząd, kierunek fazy i separację. Publikacja
wyniku wymaga kompletu certyfikatów orbity i każdej żądanej analizy.
Poza zakresem pozostają analiza wielokartowa, automatyczna klasyfikacja
bifurkacji i generalizacja na falowody.

(gpu-orbit-scientific-bibliography)=
## Literatura

- T. L. Gilbert, *A phenomenological theory of damping in ferromagnetic materials*,
  [IEEE Transactions on Magnetics 40, 3443–3449](https://doi.org/10.1109/TMAG.2004.836740).
- F. J. Muñoz-Almaraz i in., *Continuation of periodic orbits in conservative and Hamiltonian systems*,
  [Physica D 181, 1–38](https://doi.org/10.1016/S0167-2789(03)00097-6).
- J. C. Slonczewski, *Current-driven excitation of magnetic multilayers*,
  [Journal of Magnetism and Magnetic Materials 159, L1–L7](https://doi.org/10.1016/0304-8853(96)00062-5).
- T. Detroux i in., *The harmonic balance method for bifurcation analysis of large-scale nonlinear mechanical systems*,
  [Computer Methods in Applied Mechanics and Engineering 296, 18–38](https://doi.org/10.1016/j.cma.2015.07.017).

(source-code-index)=
## Indeks źródeł i dowodów

| Plik | Symbol | Zakres dowodu |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_dispersion` | Python, etap 2A |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_frequency_response` | Python, etap 2B |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_auto_oscillator` | Python, etap 2C |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Python, etap 3 |
| `examples/fem_floquet_larmor_stability_gpu.py` | `study` | Przykład 2A GPU i Tier 3 |
| `crates/fullmag-runner/src/solver_runtime/registry.rs` | `resolve_fem_nonlinear_orbit_runtime` | Wybór realizacji etapu |
| `crates/fullmag-ir/src/study.rs` | `NonlinearOrbitParametersIR` | Opis nieliniowej orbity |
| `backends/fem/cpu/frequency_domain/nonlinear/conservative_orbit.cpp` | `bool evaluate_residual` | Wzorzec działania i fazy 2A |
| `backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp` | `continue_driven_orbit_branch` | Wzorzec kontynuacji 2B |
| `backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp` | `bool materialize_and_certify` | Wzorzec LLGS i mocy 2C |
| `backends/fem/cpu/frequency_domain/nonlinear/autonomous_orbit.cpp` | `continue_autonomous_current_branch` | Wzorzec PALC po prądzie |
| `backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp` | `bool prepare_periodic_bloch_demag` | Wzorzec redukcji P2 |
| `backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp` | `solve_floquet_hill` | Wzorzec obcięć i widma |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_chart.cuh` | `void synthesize` | Ruch na sferze i pochodne mapy Lamberta |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` | `void conservative_residual` | Pełne równania zachowawcze i warunki fazy oraz działania |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_conservative.cuh` | `void conservative_certificate` | Działanie i niezależny defekt trójskładowy na przesuniętej siatce |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_newton.cuh` | `void project_jacobian` | Rzut kolumn jakobianu i faktoryzacja LU na CUDA |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/orbit_field.cu` | `evaluate_orbit_field_jvp_spin` | Pochodna pola po wszystkich aktywnych węzłach |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `__global__ void build_hill_matrix_kernel` | Zespolony operator Hilla w ruchomej bazie |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/workspace.cuh` | `void mark_kernel` | Licznik sprzętowy i jawne transfery CUDA |
| `native/include/fullmag_fem_nonlinear_gpu.h` | `fullmag_fem_backend_solve_conservative_orbit_gpu_v1` | Wersjonowane potwierdzenie wykonania w FP64 |
| `crates/fullmag-runner/src/native_fem/nonlinear_gpu_execution.rs` | `execution_json` | Kontrola i serializacja potwierdzenia |
| `crates/fullmag-cli/src/stage_cuda_trace.rs` | `StageCudaTrace` | Opcjonalny zapis zdarzeń CUPTI dla etapu CLI |
| `backends/fem/tests/frequency_domain/gpu_harmonic_balance_contract.cpp` | `void solve` | Testy stożka, równika, zmiany działania i słabego pola |
| `backends/fem/tests/frequency_domain/gpu_hbm_linearization.cu` | `verify_gpu_hbm_linearization` | Różnica centralna i wszystkie wiersze pochodnej w 2A |
| `examples/validation/check_fem_2a_larmor.py` | `_physical_orbit_check` | Niezależna kontrola z próbek i mas elementów P1 |
| `scripts/docker_dev_mpi.py` | `_save_session_input` | Skrypt wejściowy i identyfikacja pojedynczej próby CLI |
| `backends/fem/gpu/cuda/runtime/cuda_activity_trace.cpp` | `const char *memory_space_field` | Rozróżnienie alokacji CUDA na urządzeniu, hoście i w pamięci zarządzanej |
| `examples/validation/check_fem_nonlinear_cuda_trace.py` | `check_stage` | Porównanie sprzętowego śladu kerneli i transferów z licznikami solwera |
| `examples/validation/analyze_fem_2a_preconditioner.py` | `class UniformTangent` | Niezależna pochodna kierunkowa i porównanie preconditionerów GMRES dla przyjętej orbity jednorodnej. |
| `packages/fullmag-py/tests/test_fem_2a_preconditioner.py` | `test_exact_matrix_free_tangent_and_frozen_metric` | Wpływ początku fazy i nierównych mas na kierunkową pochodną oraz residuum po rozwiązaniu. |
| `examples/validation/fem_floquet_larmor_full_gpu.py` | `study` | Pełne widmo 28 mnożników przy 14 aktywnych węzłach oraz próba obcięcia K=9 i K+1=10. |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_continuation.cuh` | `secant_predictor` | Sieczna na dwóch zaakceptowanych stanach i błąd kroku po powrocie do SI |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_continuation.cuh` | `arclength_plane` | Znormalizowane równanie hiperpłaszczyzny i jego wiersz jakobianu |
| `backends/fem/src/frequency_domain/driven_branch.hpp` | `DrivenOrbitBranchResult run` | Wspólny cykl sterowania amplitudą, krokami PALC, anulowaniem i nawrotami |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/driven_orbit.cu` | `continue_driven_orbit_branch` | Odrębne wywołanie korektora CUDA i rozdzielenie awarii od odmowy numerycznej |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven.cuh` | `DrivenSystem` | Stan współczynników na urządzeniu, stała częstość i korektor pseudołukowy |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven_kernels.cuh` | `driven_residual` | Pełne równanie Gilberta z obiema kwadraturami pompy |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven_kernels.cuh` | `driven_jacobian` | Pochodna projekcji, prędkości i pola przy zadanej fazie RF |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_driven_kernels.cuh` | `driven_certificate` | Lokalny i globalny defekt trójskładowy na przesuniętej siatce |
| `backends/fem/src/frequency_domain/driven_orbit_abi.cpp` | `trace_driven_orbit_impl` | Mapy klas i zapis przyjętych punktów 2B przy rozdzielonych dostawcach pola |
| `native/include/fullmag_fem_nonlinear_gpu.h` | `fullmag_fem_backend_trace_driven_orbit_gpu_v2` | Rodzaj faktoryzacji, liczba prawych stron, tolerancja i największe residuum |
| `backends/fem/tests/frequency_domain/gpu_driven_linearization.cu` | `verify_gpu_driven_linearization` | Porównanie pochodnych dla RF, częstości i łuku oraz powtórzenie predyktora |
| `backends/fem/tests/frequency_domain/gpu_driven_orbit_contract.cpp` | `observe` | Niezależna kontrola trzech składowych przy obu zwrotach rotacji i różnych fazach |
| `backends/fem/gpu/cuda/runtime/cuda_activity_trace.cpp` | `start_cuda_activity_trace` | Zdarzenia urządzenia przy długiej gałęzi RF oraz wielu analizach Hilla |
| `backends/fem/tests/frequency_domain/gpu_hbm_derivatives.cuh` | `check_hbm_derivatives` | Różnice centralne dla czterech kierunków, w tym osobnej ostatniej kolumny |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `build_potential_map` | Klasy Dirichleta i translacje potencjału z zachowaniem środków krawędzi P2 |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `OrbitFieldLinearOps::prepare_base` | Operator pola okresowej orbity w Γ i przygotowanie rzeczywistej faktoryzacji Poissona |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `OrbitFieldLinearOps::prepare_periodic_bloch` | Złożenie operatorów P1 i P2 z zespolonymi fazami ze znakiem Q |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/orbit_field_linear.cu` | `__global__ void residual_real_kernel` | Niezależna kontrola rzeczywistych rozwiązań dla każdej prawej strony |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/orbit_field_linear.cu` | `__global__ void residual_complex_kernel` | Kontrola zespolonych rozwiązań Poissona na urządzeniu |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_internal.cuh` | `launch_periodic_cell_tangent_directions` | Partie wektorów stycznych na aktywnych klasach magnetycznych |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_operator.cu` | `__global__ void assemble_periodic_cell_generator_chunk_kernel` | Zespolona wariacja we współrzędnych ruchomej bazy |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_operator.cu` | `__global__ void build_periodic_cell_hill_matrix_kernel` | Wszystkie harmoniczne czasowe z jednym sektorem przestrzennym Q |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_eigensolver.cu` | `solve_fp64_hill_xgeev` | Wariant zespolony z prawymi wektorami własnymi oraz budżetem pamięci GPU i hosta |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp` | `append_independent_column` | Próba rzędu przy dokładaniu niezależnej kolumny do bazy |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp` | `shifted_hill_vector_in_subspace` | Wyrównanie przesuniętych replik i rzut na pełną przestrzeń klastra |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp` | `retain_independent_gamma_modes` | Wspólna kontrola rang wektorów po przesunięciu częstotliwościowym |
| `crates/fullmag-ir/src/study.rs` | `nonlinear_fem_gpu_stage` | Rozróżnienie metody i reżimu przed wyborem wykonawcy |
| `crates/fullmag-runner/src/driven_frc.rs` | `run_driven_frc` | Publikacja historii gałęzi RF oraz dowodu wykonania |
| `crates/fullmag-runner/src/native_fem/nonlinear_gpu_execution.rs` | `attach_poisson_receipt` | Porównanie oczekiwanych i faktycznych rozwiązań Poissona z kontrolą residuum |
| `examples/fem_floquet_frc_stability_gpu.py` | `study` | Gałąź wymuszona i stabilność na trzech odcinkach |
| `examples/validation/fem_forced_2b_periodic_q_gpu.py` | `study` | Okresowa gałąź RF ze stabilnością Blocha bez demagnetyzacji |
| `examples/validation/fem_forced_2b_bloch_demag_gpu.py` | `study` | Cztery sektory perturbacji wokół orbity przy 13,9 GHz z potencjałem P2 |
| `examples/validation/check_fem_finite_frc_stability.py` | `check_finite_frc_stability` | Niezależne całkowanie równania wariacyjnego dla skończonego FRC |
| `examples/validation/check_fem_forced_2b_oracle.py` | `check` | Porównanie historii PALC i pełnych wielozbiorów zwracanych mnożników |
| `examples/validation/check_fem_forced_2b_bloch_demag.py` | `check_bloch_demag` | Kontrola siatki, operatora i wszystkich 24 mnożników z niezależnym Poissonem |
| `examples/validation/compare_fem_nonlinear_branches.py` | `compare_branches` | Porównanie pełnych próbek na tej samej siatce oraz dopasowanie z krotnościami |
| `backends/fem/tests/frequency_domain/gpu_orbit_field_contract.cpp` | `void run_periodic_poisson_contract` | Złożenie i odtworzenie sektora, obie części wariacji, kontrola stanu po odmowie |
| `backends/fem/tests/frequency_domain/gpu_floquet_hill_contract.cpp` | `periodic_gpu_operator_preserves_polarization_under_time_rescaling` | Złożenie macierzy Hilla i porównanie K=2 i 3 dla obu znaków oraz czterech skal czasu |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `std::vector<std::size_t> match_gpu_hill_spectra` | Dopasowanie linii na obu obcięciach, sprawdzenie polaryzacji oraz rzędu |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp` | `basis_invariant_subspace_mismatch` | Obustronny błąd rzutu po ortonormalizacji bazy klastra |
| `crates/fullmag-runner/src/native_fem/nonlinear_gpu_execution.rs` | `execution_with_poisson` | Kontrola liczby prawych stron oraz obu rozwiązań widmowych przed publikacją |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `void factor_spd_real` | Sprawdzenie dodatniej określoności masy w sektorze Γ |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `void factor_spd_complex` | Hermitowska macierz masy przy ustalonym niezerowym Q |
| `backends/fem/tests/frequency_domain/gpu_orbit_field_contract.cpp` | `void run_consistent_mass_positive_definite_rejection_contract` | Ujemna forma masy w niezależnych kontekstach rzeczywistym i zespolonym |
| `examples/validation/_fem_execution_attestation.py` | `require_hill_device` | Tożsamość urządzenia każdego widma względem źródła gałęzi |
| `packages/fullmag-py/tests/test_fem_forced_2b_bloch_demag_checker.py` | `test_checker_rejects_an_individually_valid_spectrum_from_another_gpu` | Odrzucenie pojedynczego widma z innej karty mimo wewnętrznie zgodnego rekordu |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_dc_hill_dimensions` | Zgodność pasma i pracy pola z siatką faz, wymiarem i ścieżką wykonania pełnego 2C |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_gpu_hill_identity` | Zgodność urządzenia, wykonawcy i rodzaju orbity przed wykrywaniem zmiany stabilności |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_complete_dc_spectrum_binds_band_and_field_work` | Kontrola parametrów pełnego widma, błędnych liczników oraz starszego formatu CPU |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `_dc_sample` | Rozdzielczość wzrostu i zaniku względem zmierzonej odległości fazy od jedności |
| `packages/fullmag-py/tests/test_parametric_stability.py` | `test_dc_resolved_decay_survives_phase_tolerance_and_a_repeated_neutral_pair` | Niezależność zaniku od progu akceptacji z zachowaniem nierozdzielonej podwójnej fazy |
| `backends/fem/tests/frequency_domain/gpu_floquet_hill_contract.cpp` | `analytic_synthetic_modes` | Dokładne rozwiązanie dwóch składowych kołowych przy obu kierunkach obrotu pompy |
| `backends/fem/tests/frequency_domain/forced_bloch_demag_contract.hpp` | `void check_periodic_demag_branch` | Identyczna siatka, źródło PALC i cztery niezależne sektory w testach obu ABI |
| `backends/fem/tests/frequency_domain/gpu_driven_orbit_contract.cpp` | `static void verify` | Wykonanie wymuszonej gałęzi i obu pasm Hilla na GPU z kontrolą prawej strony każdej fazy |
| `examples/validation/check_fem_forced_2b_operator_mutations.py` | `check_operator_mutations` | Powtórne całkowanie przy trzech błędnych skalach demagnetyzacji oraz błędnym wyborze sektora |
| `backends/fem/tests/frequency_domain/gpu_driven_linearization.cu` | `bool verify_gpu_driven_cell_seed` | Niezależna kontrola pola, jakobianu i pierwszego kroku w zerze amplitudy RF na siatce 66 węzłów |
| `examples/validation/check_fem_forced_2b_operator_mutations.py` | `zero_pump_metrics` | Niezależna rekonstrukcja jakobianu i poprawki 350 współczynników z operatorów elementowych |
| `backends/fem/core/fem_material_runtime.cpp` | `bool compute_ms_weighted_nodal_mass` | Skupione masy magnetyczne przed zsumowaniem klas, wspólne dla orbit i sektorów |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `void build_real_poisson` | Synchronizacja źródła MFEM i odzysk pola przez sprzężenie z masą lub kwadraturę materiałową |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp` | `void build_complex_poisson` | Ważenie fazą źródła P2 przy niezerowym Q i kontrola jednorodności aktywnego materiału |
| `backends/fem/shared/frequency_domain/nonlinear/orbit_phase_shift.hpp` | `find_orbit_phase_shift` | Wspólny wybór jednego obrotu z korelacji harmonicznych obu kotwic |
| `backends/fem/src/frequency_domain/autonomous_branch.hpp` | `bool accept` | Zapis przyjętego prefiksu, znaku prądu i trójki punktów otaczających zawrócenie |
| `backends/fem/src/frequency_domain/autonomous_orbit_abi.cpp` | `trace_autonomous_orbit_impl` | Przygotowanie źródła i rozdzielenie dostawców LLGS dla CPU i GPU |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/autonomous_orbit.cu` | `continue_autonomous_current_branch` | Akceptacja ustalonych kotwic i ponowienia korektora przy zachowaniu znaku prądu |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous.cuh` | `double initialize_pair` | Wspólne skale, faza i ponowna certyfikacja obu kotwic |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous.cuh` | `Result fixed` | Wyznaczenie częstości i orbity przy zadanym prądzie |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_kernels.cuh` | `void autonomous_residual` | Rzut pełnej prędkości LLGS do współrzędnych Lamberta |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_kernels.cuh` | `void autonomous_jacobian` | Pochodna metryki, momentów, częstości i prądu w kroku Newtona |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_kernels.cuh` | `void autonomous_phase` | Wiersz warunku fazowego ze styczną bieżącej kotwicy |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_certificate.cuh` | `void autonomous_certificate` | Kontrola trzech składowych LLGS, styczności momentu i bilansu mocy |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_autonomous_certificate.cuh` | `void anchor_correlations` | Ważone korelacje i jeden kąt dla wszystkich aktywnych węzłów |
| `backends/fem/tests/frequency_domain/gpu_autonomous_linearization.cu` | `verify_gpu_autonomous_linearization` | Sprawdzenie pochodnych dla stałego prądu i korektora PALC poza rozwiązaniem |
| `backends/fem/tests/frequency_domain/gpu_autonomous_orbit_contract.cpp` | `void solve` | Niezależna rotacja, dwie fazy początkowe, prąd obu znaków i kontrola odrzuconych prób |
| `backends/fem/tests/frequency_domain/nonlinear_dc_fixture.hpp` | `inline double density` | Analityczne zależności wyłącznie do porównania w testach CPP i SOT |
| `examples/validation/check_fem_autonomous_2c_fold.py` | `solve_fold` | Ekstremum prądu na rzeczywistej siatce z warunkiem osobliwości układu i kontrolą łańcucha Jordana |
| `packages/fullmag-py/tests/test_fem_autonomous_2c_fold.py` | `test_minimum_separates_phase_eigenvector_from_generalized_direction` | Kontrola niezależnego punktu zwrotnego i rzędu kierunków neutralnych |
| `examples/validation/check_fem_autonomous_2c_fold.py` | `check_phase_sections` | Odtwarza przesunięcie wzdłuż stycznej fazy z pełnych próbek każdej zaakceptowanej orbity |
| `packages/fullmag-py/tests/test_fem_autonomous_2c_fold.py` | `test_axial_phase_section_allows_global_time_translation_only` | Weryfikuje wspólne przesunięcie początku czasu, dryf pojedynczego punktu i odwrócenie zwrotu |
| `backends/fem/tests/frequency_domain/gpu_autonomous_orbit_contract.cpp` | `void verify_cpp_step` | Niezależna kontrola metryki, płaszczyzny siecznej i orientacji na całej osiowej gałęzi CPP |
| `backends/fem/shared/frequency_domain/nonlinear/floquet_hill_refinement.hpp` | `double polarization_cluster_mismatch` | Sprawdzenie polaryzacji pojedynczych linii, wspólnych pasm i niezależności całych podprzestrzeni w obu geometriach |
| `backends/fem/tests/frequency_domain/gpu_floquet_hill_contract.cpp` | `void refinement_preserves_complete_eigenspaces` | Obrót dubletu, odległa linia wymiany, utrata rzędu, granica pamięci i podmiana poza żądanym zakresem |
| `crates/fullmag-runner/src/orbit_branch.rs` | `OrbitPublicationTime` | Czas weryfikacji i trwałego zapisu zaakceptowanych punktów obu kontynuacji w funkcji zwrotnej hosta |
| `examples/validation/analyze_fem_2b_preconditioner.py` | `class DrivenProduct` | Macierzowo swobodna pochodna LLG z polem P1/P2 oraz zamrożone bloki harmoniczne w 2B |
| `packages/fullmag-py/tests/test_fem_2b_preconditioner.py` | `test_frozen_operator_inverts_all_real_harmonic_pairs` | Dokładność rozwiązania obu kwadratur w granicy nieruchomej i kontrola wkładu pola Poissona |
| `examples/validation/_fem_newton_probe.py` | `solve_probe` | Wspólny budżet iteracji i pomiar rzeczywistego residuum GMRES dla 2A i 2B |
| `backends/fem/gpu/frequency_domain/nonlinear/orbit_field.cpp` | `validate_autonomous_torque` | Maski elementów i węzłów, wersje CPP i SOT oraz podpisany prąd odniesienia |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/orbit_field.cu` | `void evaluate_orbit_torque_spin` | Moment CPP albo SOT po rozwiązaniu równania Gilberta w danym węźle |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/orbit_field.cu` | `void evaluate_orbit_torque_jvp_spin` | Pochodna momentu przy ustalonym prądzie, w tym zależność kątowa CPP |
| `backends/fem/tests/frequency_domain/gpu_orbit_field_contract.cpp` | `run_current_torque_contract` | Kontrola obu znaków prądu, masek materiałowych, momentu i jego pochodnej |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `FloquetHillStatus solve_floquet_hill` | Rozróżnienie krotności algebraicznej i niezależnych kierunków neutralnych dla obu pasm |
| `backends/fem/tests/frequency_domain/nonlinear_dc_fixture.hpp` | `void attach_cpp_pair` | Dwa oddzielne obszary CPP z wymianą wewnętrzną |
| `backends/fem/tests/frequency_domain/gpu_floquet_hill_contract.cpp` | `void verify_gpu_2c_hill` | Prąd punktu PALC, zachowanie faz i amplitud oraz odmowa przy wadliwej krotności |
| `crates/fullmag-plan/src/lib.rs` | `plan_floquet_stability_from_auto_oscillator_source` | Zgodność wybranego urządzenia i planu źródłowego LLGS z analizą stabilności |
| `crates/fullmag-plan/src/tests.rs` | `auto_oscillator_floquet_reuses_and_authenticates_the_accepted_fem_plan` | Próba niezgodności urządzenia analizy i źródła |
| `crates/fullmag-runner/src/native_fem/autonomous_orbit.rs` | `trace_autonomous_orbit` | Zgodność jawnej ścieżki ABI z przygotowanym urządzeniem i podpisanymi kotwicami |
| `crates/fullmag-runner/src/autonomous_orbit.rs` | `run_autonomous_orbit` | Pełne dane o urządzeniu i wykonaniu po zakończeniu gałęzi |
| `crates/fullmag-runner/src/floquet_stability.rs` | `require_same_gpu_identity` | Tożsamość urządzenia w analizie Hilla i gałęzi źródłowej prądu stałego |
| `examples/validation/_fem_autonomous_2c_gpu.py` | `require_2c_gpu_autonomous_execution` | Walidacja dowodów wykonania dla całej gałęzi prądowej |
| `examples/validation/_fem_autonomous_2c_gpu.py` | `require_2c_gpu_hill_execution` | Sprawdzenie wykonawcy DC, źródła, licznika Poissona i dwóch obliczeń widma |
| `packages/fullmag-py/tests/test_fem_autonomous_2c_gpu.py` | `test_2c_gpu_examples_are_self_contained_and_match_cpu_problem_ir` | Tożsamość modelu fizycznego z wariantem CPU dla pięciu zamkniętych skryptów |
| `examples/validation/fem_autonomous_2c_cpp_fold_gpu.py` | `study` | Gałąź CPP po obu stronach minimum prądu |
| `examples/validation/fem_autonomous_2c_cpp_gradient_gpu.py` | `study` | Niejednorodna orbita CPP przy liniowym gradiencie energii anizotropii |
| `examples/validation/fem_autonomous_2c_cpp_tilted_gpu.py` | `study` | Niekołowa orbita CPP ze stałym polem poprzecznym |
| `examples/validation/fem_autonomous_2c_cpp_demag_gpu.py` | `study` | CPP ze sprzężeniem magnetostatycznym |
| `examples/validation/fem_autonomous_2c_sot_gpu.py` | `study` | Autonomiczny oscylator z momentem SOT |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/orbit_field.cu` | `void evaluate_current_torque` | Wspólny lokalny operator momentu i jego pochodnej dla CPP i SOT |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `bool resolve_physical_phase` | Sprawdzenie prostego, centralnego kierunku fazy na niezmienionej macierzy Hilla |
| `backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu` | `void phase_projection_residual_kernel` | Wektor różnicy między fizyczną styczną a jej rzutem na mod neutralny |
| `packages/fullmag-py/tests/test_fem_nonlinear_cuda_trace.py` | `test_dc_hill_rejects_lost_or_spurious_phase_projection` | Wymagany komplet sprawdzeń fazy dla K i K+1 w śladzie wykonania |
| `crates/fullmag-runner/src/native_fem/floquet_hill.rs` | `gpu_executor` | Wspólny wybór silnika i weryfikacja wykonawcy DC w dekoderze |
| `crates/fullmag-runner/src/native_fem/floquet_hill.rs` | `require_dc_poisson_work` | Kontrola liczby prawych stron Poissona na podstawie zweryfikowanej liczby wywołań pola |
| `examples/validation/_fem_autonomous_2c_phase.py` | `phase_directions` | Niezależna rekonstrukcja wektora fazowego z ramek Zarr w obu pasmach |
| `packages/fullmag-py/tests/test_fem_autonomous_2c_phase.py` | `test_close_to_neutral_but_wrong_direction_fails_projection` | Odrzucenie linii bliskiej zeru o niezgodnym kierunku |
| `examples/validation/_fem_hill_subspaces.py` | `compare_hill_bands` | Odtworzenie widm w obu pasmach po zróżniczkowaniu trójskładnikowego równania ruchu |
| `examples/validation/_fem_hill_subspaces.py` | `_refinement` | Porównanie podprzestrzeni K i K+1 metodą SVD dla zamkniętych orbit 2A i 2C |
| `packages/fullmag-py/tests/test_fem_autonomous_2c_phase.py` | `test_full_hill_subspace_rejects_lost_rank_and_polarization` | Utrata rzędu i polaryzacji przy zgodnych wartościach własnych |
| `examples/validation/check_fem_2a_larmor.py` | `_larmor_subspaces` | Dwie polaryzacje każdego modu wymiany P1 i neutralny dublet Larmora |
| `examples/validation/_fem_hill_subspaces.py` | `_replicas` | Surowe częstości oraz obie przesunięte kopie czasowe |
| `packages/fullmag-py/tests/test_fem_2a_larmor_checker.py` | `test_larmor_replicas_require_both_raw_rates_and_the_opposite_fourier_shift` | Kontrola znaków przesunięcia wykładnika i harmonicznej |
| `examples/validation/check_fem_autonomous_2c_fold.py` | `axial_samples` | Odczyt wszystkich składowych P1 z zaakceptowanych prób CPP |
| `examples/validation/analyze_fem_2c_preconditioner.py` | `class RotatingProduct` | Działanie jakobianu bez tworzenia pełnej macierzy i pomiar skuteczności bloków LU przy minimum prądu CPP |
| `packages/fullmag-py/tests/test_fem_2c_preconditioner.py` | `test_phase_and_current_border_removes_a_simple_fold_kernel` | Kontrola rzędu przy stałym prądzie i po dodaniu warunku siecznej |
| `examples/validation/_fem_execution_attestation.py` | `require_orbit_point_identity` | Kontrola parametrów gałęzi w atrybutach Zarr i w każdym odczytanym manifeście punktu przed wydaniem końcowego potwierdzenia |
| `examples/validation/_fem_execution_attestation.py` | `_require_point_publication` | Zgodność liczby publikacji z historią PALC i przedziału ich trwania z pomiarem wywołania GPU |
| `packages/fullmag-py/tests/test_fem_forced_2b_bloch_demag_checker.py` | `test_checker_rejects_resealed_spectra_from_an_inconsistent_frc_point` | Podmiana skrótu próbek lub tożsamości w źródle mimo ponownego przeliczenia skrótu punktu w widmach |
| `crates/fullmag-runner/src/floquet_orbit_source.rs` | `validate_gpu_publication` | Sprawdzenie liczby punktów, czasu wywołania GPU i publikacji przy otwieraniu źródła przez analizę Hilla |
| `crates/fullmag-runner/src/floquet_orbit_source.rs` | `validate_branch_attributes` | Powiązanie atrybutów zapisu z pierwotną tożsamością punktów przed odczytem próbek |
| `scripts/docker_dev_mpi.py` | `_verified_package` | Porównanie plików CLI i FEM z pakietem przypisanym do uruchomienia przed zapisem sesji i po nim |
| `examples/validation/check_fem_nonlinear_cuda_trace.py` | `_check_runtime` | Zgodność tożsamości pakietu z metadanymi sesji i zapisem kontroli po obliczeniach |
