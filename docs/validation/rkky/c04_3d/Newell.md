# Pole własne 3D na anizotropowej siatce FDM

## Co mierzymy

W C04 oba filmy Py mają po 30 nm grubości. Dla każdej warstwy wyznaczamy tensor
pola własnego oraz oddziaływanie z drugą warstwą. W konwencji Fullmag
$\mathbf H_i=-\sum_j N_{ij}\mathbf M_j$ w A/m. Składowe $N$ są bezwymiarowe.
Energia wynosi $E_d=-\mu_0\sum_i V_i\mathbf M_i\cdot\mathbf H_i/2$ w J.
Szczegóły całkowania po objętościach zawiera
[praca Newella, Williamsa i Dunlopa](https://doi.org/10.1029/93JB00694).

Na podstawie [wersji wyjściowej](https://github.com/MateuszZelent/fullmag/tree/66a3b49071eb86d293d9a3d7631dc90a7c6f6749)
oraz roboczych testów C04 zbadaliśmy komórkę o wymiarach
$(5/3,5/3,1/2)$ nm. Dla przesunięcia o 40 komórek w osi z środki są odległe
o 20 nm. Odpowiada to zaledwie 12 najdłuższym krawędziom. Liczenie odległości
w indeksach uruchamia tu przybliżenie punktowe zbyt wcześnie. W próbie
schodkowej z oboma wektorami wzdłuż z względny błąd energii początkowej względem
[całki z ładunków powierzchniowych](reference.py) wyniósł około
$-1{,}605\cdot10^{-4}$ na CPU i na GPU. [Zapis diagnostyczny](before.json)
obejmuje 12 odczytów sprzed poprawki, zebranych w roboczej wersji testu.

## Reguła wyboru

W otwartym jądrze 3D o krokach $h=(h_x,h_y,h_z)$ w metrach stosujemy
$\mathbf r=(ih_x,jh_y,kh_z)$ i $h_{\max}=\max(h_x,h_y,h_z)$.
Przybliżenie dipolowe jest dozwolone dla $|\mathbf r|\ge40h_{\max}$.
Odpowiada to fizycznemu kryterium używanemu dla par z przesunięciem.
Liczba 40 jest parametrem algorytmu Fullmag. Wiodący człon dla objętości
źródła $V_s$ wynosi

$$
N_{ab}^{\rm dip}(\mathbf r)=
\frac{V_s}{4\pi |\mathbf r|^3}
\left(\delta_{ab}-3\frac{r_a r_b}{|\mathbf r|^2}\right).
$$

Bliższe pary korzystają z 27-punktowego wzoru Newella. Tablica pomocnicza ma
stały limit 40 indeksów na oś. Poza tablicą liczymy wartości bezpośrednio
z zachowaniem fizycznych przyrostów osi także dla $N_{yy},N_{zz},N_{xz},N_{yz}$.
Permutacja dotyczy argumentów funkcji bazowej. Dotychczasowy wzór dla warstwy
o jednej komórce w z, jądra periodyczne, interfejs Pythona, schemat ProblemIR
i prawo IEC zachowują swój zakres.

## Sprawdzenie

- [Test w Rust](../../../../crates/fullmag-fdm-demag/tests/shifted_newell_oracle.rs)
  porównuje sześć składowych z kwadraturą Gaussa–Legendre’a obu komórek.
  Obejmuje dodatnie i ujemne przesunięcia, wyjście poza tablicę pomocniczą
  i granicę fizycznego pola dalekiego.
- [Kod Rust](../../../../crates/fullmag-fdm-demag/src/newell.rs) przygotowuje
  również tensory przesyłane do wielowarstwowego wykonania CUDA. Osobną
  [implementację CUDA](../../../../backends/fdm/gpu/cuda/demag/newell_tensor_fp64.cuh)
  sprawdzamy bezpośrednio na urządzeniu, z zapisem FP64 i FP32.
- Cały układ z maskami sprawdzamy na początku trajektorii dla jednorodnych
  magnetyzacji. Maksymalny względny błąd energii FDM w C04 ma wynosić
  co najwyżej $10^{-7}$. To próg dla konkretnej geometrii i parametryzacji.
  Dalsze pary mogą mieć niezerowy błąd przybliżenia dipolowego.
