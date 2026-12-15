# Dyspersyjne zagadnienie własne częstotliwości — FEM CPU

(problem-statement)=

Szukamy zespolonych częstotliwości własnych magnetyzowania wokół równowagi statycznej sprzężonej z pasywną domeną sprężystą. Sprzężenie zwrotne wyeliminowanych drgań tworzy wymierną zależność operatora magnetycznego od częstotliwości. Mody magnetyczne i mechaniczne hybrydyzują w pobliżu rezonansów.

(governing-equations)=

Przy konwencji $\exp(+\mathrm i\omega t)$ sprzężone równania FEM mają postać

```{math}
:label: dispersive-coupled
\begin{aligned}
Z_m(\omega)\psi+K_{qu}u&=0,\qquad
Z_m(\omega)=A_{qq}+\mathrm i\omega(G_{qq}+D_{qq}),\\
K_{uq}\psi+Z_u(\omega)u&=0,\qquad
Z_u(\omega)=K_{uu}+\mathrm i\omega D_{uu}-\omega^2 M_{uu}.
\end{aligned}
```

Statyczne pole demagnetyzujące i jego podłużna poprawka stycznego hesjanu
są obliczane dla dostarczonej równowagi w sektorze $\mathbf k=\mathbf 0$.

```{math}
:label: dispersive-demag-equilibrium
\mathbf H_{\mathrm{demag},0}
=\mathcal H_{\mathrm{demag}}(\mathbf m_0;\mathbf k=\mathbf 0,\Gamma_{\mathrm{out}}).
```

Gdy plan zawiera sprzężenia prędkościowe Barnetta, bloki $K_{qu}$ oraz
$K_{uq}$ zawierają ich wkład proporcjonalny do $\mathrm i\omega$.

Jeżeli $Z_u(\omega)$ jest odwracalne, eliminacja $u$ daje

```{math}
:label: dispersive-schur
T(\omega)\psi=0,\qquad
T(\omega)=Z_m(\omega)-K_{qu}Z_u(\omega)^{-1}K_{uq}.
```

Dla komórki periodycznej wektor $\mathbf k$ jest rzeczywisty i leży w podprzestrzeni osi periodycznych. Obwiednie magnetyczna i sprężysta spełniają periodyczne więzy węzłowe, a pole fizyczne otrzymujemy po pomnożeniu przez $\exp(-\mathrm i\mathbf k\cdot\mathbf r)$. W słabych formach obu przestrzeni używamy operatora

```{math}
:label: dispersive-bloch-gradient
\mathcal D_{\mathbf k}\varphi=\nabla\varphi-\mathrm i\mathbf k\,\varphi.
```

Zespolone sprzężenie funkcji testowych obowiązuje również w blokach mieszanych. Wszystkie bloki układu i operator Schura odnoszą się do tego samego $\mathbf k$. Statyczny stan $(\mathbf m_0,\mathbf u_0)$ jest stanem komórki w sektorze $\mathbf k=0$, a jego przemieszczenie jest przypięte do certyfikatu równowagi. Wybranie $\mathbf k$ dotyczy wyłącznie małych zaburzeń. Rzeczywista reprezentacja blokowa zachowuje zespolony ołówek. Wektory z EPS są rzutowane na fizyczny sektor zespolony przed oceną dodatniej częstości i certyfikacją Schura.

Dla dynamicznego potencjału obwiedni $\delta\phi_{\mathbf k}$ blok Poissona i jego sprzężenie do magnetyzowania są

```{math}
:label: dispersive-demag-schur
\begin{aligned}
P_{\phi}(\mathbf k)\,\delta\phi_{\mathbf k} + A_{\phi q}(\mathbf k)\,\psi &= 0,\\
Z_m(\omega,\mathbf k) &= A_{qq}(\mathbf k) + \mathrm i\omega(G_{qq}+D_{qq})
  - A_{q\phi}(\mathbf k) P_{\phi}(\mathbf k)^{-1} A_{\phi q}(\mathbf k),\\
A_{q\phi}(\mathbf k) &= -\mu_0 A_{\phi q}(\mathbf k)^H.
\end{aligned}
```

W zapisie słabym $P_{\phi,ij}(\mathbf k)=\int_{\Omega}
(\mathcal D_{\mathbf k}\varphi_i)^*\cdot\mathcal D_{\mathbf k}\varphi_j\,dV$,
a $A_{\phi q,i,(j,b)}(\mathbf k)=-\int_{\Omega_{\mathrm{FM}}}
(\mathcal D_{\mathbf k}\varphi_i)^*\cdot(M_s N_j\mathbf e_{b,j})\,dV$.
Testem jest sprzężony zespolenie wiersz; faza nie jest nakładana po montażu.
Dla jawnego warunku Dirichleta $\delta\phi_{\mathbf k}=0$ na
$\Gamma_{\mathrm{out}}$ macierz $P_{\phi}(\mathbf k)$ jest hermitowska dodatnio
określona. Zatem
$-A_{q\phi}P_{\phi}^{-1}A_{\phi q}=
\mu_0 A_{\phi q}^{H}P_{\phi}^{-1}A_{\phi q}\succeq0$ jest wzajemną,
samoadiungowaną projekcją dynamicznego pola demagnetyzującego.

Dla rzeczywistych materiałów przeciwne sektory spełniają
$P_{\phi}(-\mathbf k)=P_{\phi}(\mathbf k)^*$ oraz
$A_{\phi q}(-\mathbf k)=A_{\phi q}(\mathbf k)^*$.
Wkład Schura jest hermitowski w każdym sektorze. Jest to relacja operatorów,
a nie założenie o identycznym przypisaniu identyfikatorów gałęzi.

```{math}
:label: dispersive-demag-reciprocity
P_{\phi}(-\mathbf k)=P_{\phi}(\mathbf k)^*,\qquad
A_{\phi q}(-\mathbf k)=A_{\phi q}(\mathbf k)^*.
```

Jeżeli $B$ jest numerycznym przybliżeniem $Z_u^{-1}$ i $\|I-Z_uB\|_F<1$,
szereg Neumanna ogranicza normę odwrotności przez
$\|B\|_F/(1-\|I-Z_uB\|_F)$. Użycie odwrotności tego ograniczenia daje
dolną granicę $\sigma_{\min}(Z_u)$. Test dzieli ją przez $\|Z_u\|_F$
i uwzględnia błąd zaokrąglenia FP64 przy odrzucaniu punktów blisko bieguna.

Część urojona $\operatorname{Im}\omega>0$ oznacza zanik amplitudy. Rozwiązanie przy biegunie $Z_u^{-1}$ lub z zerowym śladem magnetycznym wymaga osobnego traktowania. Operator $T$ oraz zrekonstruowane sprzężone równania muszą przejść niezależne kontrole rezyduum. Rezyduum akustyczne normujemy przez sumę iloczynów norm bloków $K_{uu}$, $\omega D_{uu}$, $\omega^2 M_{uu}$ z normą $u$ oraz bloków sprzężenia z normą $\psi$. Taka skala obowiązuje również wtedy, gdy symetria modu sprawia, że $K_{uq}\psi$ znika.

Dokładne jednowymiarowe odniesienie HBAR dla izotropowej fali SH stosuje
zespolony moduł Kelvina–Voigta, a nie sam moduł statyczny:

```{math}
:label: hbar-kelvin-voigt
C^*(\omega)=\rho c_s^2(1+\mathrm{i}\omega\tau_{\mathrm{KV}}),\qquad
q^2(\omega)=\frac{\rho\omega^2}{C^*(\omega)}-k_{\parallel}^2.
```

Przy propagacji normalnej $k_{\parallel}=0$ i swobodnym dnie warstwy o
grubości $L$ rozwiązanie spełniające $t(L)=0$ daje współczynniki przeniesienia
od amplitudy $a$ na swobodnej powierzchni do interfejsu. Dla podparcia
utwierdzonego dolna granica spełnia $u(L)=0$.

```{math}
:label: hbar-layer-transfer
\begin{aligned}
u_{\mathrm{int}}&=\cos(qL)\,a,
&t_{\mathrm{int}}&=-C^*(\omega)q\sin(qL)\,a,
&&\text{dno swobodne},\\
u_{\mathrm{int}}&=\sin(qL)\,a,
&t_{\mathrm{int}}&=+C^*(\omega)q\cos(qL)\,a,
&&\text{dno utwierdzone}.
\end{aligned}
```

W implementacji dla dna utwierdzonego oba współczynniki są dzielone przez
wspólny $qL$. To usuwa removable zero i zachowuje fizyczny iloraz DtN.
Dodatni znak trakcji dla podparcia utwierdzonego wynika z konwencji
$t=-C^*u'(0)$: pochodna rozwiązania $\sin(q(L-z))$ w interfejsie jest
ujemna. Powierzchniowa masa arealna $\mu_s$ wnosi dynamiczną sztywność
$-\mu_s\omega^2$:

```{math}
:label: hbar-dtn
D_{\mathrm{HBAR}}(\omega)
=\frac{t_{\mathrm{int}}}{a}
-\mu_s\omega^2\frac{u_{\mathrm{int}}}{a},\qquad
Z_{\mathrm{DtN}}(\omega)
=\frac{t_{\mathrm{int}}}{u_{\mathrm{int}}}-\mu_s\omega^2.
```

W ołówku używamy bezdzieleniowej postaci
$D_{\mathrm{HBAR}}=t_{\mathrm{int}}/a-\mu_s\omega^2u_{\mathrm{int}}/a$.
Iloraz DtN ma bieguny przy zerach $u_{\mathrm{int}}$; transferowa postać
charakterystyczna nie zamienia ich w pozorne pierwiastki własne. Tłumienie
pasywne przy konwencji $\exp(+\mathrm{i}\omega t)$ przesuwa częstotliwości do
$\operatorname{Im}\omega>0$.

W małym, zredukowanym teście hybrydyzacji sprzęgamy jedną współrzędną
magnetyczną z wybraną gałęzią akustyczną przez holomorficzny ołówek
$2\times2$:

```{math}
:label: hbar-hybrid-pencil
F(\omega)=\begin{bmatrix}
\omega_m^2-\omega^2+2\mathrm{i}\gamma_m\omega & g\\
g & s_n D_{\mathrm{HBAR}}(\omega)/\mu_{\mathrm{ref}}
\end{bmatrix},\qquad
\mu_{\mathrm{ref}}=\rho L+\mu_s.
```

Stały, bezwymiarowy $s_n$ normalizuje nachylenie wybranej bezstratnej gałęzi
akustycznej do $-2\omega_n$ w nieobciążonej częstotliwości. Dla dna
swobodnego pochodna sztywności przy tej częstotliwości zawiera masę modalną
$\rho L+2\mu_s$ (czynnik dwa wynika z pochodnej $-\mu_s\omega^2u$), zatem
$s_n=2(-1)^n\mu_{\mathrm{ref}}/(\rho L+2\mu_s)$. Sprzężenie $g$ ma jednostkę
$\mathrm{s^{-2}}$. Ołówek służy wyłącznie do niezależnego sprawdzenia solvera;
nie jest montowany z bloków FEM ani przyjmowany przez aktualne DSL.

Znak nachylenia transferu zmienia się między kolejnymi nadtonami. Przy
$g\ne0$ stały $s_n$ obowiązuje tylko w otwartym paśmie wybranego modu.
Granicami dla $|\operatorname{Re}\omega|$ są dwie sąsiednie częstości
zer przemieszczenia warstwy bez strat,
$c_s\sqrt{k_{\parallel}^2+((n\pm 1/2)\pi/L)^2}$.
Cały kontur musi leżeć w jednym takim paśmie. To ograniczenie dziedziny
modelu zachowuje holomorficzność wewnątrz pasma. Użycie $s_n$ na sąsiedniej
gałęzi może wytworzyć pozorny wzrost nawet w układzie bez strat.
Dla $g=0$ stały mnożnik nie zmienia zer transferu i ograniczenie nie obowiązuje.

Dla ogólnego holomorficznego macierzowego $F(z)$ referencyjny solver CPU
wylicza momenty Beyna po zamkniętym konturze $\mathcal C$ i rzutuje problem
na podprzestrzeń momentu zerowego:

```{math}
:label: hbar-beyn-moments
A_0=\frac{1}{2\pi\mathrm{i}}\oint_{\mathcal C}F(z)^{-1}V\,dz,\qquad
A_1=\frac{1}{2\pi\mathrm{i}}\oint_{\mathcal C}zF(z)^{-1}V\,dz,\qquad
B=U^*A_1W\Sigma^{-1},\quad A_0=U\Sigma W^*.
```

Na każdym boku stosujemy taką samą liczbę węzłów Gaussa–Legendre’a.
W pierwszym momencie odejmujemy od $z$ środek prostokąta. Przywracamy
go po diagonalizacji, co ogranicza stratę cyfr dla małego rozszczepienia
wokół dużej częstości nośnej.

Wzory powyżej dotyczą macierzy fizycznej. W obliczeniach numerycznych
jednostki poszczególnych równań i współrzędnych mogą się różnić.
Przed całkowaniem dzielimy wiersze przez ich maksymalne moduły
na środkach czterech boków, a następnie tak samo skalujemy kolumny
macierzy z przeskalowanymi wierszami. Zerowa skala oznacza osobliwość
na konturze. Te same dodatnie dzielniki stosujemy na całym konturze
i w korektorze. Stałe skalowanie zachowuje holomorficzność i położenie
zer wyznacznika. Rząd, wektory osobliwe i `scaled_residual` odnoszą się
do tak zrównoważonej macierzy.

Każdy kandydat jest poprawiany rzutowanym
Newtonem i zwracany wyłącznie po przejściu skalowanego residuum
wartości osobliwej. Używany wskaźnik jest zdefiniowany jako

```{math}
:label: hbar-scaled-residual
\begin{aligned}
s_z&=\max\!\left(|z|,\Delta_R,\Delta_I,1\,\mathrm{s^{-1}}\right),\\
\eta_{\mathrm{scaled}}(z)
&=\frac{\sigma_{\min}(F(z))}
{\max\!\left(\lVert F(z)\rVert_2,
\left|\mathbf{u}_{\min}^{\dagger}F'(z)\mathbf{v}_{\min}\right|s_z\right)},\\
\delta z_{\mathrm{est}}
&=\frac{\sigma_{\min}(F(z))}{\left|\mathbf{u}_{\min}^{\dagger}F'(z)\mathbf{v}_{\min}\right|}\\
&\le \min\!\left(\max\!\left(\varepsilon_{\mathrm{res}}\min(\Delta_R,\Delta_I),
8\varepsilon_{\mathrm{fp}}s_z\right),d_{\partial\mathcal C}/4\right),\\
\frac{\left|\mathbf{u}_{\min}^{\dagger}F'(z)\mathbf{v}_{\min}\right|}
{\lVert F'(z)\rVert_2}&>100\varepsilon_{\mathrm{fp}}.
\end{aligned}
```

Wielkości $\mathbf{u}_{\min}$ i $\mathbf{v}_{\min}$ są lewym i prawym wektorem osobliwym odpowiadającym $\sigma_{\min}$. Akceptacja wymaga zarówno skierowanej pochodnej względem normy $F'$, jak i oszacowania $\delta z_{\mathrm{est}}=\sigma_{\min}/|\mathbf{u}_{\min}^\dagger F'\mathbf{v}_{\min}|$. Tolerancję lokalizacji wyznacza krótszy bok konturu z uwzględnieniem dokładności FP64. Duża częstość nośna sama w sobie nie uzasadnia przyjęcia niepewności porównywalnej z szerokością badanego okna. Dodatkowo niepewność nie może przekraczać jednej czwartej odległości od brzegu konturu. Pochodna centralna używa kroku nominalnego $10^{-6}s_z$, ograniczonego do $10^{-2}$ odległości od najbliższej pionowej krawędzi; mianownik uwzględnia rzeczywistą różnicę zaokrąglonych punktów. Próby Newtona przyjmuje się tylko wewnątrz prostokąta. Zmiana rozmiaru macierzy przez callback jest błędem. Kandydaty scala się jedynie przy nakładających się oszacowaniach niepewności i równoległych lewych oraz prawych wektorach osobliwych do dokładności FP64.

Jest to lokalne residuum i oszacowanie błędu częstotliwości, a nie formalny błąd wsteczny względem rozkładu składników NEP ani dowód kompletności widma. Kontur musi pozostawać w jednej dziedzinie analityczności, z nieosobliwymi próbkami na brzegu i pierwiastkami ściśle wewnątrz. Przestrzeń próbna i kwadratura nadal mogą pominąć korzenie.

(symbols-and-si-units)=

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $Z_m$ | Impedancja magnetyczna. | $\mathrm{J}$ |
| $Z_u$ | Impedancja mechaniczna. | $\mathrm{N\,m^{-1}}$ |
| $\omega$ | Zespolona częstość. | $\mathrm{s^{-1}}$ |
| $\mathbf k$ | Wektor falowy Blocha. | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf r$ | Położenie w komórce. | $\mathrm m$ |
| $\varphi$ | Skalarna funkcja bazowa obwiedni. | $1$ |
| $\mathcal D_{\mathbf k}\varphi$ | Gradient funkcji bazowej z fazą Blocha. | $\mathrm{m^{-1}}$ |
| $\mathbf m_0$ | Magnetyzowanie jednostkowe w równowadze. | $1$ |
| $\mathbf u_0$ | Przemieszczenie statyczne w komórce. | $\mathrm m$ |
| $\psi$ | Magnetyzowanie styczne. | $1$ |
| $u$ | Przemieszczenie. | $\mathrm{m}$ |
| $T$ | Magnetyczny operator NEP po eliminacji. | $\mathrm{J}$ |
| $A_{qq}$ | Hesjan magnetyczny. | $\mathrm{J}$ |
| $G_{qq}$ | Blok giroskopowy. | $\mathrm{J\,s}$ |
| $D_{qq}$ | Blok Gilberta. | $\mathrm{J\,s}$ |
| $K_{qu}$ | Sprzężenie do sektora magnetycznego. | $\mathrm{J\,m^{-1}}$ |
| $K_{uq}$ | Sprzężenie do sektora mechanicznego. | $\mathrm{J\,m^{-1}}$ |
| $K_{uu}$ | Sztywność sprężysta. | $\mathrm{N\,m^{-1}}$ |
| $D_{uu}$ | Tłumienie mechaniczne. | $\mathrm{N\,s\,m^{-1}}$ |
| $M_{uu}$ | Masa FEM. | $\mathrm{kg}$ |
| $P_{\phi}(\mathbf k)$ | Hermitowska sztywność Poissona dla obwiedni Blocha. | $\mathrm m$ |
| $\delta\phi_{\mathbf k}$ | Dynamiczna perturbacja potencjału magnetostatycznego. | $\mathrm A$ |
| $A_{\phi q}(\mathbf k)$ | Sprzężenie źródła potencjału z perturbacją magnetyzowania. | $\mathrm{A\,m}$ |
| $A_{q\phi}(\mathbf k)$ | Sprzężenie potencjału z równaniem magnetycznym równe $-\mu_0 A_{\phi q}^H$. | $\mathrm{J\,A^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni. | $\mathrm{N\,A^{-2}}$ |
| $\Gamma_{\mathrm{out}}$ | Oznaczona nieperiodyczna zewnętrzna granica obszaru Poissona. | $\mathrm{m^2}$ |
| $M_s$ | Magnetyzacja nasycenia. | $\mathrm{A\,m^{-1}}$ |
| $N_j$ | Skalarna funkcja bazowa dla stopnia swobody magnetycznego. | $1$ |
| $\mathbf e_{b,j}$ | Wektor bazy stycznej $b$ w węźle $j$. | $1$ |
| $\Omega$ | Dziedzina Poissona obejmująca próbkę i airbox. | $\mathrm{m^3}$ |
| $\Omega_{\mathrm{FM}}$ | Ferromagnetyczna część dziedziny Poissona. | $\mathrm{m^3}$ |
| $\varphi_i$ | Skalarna funkcja bazowa obwiedni potencjału. | $1$ |
| $\mathbf H_{\mathrm{demag},0}$ | Statyczne pole demagnetyzujące obliczone dla dostarczonej równowagi w sektorze Gamma. | $\mathrm{A\,m^{-1}}$ |
| $\mathcal H_{\mathrm{demag}}$ | Operator obliczający statyczne pole demagnetyzujące z konfiguracji magnetyzowania. | $\mathrm{A\,m^{-1}}$ |
| $dV$ | Miara objętościowa w słabym zapisie trójwymiarowym. | $\mathrm{m^3}$ |
| $t$ | Czas fizyczny w konwencji fazorowej. | $\mathrm s$ |
| $k_x$ | Składowa wektora Blocha wzdłuż osi x w teście płyty. | $\mathrm{m^{-1}}$ |
| $\rho$ | Gęstość masowa płyty. | $\mathrm{kg\,m^{-3}}$ |
| $C_{11}$ | Podłużna stała sprężystości w osi x. | $\mathrm{Pa}$ |
| $B_1$ | Stała sprzężenia heksagonalnego w przykładzie płyty. | $\mathrm{Pa}$ |
| $\eta$ | Współczynnik tłumienia proporcjonalnego do masy. | $\mathrm{s^{-1}}$ |
| $\langle u_x\rangle$ | Średnia objętościowa podłużnej obwiedni przemieszczenia. | $\mathrm m$ |
| $\langle\psi_1\rangle$ | Średnia pierwszej współrzędnej stycznej zaburzenia magnetycznego w płycie. | $1$ |
| $C^*(\omega)$ | Zespolony moduł ścinania Kelvina–Voigta podłoża HBAR. | $\mathrm{Pa}$ |
| $\rho$ | Gęstość objętościowa jednorodnej warstwy HBAR. | $\mathrm{kg\,m^{-3}}$ |
| $c_s$ | Prędkość poprzecznej fali ścinającej w jednorodnej warstwie. | $\mathrm{m\,s^{-1}}$ |
| $\tau_{\mathrm{KV}}$ | Czas relaksacji Kelvina–Voigta. | $\mathrm s$ |
| $q$ | Zespolona składowa normalna liczby falowej SH. | $\mathrm{m^{-1}}$ |
| $k_{\parallel}$ | Rzeczywista liczba falowa równoległa do interfejsu. | $\mathrm{m^{-1}}$ |
| $L$ | Grubość jednorodnej warstwy HBAR. | $\mathrm m$ |
| $a$ | Amplituda bazowa rozwiązania warstwy. | $\mathrm m$ |
| $u_{\mathrm{int}}$ | Przemieszczenie na interfejsie warstwy. | $\mathrm m$ |
| $t_{\mathrm{int}}$ | Traction SH na interfejsie przed dodaniem masy powierzchniowej. | $\mathrm{Pa}$ |
| $Z_{\mathrm{DtN}}$ | Impedancja DtN warstwy SH wraz z wkładem masy powierzchniowej. | $\mathrm{Pa\,m^{-1}}$ |
| $\mu_s$ | Masa powierzchniowa przy interfejsie. | $\mathrm{kg\,m^{-2}}$ |
| $D_{\mathrm{HBAR}}$ | Transferowa sztywność powierzchniowa HBAR przed normalizacją modalną. | $\mathrm{Pa\,m^{-1}}$ |
| $F(\omega)$ | Macierz NEP sprzężonego testu oscylatora i warstwy HBAR. | $\mathrm{s^{-2}}$ |
| $\omega_m$ | Częstość własna niezależnego oscylatora magnetycznego. | $\mathrm{s^{-1}}$ |
| $\gamma_m$ | Szybkość zaniku amplitudy oscylatora magnetycznego. | $\mathrm{s^{-1}}$ |
| $g$ | Znormalizowane sprzężenie kwadratów częstości. | $\mathrm{s^{-2}}$ |
| $s_n$ | Bezwymiarowa normalizacja wybranej gałęzi akustycznej. | $1$ |
| $\mu_{\mathrm{ref}}$ | Referencyjna masa powierzchniowa warstwy i obciążenia. | $\mathrm{kg\,m^{-2}}$ |
| $n$ | Indeks dodatniej gałęzi akustycznej dla swobodnego dna. | $1$ |
| $\mathcal C$ | Zamknięty kontur całkowania solvera NEP. | $\mathrm{s^{-1}}$ |
| $A_0$ | Zerowy moment macierzowego resolwenta na konturze. | $\mathrm s$ |
| $A_1$ | Pierwszy moment macierzowego resolwenta na konturze. | $1$ |
| $V$ | Deterministyczna macierz próbna momentów konturowych. | $1$ |
| $z$ | Zespolony argument holomorficznego zagadnienia własnego. | $\mathrm{s^{-1}}$ |
| $U$, $W$ | Lewa i prawa macierz wektorów osobliwych momentu zerowego. | $1$ |
| $\Sigma$ | Diagonalna macierz wartości osobliwych momentu zerowego. | $\mathrm s$ |
| $B$ | Zredukowana macierz Beyna, której wartości własne przybliżają korzenie $F$. | $\mathrm{s^{-1}}$ |
| $F'(z)$ | Pochodna macierzy NEP względem argumentu zespolonego. | $\mathrm{s^{-1}}$ |
| $\eta_{\mathrm{scaled}}$ | Skalowane residuum najmniejszej wartości osobliwej macierzy NEP. | $1$ |
| $s_z$ | Lokalna skala częstości użyta do normalizacji residuum. | $\mathrm{s^{-1}}$ |
| $\Delta_R$ | Szerokość rzeczywista prostokątnego konturu. | $\mathrm{s^{-1}}$ |
| $\Delta_I$ | Szerokość urojona prostokątnego konturu. | $\mathrm{s^{-1}}$ |
| $\mathbf{u}_{\min}$ | Lewy wektor osobliwy dla najmniejszej wartości osobliwej $F(z)$. | $1$ |
| $\mathbf{v}_{\min}$ | Prawy wektor osobliwy dla najmniejszej wartości osobliwej $F(z)$. | $1$ |
| $\delta z_{\mathrm{est}}$ | Pierwszorzędowe oszacowanie niepewności położenia korzenia. | $\mathrm{s^{-1}}$ |
| $\varepsilon_{\mathrm{res}}$ | Tolerancja residuum solvera i względnej lokalizacji korzenia. | $1$ |
| $d_{\partial\mathcal C}$ | Najmniejsza odległość argumentu od boku konturu. | $\mathrm{s^{-1}}$ |
| $\varepsilon_{\mathrm{fp}}$ | Maszynowa epsilon arytmetyki zmiennoprzecinkowej. | $1$ |

(assumptions-and-validity)=

Referencyjna warstwa HBAR zakłada jednorodny izotropowy materiał i odsprzężony
mod SH. Opcjonalne $k_{\parallel}$ zmienia jedynie $q^2$; nie ma konwersji
polaryzacji ani anizotropii krystalicznej. Model HBAR nie zastępuje
trójwymiarowego rozwiązania magnetoelastycznego i nie stanowi kwalifikacji
obecnego natywnego FEM.

Domena sprężysta jest dyskretyzowana na tej samej siatce FEM. Model może mieć skończoną geometrię w trzech osiach lub skończoną grubość i periodyczność na wybranych osiach kartezjańskich. Obowiązują warunki mechaniczne zapisane w studium, sprzężenie magnetosprężyste i statyczny stan równowagi. Małe amplitudy magnetyczne i sprężyste definiują ważność modelu. Okresowy NEP v1 wymaga jawnego Dirichleta na oznaczonej `Gamma_out`; ta granica nie może zawierać szwów okresowych. Ten sam wybór realizacji stosuje się do statycznego pola równowagi w Γ i dynamicznego pola przy zadanym $\mathbf k$.

(python-api)=

`study.stages.add_dispersive_nep` przyjmuje `frequency_min_hz`, `frequency_max_hz`, `equilibrium_source`, `provider="finite_elastic_slab"` i `engine="slepc_real_eps_rational"`. Warunki mechaniczne, parametry tłumienia oraz materiały są częścią modelu FEM. W modelu okresowym należy zadeklarować siatkę PBC i mechaniczny `Periodic(pair_id)` dla tych samych szwów. Etap przyjmuje pojedynczy wektor. W komórce okresowej użyj `equilibrium_source="provided"` i pliku przemieszczeń z przypiętą sumą SHA-256. Ten sam stan równowagi można podać w etapach dla kolejnych wektorów.

Granice okna muszą pozostać skończone i ściśle uporządkowane w $\mathrm{rad\,s^{-1}}$. Dwie sąsiednie liczby FP64 w $\mathrm{Hz}$ mogą po pomnożeniu przez $2\pi$ dać tę samą liczbę. Solver sprawdza to przed montażem macierzy. Częstotliwość środkową oblicza przez dodanie połowy szerokości okna do dolnej granicy.

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| StudyStagesBuilder.add_dispersive_nep.equilibrium_source | str | relax | $1$ | relax albo provided z certyfikatem u0. | Źródło równowagi. | FEM CPU P1 FP64 | study.equilibrium_source |
| StudyStagesBuilder.add_dispersive_nep.frequency_min_hz | float | required | $\mathrm{Hz}$ | Skończone 0 < min < max. | Dolna granica okna. | FEM CPU P1 FP64 | study.frequency_min_hz |
| StudyStagesBuilder.add_dispersive_nep.frequency_max_hz | float | required | $\mathrm{Hz}$ | Skończone min < max również w rad/s. | Górna granica okna. | FEM CPU P1 FP64 | study.frequency_max_hz |
| StudyStagesBuilder.add_dispersive_nep.k_vector | Sequence[float] | (0, 0, 0) | $\mathrm{rad\,m^{-1}}$ | Skończony wektor. Niezerowe składowe wymagają rozpoznanej osi okresowej komórki. | Sektor przestrzenny. | FEM CPU P1 FP64 | study.k_vector |
| StudyStagesBuilder.add_dispersive_nep.provider | str | finite_elastic_slab | $1$ | finite_elastic_slab. | Model dyspersyjny. | FEM CPU P1 FP64 | study.provider |
| StudyStagesBuilder.add_dispersive_nep.engine | str | auto | $1$ | auto albo slepc_real_eps_rational. | Wybór algorytmu. | FEM CPU P1 FP64 | study.engine |
| StudyStagesBuilder.add_dispersive_nep.max_candidates | int | 24 | $1$ | 1..256. | Limit kandydatów spektralnych. | FEM CPU P1 FP64 | study.max_candidates |
| StudyStagesBuilder.add_dispersive_nep.backward_error_tol | float | 1e-08 | $1$ | (0, 1e-3]. | Maksymalny błąd wsteczny oryginalnego Schura i bloku akustycznego; przy demagnetyzacji także oryginalnego równania Poissona P1. | FEM CPU P1 FP64 | study.backward_error_tol |
| StudyStagesBuilder.add_dispersive_nep.min_magnetic_participation | float | 1e-08 | $1$ | (0, 1]. | Próg diagonalnej miary uczestnictwa sektorowego $E_m/(E_m+E_{mech})$; nie uwzględnia członów mieszających. | FEM CPU P1 FP64 | study.min_magnetic_participation |
| StudyStagesBuilder.add_dispersive_nep.equilibrium_mechanics | EquilibriumMechanicalState \| None | None | $1$ | Certyfikat u0 z SHA-256 dla provided. | Przypięty stan przemieszczeń. | FEM CPU P1 FP64 | equilibrium_mechanical_state |

Niezależna implementacja CPU jest dostępna przez
`fullmag.analysis.hbar_nep`. Nie jest wartością `provider` akceptowaną przez
`add_dispersive_nep` i nie tworzy `StudyIR`. `HBARSHLayer` przyjmuje gęstość,
prędkość SH i grubość jako wymagane skończone liczby dodatnie; opcjonalny
`kelvin_voigt_time_s=0` i `surface_mass_kg_m2=0` są nieujemne, a
`parallel_wave_number_rad_m=0` może być dowolną skończoną liczbą rzeczywistą.
`bottom_boundary="free"` obsługuje również `"clamped"`.
`HBARHybridOscillatorPencil` wymaga obiektu warstwy, dodatniej częstości
magnetycznej, warstwy z dnem `free`, indeksu akustycznego co najmniej 1 oraz
skończonego sprzężenia `coupling_rad2_s2`; wariant `clamped` jest dostępny
tylko w providerze transferowym, bez tego sprzężenia. `magnetic_decay_rate_s=0`
jest nieujemną szybkością zaniku. Przy niezerowym sprzężeniu `matrix`
zgłasza `ValueError` poza otwartym pasmem `acoustic_mode_index`.

`ComplexRectangle` przyjmuje cztery skończone, uporządkowane granice
częstotliwości. `solve_beyn_contour(matrix_function, contour)` wymaga
analitycznego callbacku o stałym, niepustym kształcie kwadratowym
wewnątrz i na brzegu konturu. Macierz ma być nieosobliwa na brzegu.
Parametry dotyczą wyłącznie referencji NumPy na CPU i nie mają
odwzorowania do `ProblemIR`.

- `quadrature_points=64` oznacza łączną liczbę węzłów na czterech bokach.
  Musi być liczbą całkowitą co najmniej 8, podzielną przez 4.
- `probe_count=None` wybiera pełną bazę jednostkową małej macierzy.
  Jawna liczba całkowita od 1 do rozmiaru macierzy ogranicza rząd
  przestrzeni próbnej i liczbę odzyskiwanych pierwiastków.
- `rank_tolerance=1e-8` i `residual_tolerance=1e-9` muszą leżeć w (0,1).
  Pierwsza steruje obcięciem SVD, druga akceptacją residuum i lokalizacji.
- `max_refinement_iterations=24` jest dodatnią całkowitą granicą liczby
  iteracji Newtona.

Krótki etap wywołania prototypu:

```python
from fullmag.analysis.hbar_nep import ComplexRectangle, HBARHybridOscillatorPencil, HBARSHLayer, solve_beyn_contour

# %% Build the analytic layer and reduced hybrid pencil.
layer = HBARSHLayer(5170.0, 3500.0, 500.0e-6)
omega_a = layer.unloaded_acoustic_frequency_rad_s(1)
pencil = HBARHybridOscillatorPencil(layer, omega_a, 1, 2.0e-3 * omega_a**2)

# %% Solve inside a positive-frequency complex rectangle.
radius = 1.0e-2 * omega_a
result = solve_beyn_contour(
    pencil.matrix,
    ComplexRectangle(omega_a - radius, omega_a + radius, -radius, radius),
    quadrature_points=128,
)
for root in result.roots:
    print(root.value, root.scaled_residual)
```

Dla komórki okresowej z demagnetyzacją `auto` rozwiązuje się do Poissona
Dirichleta na jawnej `Gamma_out`; jawne Robin jest odrzucane dla tej ścieżki
NEP. Izolowana ścieżka Γ zachowuje wcześniejszy wybór warunku airbox.

Przykład skończonej geometrii [fem_dispersive_nep_slab.py](../../examples/fem_dispersive_nep_slab.py).
W periodycznej geometrii użyj `study.pbc(x=True)` oraz `mechanical_bc.periodic(pair_id="x_faces")` przy szwie zgodnym z tą osią. Pakiet pól zawiera zespolone obwiednie w klasach periodycznych z odtworzeniem kolejności węzłów, wektor `k_vector_rad_per_m` i konwencję fazy.

```python
"""Passive damped YIG/GGG modes of a finite coupled FEM slab."""

import math

import fullmag as fm

# %% Create the finite, conforming film and substrate.
study = fm.study("dispersive_nep_yig_ggg")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(hmax=28.0e-9, order=1)
study.disable_demag()
study.exchange()

width = 45.0e-9
substrate_thickness = 160.0e-9
film_thickness = 16.0e-9
margin = 12.0e-9
study.universe(
    mode="manual",
    size=(width + 2 * margin, width + 2 * margin, substrate_thickness + film_thickness + 2 * margin),
    center=(0.0, 0.0, 0.5 * (film_thickness - substrate_thickness)),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=40.0e-9)
ggg = study.solid(
    fm.Box(width, width, substrate_thickness).translate((0, 0, -0.5 * substrate_thickness)),
    name="ggg",
    object_id="ggg-slab",
)
yig = study.geometry(
    fm.Box(width, width, film_thickness).translate((0, 0, 0.5 * film_thickness)),
    name="yig",
    object_id="yig-film",
)
damping = fm.MassProportionalDamping(eta_m_per_s=2.0e7)
ggg.elasticity = fm.Elasticity(
    symmetry="cubic", C11=285.7e9, C12=114.9e9, C44=90.2e9, rho=7080.0, damping=damping,
)
ggg.mechanical_bc.clamped(faces=("z-",))
yig.Ms = 140.0e3
yig.Aex = 3.7e-12
yig.alpha = 0.001
yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
yig.elasticity = fm.Elasticity(
    symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0, damping=damping,
)
yig.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic", B1=0.348e6, B2=0.696e6, include_rotation=False, anisotropy_reference="clamped",
)
bias_t = (4.0e-7 * math.pi) * (2.0 * math.pi * 5.0e9 / 2.211e5)
study.b_ext(0.0, 0.0, bias_t)
study.build_domain_mesh()

# %% Solve for static magnetization and displacement, then the complex spectrum.
study.save("u", every=1.0e-9)
study.stages.add_relax(
    stage_id="mechanical_equilibrium",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    mechanical_solver="direct",
    max_steps=2000,
    tolT=1.0e-8,
)
study.stages.add_dispersive_nep(
    stage_id="slab_spectrum",
    equilibrium_source="relax",
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=3.0e9,
    frequency_max_hz=7.0e9,
    max_candidates=24,
)
```

(problem-ir)=

`StudyIR::DispersiveNep` zapisuje źródło równowagi, okno częstotliwości, wymagania wobec rezyduum oraz metodę i fizyczne źródło dyspersji. Plan przypina tor FEM CPU P1 FP64. Żądany warunek magnetostatyczny zachowuje `auto` lub `poisson_dirichlet`; realizacja okresowego NEP zapisuje wybór Dirichleta oddzielnie dla Γ i signed nonzero $\mathbf k$.

Referencyjny HBAR i ogólny solver Beyna nie mają wpisu w `StudyIR`,
normalizacji DSL, provenance planera ani wyboru `resolved execution`. Są
oddzielnym narzędziem obliczeniowym CPU i nie zmieniają dozwolonego
`provider="finite_elastic_slab"`.

(round-trip-and-failure-semantics)=

Jawna równowaga wymaga pliku przemieszczeń przypiętego przez SHA-256, deklarowanego rezyduum sprężystego oraz mierzonego testu magnetycznego momentu statycznego. Pochodzenie rezyduum sprężystego jest jawne w widmie. W skończonej geometrii źródło z relaksacji wymaga ukończonego etapu w tym samym przebiegu, rezyduum sprężystego zmierzonego przez solver i zapisu końcowego pola `u` w formacie migawki JSON. Wywołanie `study.save("u", every=...)` udostępnia tę migawkę w domyślnym profilu. Nieobsługiwane modele materiałowe, warunki przestrzenne lub metody zatrzymują planowanie albo obliczenie z określoną przyczyną.

`resolved_plan_sha256` identyfikuje kanoniczne bajty UTF-8 planu z uporządkowanymi kluczami. Zapis `resolved_fem_nep_plan.json` używa tych samych bajtów. Przy wczytywaniu starszych wyników v1 skrypt pomija białe znaki składni JSON, zachowując znaki w napisach i dokładną reprezentację każdej liczby.

Żądanie urządzenia i metody (requested intent) pozostaje w metadanych. Zrealizowany tor (resolved execution) podaje backend, urządzenie i precyzję. Błędy walidacji (validation errors) wskazują wejście i przyczynę przerwania. Niedopuszczone kombinacje (unsupported combinations) są jawnie odrzucane.

Plan `FemEigen` dostarcza bloki magnetosprężyste. Dla badania `dispersive_nep`
sesja CLI wybiera natywny FEM CPU i zapisuje `resolved.engine_id = fem_cpu_native`
w `fullmag-run.json`. Każde widmo `spectrum.json` podaje osobno algorytm
`resolved_engine = slepc_real_eps_rational`. Przed wykonaniem runner sprawdza
zgodność planu z oknem częstotliwości, wektorem falowym, liczbą kandydatów,
pełnym operatorem z tłumieniem i wyborem demagnetyzacji. Ten sam zakres
częstotliwości i wektor falowy mogą wystąpić w różnych próbkach.

Planer oblicza `provenance.dispersive_nep_binding_sha256` z danych
`ProblemIR`, wspólnych ustawień planu i całego operatora `FemEigen`.
Wybór wykonawcy i wejście do obliczeń sprawdzają ten skrót strumieniowo,
bez ponownego składania siatki. Obejmuje on materiały, dynamikę, równowagę
magnetyczną i mechaniczną oraz identyfikator relaksacji, która dostarczyła
$\mathbf u_0$. CLI ustala wykonawcę po przekazaniu tego pola.
W bieżącym etapie pomija się tylko dopisywane po planowaniu etykiety wykonania
`producer_run_id`, `producer_stage_id` i `producer_stage_kind` z
`problem_meta.runtime_metadata`. Stary plan bez skrótu wymaga ponownego
planowania. Sprawdzenie wykrywa omyłkową zamianę planów lub modyfikację
danych. Nie zastępuje walidacji fizycznej stanu równowagi.
Znacznik oczekującej relaksacji w planie podglądu nie potwierdza równowagi.

W przypadku przekazania stanu po relaksacji `static_source_sha256` obejmuje
plan statyczny FEM wraz z raportem budowy siatki. Wpisy
`effective_per_object_targets` są zapisywane w kolejności nazw obiektów.
Skrót `u0_sha256` dotyczy całego pliku przemieszczeń, w tym identyfikatora
przebiegu i wersji programu. Porównując dwa przebiegi, najpierw sprawdzamy
oba skróty względem ich własnych plików i planów, a następnie porównujemy
wartości pola na tych samych węzłach oraz dane fizyczne obu planów.

(discrete-realization)=

Pola statyczne i dynamiczne mają tę samą fizyczną `Gamma_out`, lecz odrębne przestrzenie potencjału. Istniejący `context_initialize_poisson` używa statycznej przestrzeni H1 P2 dla siatek bez piramid i redukcji tie; przy piramidach lub tie pozostaje przy P1. Dynamiczne $P_{\phi}(\mathbf k)$ NEP jest montowane w P1. Nie utożsamiamy więc macierzy ani projekcji statycznej i dynamicznej, a solver statyczny nie jest zmieniany. Statyczne $H_{\mathrm{demag},0}$ i podłużna poprawka hesjanu $A_{qq}$ są obliczane dla dostarczonej równowagi w sektorze $\mathbf k=\mathbf 0$. Dynamiczne zespolone bloki $P_{\phi}(\mathbf k)$, $A_{\phi q}(\mathbf k)$ i $A_{q\phi}(\mathbf k)$ używają tego samego operatora $\mathcal D_{\mathbf k}$ i quotientu węzłowego co magnetyzowanie i przemieszczenie. Jawny Dirichlet usuwa stopnie swobody tylko na oznaczonych zewnętrznych fasetach; atrybuty szwów są z nich wykluczone. Reprezentacja z pomocniczymi amplitudami potencjału i sprężystymi rozwiązuje rozszerzenie wymierne przy użyciu rzeczywistego SLEPc EPS w układzie real-split. Certyfikacja odtwarza oryginalny zespolony Schur i niezależnie sprawdza nieprzeskalowane równanie potencjału $P_{\phi}\delta\phi+A_{\phi q}\psi=0$.

(implementation-mapping)=

Macierze pochodzą z `assemble_coupled_magnon_polaron_3d`. Niezależne rozwiązanie akustyczne i obliczenie rezyduum po eliminacji należą do obliczenia dyspersyjnego.

W Pythonowym prototypie dokładne bloki transferowe i solver znajdują się w
`fullmag.analysis.hbar_nep`. Interfejs po montażu
`assemble_coupled_magnon_polaron_3d` i przed natywnym
`dispersive_nep::solve` nie jest jeszcze połączony z tą warstwą; bieżący
provider `finite_elastic_slab` pozostaje skończenie wymiarowym FEM z
wymiernym rozszerzeniem.

(validation)=

Sprawdzamy częstości układu o znanych biegunach, wymuszając odrzucenie osobliwego bloku akustycznego i modów bez amplitudy magnetycznej. Dyskretyzacja FEM ma odtworzyć hybrydyzację i znak tłumienia. Test produkcyjny wiąże wynik z rzeczywistym planem, parametrami materiałów i przyjętą równowagą.

Po wykonaniu przykładu w trybie `strict` poniższe polecenie sprawdza
manifest sesji, zgodność każdego widma z wykonaniem FEM CPU FP64, skróty
planów i certyfikaty modów. Dla przykładu po relaksacji weryfikuje także
identyfikator przebiegu, który dostarczył pole przemieszczeń. Zmienna
`RUN_ZARR` wskazuje katalog sesji zawierający `fullmag-run.json`.

```bash
PYTHONPATH=packages/fullmag-py/src python3 -B examples/validation/check_fem_bloch_oracles.py --nep-session "$RUN_ZARR"
```

W periodycznej płycie o skończonej grubości sprawdzamy rozszczepienie dwóch tłumionych modów z analitycznego równania magnetosprężystego w obu sektorach Blocha oraz rezonans przy Γ. Wszystkie próbki używają tego samego jawnego stanu równowagi. Kontrakt natywny dodatkowo sprawdza zespolone bloki Poissona dla $+k$ i $-k$, wzajemność sprzężenia oraz residual oryginalnego równania potencjału i Schura w FP64. Kontrakt nie zastępuje walidacji częstotliwości ani zbieżności airbox. [fem_dispersive_nep_bloch_slab.py](../../examples/validation/fem_dispersive_nep_bloch_slab.py)

Dla dynamicznego demag okresowego test slabu używa tego samego przypiętego
$\mathbf u_0$ przy $\Gamma$, $+k$ i $-k$, jawnego Dirichleta na wygenerowanym
`Gamma_out` oraz wspólnego airboxa P1. Niezależny checker porównuje skończone
kapsle Dirichleta z kwadraturą Greena, Kittela w $\Gamma$, tłumione korzenie
hybrydowe i wzajemność widm tej płyty. Sprawdza również mierzalne
przesunięcie względem kontroli bez demagnetyzacji przy tym samym biasie.
[Przykład](../../examples/validation/fem_dispersive_nep_bloch_slab_dynamic_demag.py),
[niezależny checker](../../examples/validation/check_fem_periodic_demag_nep_oracle.py).

Dla symetrycznego filmu o grubości 16 nm obie wersje testu używają tylko heksagonalnego sprzężenia $B_1$. Przy $\mathbf m_0=(1,1,0)/\sqrt{2}$ pierwsza oś styczna wynosi $(-1,1,0)/\sqrt{2}$. Pochodna naprężenia wzdłuż osi x względem pierwszej współrzędnej stycznej jest równa $-B_1$. W teście z wektorem jednostkowym wzdłuż osi x pochodne obwiedni dające wkłady na przeciwległych ścianach okresowych znoszą się po całkowaniu. Pozostaje zależność

```{math}
:label: dispersive-slab-integral
\left[C_{11}k_x^2+\rho\left(-\omega^2+\mathrm i\eta\omega\right)\right]
\langle u_x\rangle=\mathrm i k_x B_1\langle\psi_1\rangle .
```

Każda średnia używa objętości czworościanów P1 z zapisanego planu. Obie strony mają jednostkę $\mathrm{N\,m^{-3}}$. Zmiana znaku tylko jednej obwiedni narusza ten związek przy niezerowym sprzężeniu, choć może zachować częstości własne. Test porównuje także obie obwiednie na każdym szwie. Czynnik fazy Blocha wchodzi już do pochodnej przestrzennej.

Dla modelu z demagnetyzacją tolerancja błędu częstości pojedynczego modu musi być mniejsza od jednej czwartej przewidywanego rozszczepienia. Odstęp gałęzi może różnić się o najwyżej 5% od odstępu pierwiastków niezależnego wielomianu czwartego stopnia. Te progi dotyczą przykładów płyty. W tym symetrycznym układzie kontrola porównuje obie gałęzie o dodatniej częstości i dodatnim zaniku dla przeciwnych znaków $k_x$.

Test referencyjny CPU dla warstwy HBAR sprawdza oba zakończenia
akustyczne, odstęp nieobciążonych modów $c_s/(2L)$, dodatni znak
$\operatorname{Im}\omega$ dla pasywnego tłumienia Kelvina–Voigta, znak i skalę
bezwładności masy powierzchniowej, brak
artefaktu korzenia na biegunie ilorazu DtN oraz rozszczepienie hybrydowe
względem niezależnej macierzy dwóch oscylatorów. Dla dna utwierdzonego
test kontroluje też równanie $\cot(qL)=\mu_s q/\rho$ przy $k_{\parallel}=0$
i braku strat. Dla dna swobodnego test sprawdza odmowę użycia sprzężenia
na sąsiednim nadtonie przy obu znakach częstości i niezerowym $k_{\parallel}$.
Regresje solvera Beyna obejmują pusty kontur przesunięty o dużą częstość,
zmianę skali wiersza lub kolumny o szesnaście rzędów wielkości
i macierz diagonalną o 17 różnych zerach wyznacznika. Dla słabego
sprzężenia HBAR kontrolują obie gałęzie po zmianie rozmiaru okna
i podwojeniu rzędu kwadratury. Testy i przykład można uruchomić
poniższymi poleceniami.

```bash
PYTHONPATH=packages/fullmag-py/src /usr/bin/python3 -B -m unittest discover -s packages/fullmag-py/tests -p 'test_hbar_nep.py' -v
PYTHONPATH=packages/fullmag-py/src /usr/bin/python3 -B examples/validation/fem_dispersive_nep_hbar_cpu_reference.py
```

Testy dały odstęp $3.5\,\mathrm{MHz}$ dla $c_s=3500\,\mathrm{m/s}$ i
$L=500\,\mu\mathrm m$; dwa dodatnie częstotliwości hybrydowe wyniosły
$3.496497368$ i $3.503497382\,\mathrm{MHz}$ przy znormalizowanym
$g=0.002\omega_a^2$. Zgodność z niezależnym oscylatorem sprawdzono w teście
CPU. Te wyniki pochodzą wyłącznie z analitycznego modelu odniesienia w Pythonie.

W zarządzanym wykonaniu FEM CPU FP64 na siatce z 429 węzłami i 140 parami
periodycznymi kontrola przeszła przy $\Gamma$ i dla
$|k|=7{,}7570\times10^6\,\mathrm{rad/m}$. Częstotliwości hybrydowe w dodatnim
sektorze wyniosły 7,661736 i 7,695036 GHz. Względna różnica względem modelu
cienkiej warstwy nie przekroczyła $3{,}2\times10^{-5}$, a niedopasowanie
koniugacji sektorów było poniżej $10^{-7}$. Maksymalny błąd wsteczny Schura
wyniósł $7{,}31\times10^{-15}$. Są to wyniki dla tej siatki i zadanej
wysokości kapsli Dirichleta.

(limitations)=

Periodyczny tor FEM CPU P1 FP64 przyjmuje zgodne szwy magnetyczne i sprężyste oraz osie kartezjańskie. Klasy węzłów użyte w blokach magnetycznym, potencjałowym i mechanicznym muszą pokrywać się z klasami wyznaczonymi przez jawne pary siatki. Rozdzielony węzeł mechaniczny na szwie podlega odrzuceniu, gdy jednej parze siatki odpowiada kilka wierzchołków mechanicznych. Periodyczna demagnetyzacja NEP działa dla Γ i signed nonzero $\mathbf k$ z jawnym Dirichletem na oznaczonej `Gamma_out`, z wyłączeniem szwów. Robin jest odrzucany w tej ścieżce; izolowana ścieżka Γ zachowuje wcześniejsze obsługiwane warunki airbox. Periodyczny stan sprężysty trzeba dostarczyć z zewnątrz, ponieważ relaksacja quasistatyczna FEM CPU nie obsługuje mechanicznych szwów periodycznych. Sprawdzenie stanu statycznego w periodycznej geometrii obejmuje zgodność magnetyzacji i przemieszczenia na każdym szwie. Używa tolerancji $10^{-8}$ dla magnetyzowania jednostkowego i względnej tolerancji $10^{-8}$ względem największej składowej przemieszczenia. W tej samej klasie periodycznej składowe baz stycznych magnetyzowania muszą być zgodne z tolerancją bezwzględną $10^{-7}$.

Liczba znalezionych kandydatów jest ograniczona deklarowanym oknem i budżetem solvera. Strumieniowa certyfikacja bieguna dopuszcza do 4096 swobodnych stopni przemieszczenia. Publikowany mod musi spełniać warunki separacji biegunów oraz tolerancje błędów wstecznych Schura i bloku akustycznego; przy aktywnej demagnetyzacji sprawdzane jest również oryginalne równanie Poissona P1. Pasywny model obejmuje skończoną domenę sprężystą. Analityczna impedancja DtN ciągłego podłoża, prądy wirowe i porty radiacyjne wymagają odrębnych operatorów. FEM GPU, FDM CPU i FDM GPU wymagają odrębnych realizacji oraz kwalifikacji.

Przed publikacją każdego modu solver i warstwa zapisująca wynik stosują te same kryteria. Przy konwencji `exp(+i*omega*t)` ujemna część urojona częstości jest dopuszczalna do poziomu błędu numerycznego, równego iloczynowi $10^{-12}$ i większej z wartości $|\mathrm{Re}\,\omega|$ i $1\,\mathrm{rad}\,\mathrm{s}^{-1}$. Dolne oszacowanie względnej odległości od osobliwości bloku akustycznego musi wynosić co najmniej $10^{-10}$. Maksimum nieprzeskalowanych rezyduów blokowych `max_block_residual` nie może przekroczyć mniejszej z wartości `backward_error_tol` i $10^{-8}$. Zapisane normy są skończone i nieujemne. W wersji v1 wynik zawiera maksimum z uwzględnieniem bloku potencjału. Osobny błąd wsteczny odtworzonego równania Poissona jest sprawdzany w C++ i nie ma własnego pola w widmie.

Dokładny SH HBAR i solver Beyna opisane wyżej są oddzielnym referencyjnym
prototypem CPU. Nie rozszerzają aktualnego zestawu providerów DSL/IR ani
wyników wykonania natywnego FEM. W szczególności nie obsługują anizotropii,
konwersji polaryzacji, wielu warstw, sprzężenia wektorowego z blokami FEM
ani dowodu kompletności korzeni. Nawet przy pełnym wymiarze prób rząd
momentu zerowego jest ograniczony rozmiarem macierzy. Kilka zer w tym
samym kierunku może wymagać osobnych konturów lub wyższych momentów.
Normalizacja HBAR pozostaje lokalnym testem
wybranej gałęzi akustycznej i nie kwalifikuje wielomodowego grzebienia. Okno
konturu musi leżeć w jednej dziedzinie analityczności i nie przecinać
osobliwości funkcji macierzowej. Realizacja macierzowa jest gęsta i
przeznaczona do małych przypadków referencyjnych, nie do pełnej siatki FEM.

(scientific-bibliography)=

- [Güttel i Tisseur, The nonlinear eigenvalue problem](https://doi.org/10.1017/S0962492917000034).
- [Beyn, An integral method for solving nonlinear eigenvalue problems](https://doi.org/10.1016/j.laa.2011.03.030). Podstawa momentów konturowych użyta przez referencyjny solver CPU.
- [SLEPc, EPS — Eigenvalue Problem Solver](https://slepc.upv.es/release/documentation/manual/eps.html).
- [Körber et al., Finite-element dynamic-matrix approach for propagating spin waves](https://doi.org/10.1063/5.0107457). Kontekst dla zależności dipolarnego operatora od $\mathbf k$; nie jest źródłem realizacji obcięcia airbox Dirichletem używanej tutaj.

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.hpp` | `assemble_coupled_magnon_polaron_3d` | Definiuje bloki magnetyczne, mechaniczne i parametry Blocha. |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `assemble_coupled_magnon_polaron_3d` | Montuje nieprzeskalowane bloki dynamicznego Poissona na wspólnej przestrzeni P1. |
| `backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp` | `unscale_and_certify_mode` | Sprawdza residual potencjału i descriptorowego ołówka w oryginalnych jednostkach. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/frequency_window.hpp` | `from_hz` | Sprawdza kolejność i skończoność granic po konwersji z Hz na rad/s i wyznacza środek okna bez przepełniania sumy. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` | `certify_original_schur_operator` | Rozwiązuje pomocnicze zagadnienia akustyczne i magnetostatyczne oraz mierzy residuum operatora Schura. |
| `backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp` | `run_poisson_factor_reuse_probe` | Sprawdza trzy rozwiązania z jedną faktoryzacją operatora Poissona. |
| `backends/fem/tests/frequency_domain/dispersive_nep_contract.cpp` | `main` | Weryfikuje konwersję okna częstotliwości i ponowne użycie faktoryzacji w NEP. |
| `backends/fem/cpu/mfem/interactions/demag.cpp` | `compute_fresh_demag_field_for_magnetization` | Oblicza pole równowagi w sektorze Gamma z bieżącą realizacją statycznego airbox Poissona. |
| `backends/fem/cpu/mfem/interactions/demag_poisson_lifecycle.cpp` | `context_initialize_poisson` | Wybiera statyczną przestrzeń potencjału P2 albo P1 zależnie od geometrii i redukcji tie. |
| `backends/fem/src/api.cpp` | `fullmag_fem_solve_dispersive_nep_v1` | Rozwiązuje wymierne rozszerzenie i stosuje bramki własne. |
| `packages/fullmag-py/src/fullmag/world.py` | `add_dispersive_nep` | Parametryzuje okno fizyczne, równowagę i solver. |
| `crates/fullmag-ir/src/spectral_stability.rs` | `DispersiveNepParametersIR` | Waliduje kanoniczne żądanie NEP. |
| `examples/fem_dispersive_nep_slab.py` | `study` | Definiuje tłumiony benchmark YIG/GGG. |
| `crates/fullmag-plan/src/dispersive_nep.rs` | `plan_fem_dispersive_nep` | Weryfikuje fazę i wspólne szwy komórki magnetosprężystej. |
| `crates/fullmag-ir/src/mesh_assets.rs` | `serialize_ordered_mesh_targets` | Zapisuje cele rozmiaru elementów w kolejności nazw obiektów, aby zachować powtarzalność skrótu źródła relaksacji. |
| `crates/fullmag-plan/src/dispersive_nep.rs` | `binding_sha256` | Wiąże wejściowy problem z pełnym operatorem FEM i stanem równowagi. |
| `crates/fullmag-runner/src/dispatch.rs` | `dispersive_nep_rejects_a_valid_plan_from_another_problem` | Sprawdza odrzucenie planu innej próbki o tym samym oknie i wektorze falowym. |
| `crates/fullmag-runner/src/dispersive_nep.rs` | `checked_plan` | Wiąże parametry NEP z planem sprzężonego FEM CPU P1 FP64 przed wyborem wykonawcy i obliczeniem. |
| `crates/fullmag-cli/src/orchestrator.rs` | `resolve_stage_runtime_selection` | Ustala wykonawcę etapu na podstawie planu z przekazanym stanem równowagi. |
| `crates/fullmag-runner/src/dispatch.rs` | `dispersive_nep_session_uses_native_cpu_instead_of_the_modal_carrier` | Sprawdza wybór natywnego FEM i odrzucanie niekompletnego lub niespójnego planu. |
| `examples/validation/check_fem_bloch_oracles.py` | `check_nep_session` | Porównuje manifest sesji z algorytmem, pochodzeniem równowagi i certyfikatami każdego widma NEP. |
| `examples/validation/fem_dispersive_nep_bloch_slab.py` | `study` | Sprawdza rozszczepienie magnetosprężyste przy obu znakach k. |
| `examples/validation/fem_dispersive_nep_bloch_slab_dynamic_demag.py` | `study` | Dostarcza wspólną równowagę i próbki Γ, +k, −k z dynamicznym demagiem. |
| `crates/fullmag-runner/src/dispersive_nep.rs` | `nep_mode_certificate_is_valid` | Sprawdza pasywność, separację bieguna, uczestnictwo magnetyczne i normy błędów przed publikacją modu. |
| `examples/validation/_fem_spectral_certificates.py` | `check_nep_certificates` | Sprawdza spójność zapisanej częstości, tłumienia, flag i błędów każdego modu. |
| `examples/validation/check_fem_periodic_demag_nep_oracle.py` | `main` | Niezależnie sprawdza kapsle Dirichleta, dyspersję dipolową i wzajemność widm symetrycznej płyty. |
| `crates/fullmag-runner/src/dispersive_nep.rs` | `nep_mode_fields_are_valid` | Kontroluje obie zespolone obwiednie oraz ciągłość na okresowych parach węzłów przed zapisem. |
| `examples/validation/_fem_spectral_certificates.py` | `read_nep_plan` | Weryfikuje skrót kanonicznego planu również dla wcześniejszych plików z wcięciami. |
| `examples/validation/_fem_spectral_certificates.py` | `check_slab_fields` | Sprawdza szwy, układ współrzędnych i całkę z podłużnego równania sprężystości dla każdego modu. |
| `examples/validation/check_fem_periodic_demag_nep_oracle.py` | `check_hybrid_gap` | Sprawdza rozłączność gałęzi i wielkość rozszczepienia względem niezależnego wielomianu. |
| `packages/fullmag-py/src/fullmag/analysis/hbar_nep.py` | `class HBARSHLayer` | Dokładne transferowe DtN izotropowej warstwy SH dla swobodnego i utwierdzonego dna, z modułem Kelvina–Voigta i masą powierzchniową; CPU reference only. |
| `packages/fullmag-py/src/fullmag/analysis/hbar_nep.py` | `class HBARHybridOscillatorPencil` | Zredukowany, dokładny względem warstwy test hybrydyzacji dwóch współrzędnych. |
| `packages/fullmag-py/src/fullmag/analysis/hbar_nep.py` | `solve_beyn_contour` | Momentowy solver NEP z warunkiem pochodnej skierowanej, lokalizacji korzenia, ograniczoną różnicą centralną i bezpieczną deduplikacją. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_clamped_backing_has_positive_stiffness_and_passive_loading` | Regresja statycznej sztywności, masy powierzchniowej i pasywności dna utwierdzonego. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_contour_solver_rejects_near_singular_nonroot_without_modal_slope` | Odrzuca pozorny korzeń bez skierowanej pochodnej. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_close_independent_roots_survive_contour_rescaling` | Zachowuje bliskie niezależne korzenie. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_refiner_rejects_matrix_shape_change` | Weryfikuje niezmienny rozmiar callbacku solvera. |
| `packages/fullmag-py/tests/test_dispersive_self_energies.py` | `test_port_contour_newton_stays_on_analytic_side_of_cutoff` | Sprawdza pochodną i korektę Newtona w dziedzinie portu. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_holomorphic_root_is_invariant_to_global_matrix_scale` | Testuje identyczny biegun dla trzech skal macierzy od $10^{-16}$ do $10^{16}$. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_shifted_exponential_has_no_contour_root` | Odrzuca pozorne zero funkcji wykładniczej w wąskim oknie daleko od początku układu. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_default_probes_recover_more_than_sixteen_independent_roots` | Odzyskuje 17 niezależnych pierwiastków przy domyślnej bazie. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_independent_equation_scaling_preserves_both_modes` | Kontroluje rząd i wartości własne po zmianie skali wiersza lub kolumny. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_weak_hbar_doublet_survives_window_and_quadrature_changes` | Porównuje rozszczepienie słabego sprzężenia przy zmianie okna i kwadratury. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `test_coupling_rejects_the_neighboring_acoustic_branch` | Weryfikuje zakres lokalnego sprzężenia i transfer bez sprzężenia. |
| `packages/fullmag-py/tests/test_hbar_nep.py` | `class HBARSHLayerTests` | Oracle analitycznego transferu, comb-spacing, tłumienia, masy powierzchniowej, antykrzyżowania i kontroli bieguna. |
| `examples/validation/fem_dispersive_nep_hbar_cpu_reference.py` | `main` | Wykonywalny CPU-only przykład NEP HBAR, jawnie niezwiązany z natywnym FEM. |
