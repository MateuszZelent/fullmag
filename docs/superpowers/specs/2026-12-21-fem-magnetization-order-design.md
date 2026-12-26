# Rząd magnetyzacji w modelu FEM i porównanie odpowiedzi kapturków Ni

## Decyzja i zakres weryfikacji

Przedmiotem jest wybór przestrzeni magnetyzacji P1 lub P2 dla tego samego modelu, od edycji do relaksacji i wymuszonej odpowiedzi częstotliwościowej. Geometria pozostaje liniową, zgodną siatką Tet4. Rząd potencjału rozmagnesowania jest niezależny. Domyślne P1 zachowuje zgodność starych projektów. Początkowy zakres P2 obejmuje jedno ciało o jednorodnych parametrach, swobodne brzegi wymiany, stałe pole zewnętrzne, wymianę, magnetostatykę z powietrzem oraz jednorodne wymuszenie RF na FEM CPU w podwójnej precyzji. Modalne wartości własne, GPU, PBC, mieszane topologie, inne człony i nieobsługiwane typy danych wymagają jawnej diagnozy. Nie ma niejawnej zmiany rzędu lub urządzenia.

## Problem i dyskretyzacja

Współczynniki magnetyzacji zredukowanej $\mathbf c_i$ są bezwymiarowe. Pole $\mathbf m_h=\sum_i B_i\mathbf c_i$ na każdym magnetycznym czworościanie jest ciągłe w całej magnetycznej domenie. Dla P1 funkcje $B_i=\lambda_i$ to współrzędne barycentryczne. Dla P2 używamy dodatniej bazy Bernsteina MFEM, $B_i=\lambda_i^2$ oraz $B_{ij}=2\lambda_i\lambda_j$ dla $i<j$. Suma tych dziesięciu funkcji wynosi jeden. Współczynnik krawędziowy jest wspólny dla elementów przylegających do krawędzi. Wartość w połowie krawędzi wynosi $(\mathbf c_i+2\mathbf c_{ij}+\mathbf c_j)/4$. Próbkowanie, rysowanie oraz porównanie z danymi eksperymentalnymi wymagają ewaluacji tego wielomianu. Współczynnik krawędziowy nie jest próbką punktową na środku krawędzi.

W dotychczasowym schemacie ze skupioną masą potrzebujemy dodatniej wagi $w_i=\int_{\Omega_m} B_i\,dV$ w m³. Na pojedynczym czworościanie daje to $V/4$ dla P1 i $V/10$ dla P2. Suma wiersza zwykłej macierzy masy w wierzchołkowej funkcji Lagrange'a drugiego rzędu wynosi $-V/20$. Użycie jej jako dodatniej objętości zepsułoby równanie. Mimo tej samej przestrzeni wielomianów dyskretny warunek $|\mathbf c_i|=1$ w dodatniej bazie i skupiona masa nie są tożsame z więzami oraz macierzą masy w COMSOL. Nie zakładamy też pełnej normy interpolantu między stopniami swobody. Kontrolujemy zbieżność niezależnie.

Dla jednorodnego $M_s$ w A/m, stałej wymiany $A$ w J/m, $\mathbf H_0$ w A/m i potencjału $u$ w A obowiązują

$$
 E = A\int_{\Omega_m}|\nabla\mathbf m_h|^2\,dV
 -\mu_0 M_s\int_{\Omega_m}\mathbf H_0\cdot\mathbf m_h\,dV
 +\tfrac12\mu_0\,a(u,u),\qquad
 a(u,v)=M_s\int_{\Omega_m}\mathbf m_h\cdot\nabla v\,dV .
$$

Forma $a$ zawiera całkę $\nabla u\cdot\nabla v$ po całej domenie i istniejący człon brzegowy wybranego problemu Poissona. Sprzężenie zwrotne jest ujemnym transponowanym operatorem słabej dywergencji, podzielonym przez wagi magnetyczne. Dla $K_{ij}=\int_{\Omega_m}\nabla B_i\cdot\nabla B_j\,dV$ mamy
$\mathbf H_i=-(\mu_0 M_s w_i)^{-1}\partial E/\partial\mathbf c_i$
oraz $\mathbf H_{\rm ex,i}=-2A\sum_j K_{ij}\mathbf c_j/(\mu_0M_sw_i)$. Warunek wymiany jest naturalny. Kwadratura musi całkować iloczyn funkcji P2 z gradientem potencjału P2, a przy składaniu pełnej masy także wielomiany stopnia czwartego. Stałe pole ma zerowy wkład wymiany.

Relaksacja minimalizuje $E$ na iloczynie sfer z warunkiem stacjonarności $\max_i|\mathbf c_i\times\mathbf H_i|$ w A/m. Odpowiedź wymuszona wykorzystuje tę samą przestrzeń i pochodną pola. Dla $\exp(+i\omega t)$ i $\gamma_0>0$ w m/(A s) wymagamy dla każdego aktywnego współczynnika

$$
 i\omega(\mathbf q_i-\alpha\,\mathbf c_i\times\mathbf q_i)
 =-\gamma_0\left[\mathbf q_i\times\mathbf H_i+
 \mathbf c_i\times(D\mathbf H[\mathbf q]_i+\mathbf h_i)\right],
 \qquad \mathbf q_i\cdot\mathbf c_i=0.
$$

Pole wymuszające $\mathbf h$ ma jednostkę A/m, $\omega$ to częstość kołowa w rad/s, $\alpha$ to znakowo dodatnie tłumienie Gilberta. Faza względna to $\arg(z_j\overline{z_1})$ dla zespolonych wartości $q_z$ z tej samej sondy geometrycznej na kolejnych końcach. Sumy całkowe wymagają wag, a strefy przecinające elementy wymagają kwadratury lub jawnego opisu aproksymacji.

## Kontrakt i bramki

1. Python udostępnia globalny wybór study.fem_magnetization_order(1) albo (2). Inspector Study udostępnia tę samą decyzję, niezależną od rozmiaru oczka i geometrii Tet4. Kanoniczny skrypt, serializacja projektu i ProblemIR zachowują intencję. Plan używa fe_order, bez wymuszania Tet10 ani zmiany przestrzeni skalarnej.
2. Dla P2 wyjściowy nośnik magnetyzacji zawiera V współczynników wierzchołkowych i E współczynników krawędziowych. Mapa MFEM jest odtwarzalna z topologii i zapisana albo podpisana wraz z bazą. Aktywność wyznaczają elementy Ni. Rozmiary, rząd i mapowanie są walidowane przed wznowieniem, przekazaniem stanu i odpowiedzią RF. Osobny ślad wierzchołkowy dla renderera nie może zastępować pełnego wyniku.
3. Najpierw sprawdzamy stałe pole, liniowe i kwadratowe funkcje na Tet4, wspólną krawędź, dodatnie objętości i ich sumę, gradient energii, symetrię rozmagnesowania, styczność i zgodność linearyzacji z różnicą skończoną. Następnie relaksację i wymuszoną odpowiedź dla znanej częstości rezonansu, odczyt i błędne żądania. Dla P1 zachowujemy dotychczasowe testy.
4. Przypadek woodpile Ni obejmuje 28 prętów i 56 końców. Dla statycznego panelu 2d stosujemy pole 0,800 T przy 45°, wspólny stan początkowy zgodny z polem i osobną relaksację dla każdego rzędu. Sprawdzamy maksimum momentu w A/m, energię w J, średnią objętościową, normę RMS różnicy wielomianów na tej samej siatce i wartości w warstwie Ni na wszystkich końcach. Widok 3D używa orientacji z pliku MPH i wspólnego zakresu skali $m_{0,z}$ od −0,7 do +0,7. Rysunek referencyjny umożliwia sprawdzenie jakościowe. Do oceny błędu względem COMSOL w poszczególnych punktach potrzebne są surowe pola statyczne autorów. Dla animacji używamy osobnego pola 0,77347 T przy 45°, RF 1 mT wzdłuż z i 14,26 GHz. Przeliczamy równowagę osobno, mierzymy koszt, maksymalny moment, względne residuum RF, zespoloną amplitudę, względną fazę i całki na tej samej geometrii. Najpierw porównanie rzędu na wspólnej siatce, osobno zmiana zagęszczenia. Pole 0,794 T jest osobną kontrolą.
5. Status specyfikacji jest projektowy. Obowiązują oddzielne dowody dla API, testów operatorów, wykonania, zgodności obserwabli i wyniku pracy naukowej.

## Źródła

- [Dane modelu](https://zenodo.org/records/18552513) oraz [praca i materiały uzupełniające, S4 i S6](https://pmc.ncbi.nlm.nih.gov/articles/PMC12862454/).
- [MFEM, przestrzenie H1 i baza dodatnia](https://github.com/mfem/mfem/blob/master/fem/fe_coll.hpp).
- [COMSOL, funkcje kształtu](https://doc.comsol.com/6.3/doc/com.comsol.help.comsol/comsol_ref_xmesh.35.4.html).
