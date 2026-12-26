# ADR 0095. Wspólna geometria zakrzywionych elementów FEM

Propozycja z 26 grudnia 2026 r. Rozszerza [ADR 0094](0094-fem-magnetization-order.md).
Status obliczeń określa [macierz możliwości](../specs/capability-matrix-v0.md).

## Kontekst

W cienkich powłokach błąd położenia jednej powierzchni zmienia grubość, objętość
i rozkład pola. Zwiększenie rzędu magnetyzacji zachowuje ten błąd, jeśli elementy
nadal opisują powierzchnię cięciwami. Przy podziale domen przyjęcie innej
geometrii po stronie powietrza może ponadto rozszczelnić interfejs.

## Decyzja

- Jedna opcja całego badania `study.fem_geometry_order(...)` określa geometrię.
  Wartość `auto` wybiera kwadratowe odwzorowanie dla zakrzywionej geometrii CAD,
  a liniowe dla wielościanów o płaskich ścianach i prostych krawędziach.
  Każda objętość i powierzchnia po operacjach logicznych bierze udział w wyborze.
  Tryb `linear` oznacza świadome użycie cięciw do porównania.
  Tryb `quadratic` wymaga danych położeń także dla geometrii płaskiej.
  Gotową siatkę odczytujemy z zapisanymi położeniami. Bez CAD nie odtwarzamy
  krzywizny z samych trójkątów STL. Niezgodny jawny wybór wymaga diagnostyki.
- Model sceny przechowuje `study.fem_geometry_order`, ProblemIR zachowuje
  `backend_policy.discretization_hints.fem.geometry_order`, a recepta budowy
  zachowuje ten sam wybór w `mesh_workflow.fem.geometry_order`.
  Podstawowy porządek połączeń pozostaje równy jeden (Tet4 i Tri3). Stare
  `mesh_workflow.fem.order` i pole wersji pierwszej polityki zachowują
  dotychczasową interpretację dla siatek liniowych. Rząd pola i potencjału
  pozostają niezależne. Efektywny kształt wynika z opublikowanego MeshIR.
- `quadratic_geometry` zawiera po jednym punkcie Lagrange'a w metrach na każdą
  krawędź. Sąsiedzi odwołują się do tego samego rekordu przez uporządkowaną
  parę wierzchołków. Obowiązuje jedna mapa dla materiałów, powietrza, mas,
  gradientów, powierzchni i oddziaływań. Podzbiory zachowują odpowiednie
  położenia. Współrzędne geometrii i współczynniki pola mają osobne role.
  Szczegóły określa [nota 0100](../physics/0100-mesh-and-region-discretization.md).
- Przed użyciem sprawdzamy orientację we wszystkich domenach. Korekta podczas
  generacji domyślnie unieruchamia powierzchnie CAD i granice materiałów.
  Niepowodzenie podaje element, marker i wskazówkę ponownej budowy. Odrzucenie
  nie zastępuje udanej siatki ani nie uruchamia innej reprezentacji lub urządzenia.
  Obsługa przygotowania w MFEM nie upoważnia do uruchomienia danego zestawu
  operatorów. Planer i natywne punkty wejścia mają egzekwować ten sam zakres.

## Trwałość i migracja

Położenia punktów należą do odcisku topologii, generacji danych binarnych,
wznowień i tożsamości operatora. Zachowujemy liniowy odcisk przy braku
danych kwadratowych. Otwieranie wcześniejszego projektu nie uruchamia Build.
Brak nowego pola w zapisanym projekcie nie zmienia zapisanej siatki.
Docelowy wybór dla nowej generacji to `auto`. Zmianę wartości domyślnej przy
budowie należy włączyć po kwalifikacji kompletnych ścieżek obliczeń.
Podczas wdrożenia jawny wybór jest dostępny niezależnie od tego przełączenia.

Sterowanie i edycja pozostają w obecnych zasobach sesji i badania. Duże tablice
przechodzą przez binarny kanał topologii, w projekcie przez przenośne zasoby
ze sprawdzeniem odwołań. Klient bez obsługi nowej topologii powinien zgłosić
brak obsługi zamiast pokazywać przybliżony widok jako wynik. Wycofanie zmiany
wymaga zachowania odczytu nowych projektów i odmowy wznowienia na niezgodnym
runtime. Zmiana geometrii unieważnia stary stan równowagi dla kolejnego Solve.

### Zapis dużej siatki w obu profilach projektu

Jeżeli migawka przekracza 16 MiB, zapis przenosi rozpoznane tablice FEM
od 64 KiB do obiektów CAS. Powtarzające się tablice o identycznych bajtach
JSON mają jeden obiekt. Rekord `fullmag.fem_snapshot_array.v1` zawiera typ,
odcisk SHA-256, liczbę bajtów i liczbę wierszy. Otwarcie projektu weryfikuje
te informacje przed odtworzeniem tablic. Aplikacja zachowuje limit 16 MiB
dokumentu sterującego oraz odmawia zapisu lub odczytu po przekroczeniu
256 MiB na tablicę, 512 MiB na rozwiniętą migawkę lub 67 108 864 wartości
w wydzielonych tablicach z uwzględnieniem powtórzeń. Archiwa z takim
rekordem wymagają czytnika obsługującego ten schemat. Drobne migawki
pozostają czytelne w dotychczasowym formacie.

## Walidacja

1. Zweryfikować niezależność obu rzędów, skrypt, scenę, Inspector, zmianę
   ustawienia po Build, cache, eksport i ponowne otwarcie dużego projektu.
2. Dla CAD płaskiego, sfery, układu dwóch materiałów w powietrzu i cienkiej
   powłoki potwierdzić zgodność krawędzi i wykrycie wad w dowolnej domenie.
3. Porównać macierze i przepływ danych między etapami na rozwiązaniach
   analitycznych oraz przy zwiększaniu dokładności całkowania. Zweryfikować
   osobno CPU, GPU i odmowy. Powtórzyć obserwację faz na ustalonym polu.
4. Sprawdzić generację i położenie punktów w przeglądarce przy obracaniu,
   przekrojach i prezentacji pola, z potwierdzeniem WebGL i bufora rysowania.
