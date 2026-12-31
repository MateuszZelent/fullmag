# Skąd przybyło 12,96 GB w wolumenie pakietów Podmana

**Największa zmiana to dwie nowe, chronione generacje backendu grupy
`analyze-integration`.** Ich artefakty zajęły łącznie 13,046 GB bloków.
W tym samym czasie ze wspólnego cache znikały nazwy plików nadal używanych
przez grupy. Usunięcie jednej z dwóch nazw obniża sumę rozmiarów po
ścieżkach. Bloki pozostają zajęte, dopóki plik ma drugą nazwę. Wzrost
zużycia i spadek rozmiaru logicznego mogą wystąpić równocześnie.

## Co zmierzyliśmy bezpośrednio

Magazyn rootless Podmana `f88c4556…20c97`, wolumen
`fullmag-shared-packages-v1-042190e38e896216f9ae7148`.
Jednostką jest bajt, 1 GB = 10⁹ B. Czasy w UTC. Tabela dotyczy plików
tego wolumenu. Osobno liczymy katalogi. Zajętość całego systemu plików,
warstw obrazów, prywatnego Cargo i rozmiar obrazu dysku WSL wymagają
odrębnego pomiaru. Nie wolno przenosić wyniku na historyczny wolumen
534,18 GB z innym identyfikatorem.

| Miara | 30.12.2026 19:09:46 | 31.12.2026 04:36:02 | Zmiana |
|---|---:|---:|---:|
| Rozmiar logiczny po wszystkich ścieżkach L | 161 270 656 557 | 154 947 843 090 | −6 322 813 467 |
| Bloki plików A, po jednym odczycie `st_blocks × 512` na parę urządzenie i inode | 115 938 947 072 | 128 903 897 088 | **+12 964 950 016** |
| L − A | 45 331 709 485 | 26 043 946 002 | −19 287 763 483 |
| Bloki katalogów | 1 159 168 | 1 142 784 | −16 384 |

Kontrola arytmetyczna daje **−6 322 813 467 − (−19 287 763 483)
= +12 964 950 016 B**. Ta różnica zawiera także niedopełnione bloki,
dziury w plikach i inne różnice alokacji. Nie jest liczbą bajtów do
odzyskania. Oba spisy objęły dziewięć grup, w tym dwie z nierozstrzygniętym
stanem lub właścicielem. Pomiary były stabilne. Nie dają zgody na kasowanie.

## Które publikacje zmieniły saldo

Czas utworzenia katalogu grupy `228ad6886…` to 30.12 o 19:00:18.
Rekord `backend/group-storage.json` wiąże go z projektem
`fullmag-worktree-analyze-integration-b4cc4186d8ae2c8a`. Istniał już
w pierwszym spisie. Pierwsze zapisane publikacje nastąpiły później.
Liczba grup nie musiała więc wzrosnąć. Dzienniki operacji, kolejne
`backend-build-receipt.json` i zapisy rotacji dają następującą historię.

| Klucz, skrót | Zdarzenie UTC | Rozmiar artefaktów po jednej nazwie [B] | Stan o 04:36 |
|---|---|---:|---|
| `37d13724` | 30.12 ok. 19:38 | 6 528 376 316 | Wycofany z grupy o 23:10:06 |
| `cf465d39` | 30.12 ok. 20:03 | 6 528 376 316 | Wycofany z grupy 31.12 o 00:03:52 |
| `7bbdc260` | 30.12 23:08:27 | 6 529 002 452 | Bezpośredni rollback |
| `3f98608f` | 31.12 00:02:44 | 6 529 276 388 | Bieżący pakiet |

W drugim spisie grupa miała 13 046 202 368 B bloków, z czego tylko
200 704 B wyłącznie w grupie. Pozostałe **13 046 001 664 B** są również
widoczne przez cache. Późniejsze sprawdzenie obu zachowanych kluczy
dało 6 522 843 136 i 6 523 158 528 B, po 25 artefaktów. Każdy z tych
plików liczymy raz. Różnica pomiędzy saldem całego wolumenu a tymi
blokami to **−81 051 648 B**. Obejmuje pozostałe zmiany, m.in. rotacje
`master`, zmiany cache, drobne pliki i ewentualne wcześniejsze alokacje.
Nie ma dowodu, że dokładnie tyle zwolniła konkretna operacja GC.

Dla `master` (`640d5b48c…`) poprzednie klucze `580a292a`, `078548e8`
zastąpiły po kilku rotacjach `0df4e139`, `6a77cb05`. Ze zmierzonych
12 851 994 624 B grupy tylko 315 392 B były wyłączne. Suma współdzielonych
bloków obu grup, 13 046 001 664 + 12 851 679 232, dokładnie odpowiada
25 897 680 896 B w polu `shared_link_bytes` drugiego spisu.
Odczyt pozostałych siedmiu grup wskazuje te same publikacje po obu
stronach okna. Dowiązanie w cache nie jest kolejną kopią.

## Rekonstrukcja zmian w cache i granice pewności

Pierwszy odczyt zachował sumy bez wykazu dowiązań każdego pliku.
Rekonstrukcja korzysta z [wcześniejszych pomiarów i spisów](fullmag-dev-storage-progress.md),
list artefaktów w zachowanych dowodach, kolejności publikacji i rotacji.
W pierwszym cache przyjmujemy 11 kluczy. Dla jednego z nich rozmiar
6 426 812 404 B wynika z różnicy. Historyczny plik blokady nie dowodzi
tożsamości tego wpisu. Dla drugiego cache przyjmujemy osiem ostatnich
różnych publikacji. Poniższe wartości są modelem spójnym z pomiarami.
Z samych sum nie można jednoznacznie odtworzyć listy usuniętych inode.

| Rekonstrukcja [B] | Początek | Koniec | Zmiana |
|---|---:|---:|---:|
| Artefakty nazwane przez grupy, 14 → 16 generacji | 90 142 758 800 | 103 211 919 648 | +13 069 160 848 |
| Artefakty nazwane przez cache, 11 → 8 wpisów | 71 126 293 492 | 51 734 418 632 | −19 391 874 860 |
| Reszta rozmiaru logicznego, w tym metadane | 1 604 265 | 1 504 810 | −99 455 |
| W tym powtórne nazwy artefaktów, 7 → 4 wpisy | 45 222 190 612 | 25 922 214 272 | −19 299 976 340 |
| Tylko cache, po odjęciu powtórzeń | 25 904 102 880 | 25 812 204 360 | −91 898 520 |
| Artefakty po odjęciu powtórzeń, bez metadanych | 116 046 861 680 | 129 024 124 008 | +12 977 262 328 |

Pierwsze trzy wiersze sumują się do L. Dwa ostatnie są innymi widokami
tych samych danych. Model daje spadek samodzielnych danych cache o około
92 MB, choć po ścieżkach widać spadek o 19,39 GB. Różnica między zmianą
unikalnego rozmiaru logicznego artefaktów a zmierzoną zmianą alokacji
wynosi 12 312 312 B. Obejmuje zmianę alokacji względem długości plików,
dane spoza artefaktów oraz ewentualny błąd rekonstrukcji.

## Co zmienia nowy pomiar

Od wersji `774a131c341fbed28bfd1591c73b90246010b51b`
[czytnik](../../docker/all-in-one/backend_storage_inventory.py)
oblicza U, czyli sumę długości po jednej nazwie na inode, D = L − U dla
dodatkowych nazw oraz F = A − U dla różnic alokacji. Obowiązuje **A = L − D + F**.
Przy kolejnym rzeczywistym odczycie 31.12 po dalszych publikacjach
155 071 709 111 − 26 030 331 928 − 121 804 703 = 128 919 572 480 B.

- `by_owner` przypisuje bloki raz do grupy, wielu grup, wyłącznie cache
  albo pozostałych kategorii. Osobny widok kluczy pokazuje część przypiętą
  przez grupy. Nie dodajemy go do sumy właścicieli. Gdy choć jeden
  właściciel pozostaje nieznany, obserwator przedstawia różnicę jako
  `by_namespace` z oznaczeniem `namespace-only`. Identyfikator katalogu
  nie potwierdza tożsamości operatora.
- [Obserwator](../../scripts/podman_storage_watch.py) sprawdza obie sumy
  i zapisuje różnice tylko dla sąsiednich, zgodnych spisów tego samego
  magazynu i wolumenu. Rozróżnia nieobecny pomiar i zero. Zewnętrzne
  dowiązania, niestabilność lub brak nowych pól wykluczają rozliczenie.
  Nie nadpisano pomiaru dnia 0, więc pierwszy pełny przyrost według
  właścicieli wymaga dwóch nowych zgodnych próbek.
- Planowanie miejsca musi uwzględniać pakiety przypięte przez wszystkie
  grupy oraz szczyt podczas następnej publikacji. Sam limit wpisów cache
  nie ogranicza sumy bieżących pakietów i rollbacków. Przy rozmiarach
  tej grupy każda kolejna grupa z dwiema odmiennymi publikacjami może
  dodać około 13 GB nawet przy niezmienionym limicie cache.
- Weryfikacja zgodności po samym `git add` ogranicza zbędne publikacje.
  Zmiana kodu, narzędzi lub pochodzenia nadal wymaga osobnego dowodu.
  Wycofanie przypięcia należy do procedury zamknięcia zweryfikowanej,
  bezczynnej grupy. Obniżenie progu cache nie zwolni jej aktywnych plików.

## Potwierdzenie na następnym zdarzeniu, 31 grudnia o 09:07:11 UTC

Po włączeniu liczenia po inode porównaliśmy dwa dodatkowe spisy poza
harmonogramem dziennym. Liczba grup wynosiła 10 w obu. Alokacja wzrosła
z 128 919 572 480 do 135 504 732 160 B. Jedyny niezerowy składnik
`by_namespace` to **+6 585 159 680 B** dla grupy `18c92801…`.
Rekord control identyfikuje ją jako
`fullmag-worktree-f5-panel-restore-7fb600d8b177b149`.

| Zdarzenie | Potwierdzenie na plikach |
|---|---|
| Wszedł klucz `9df0d04a4d16` | 6 590 820 100 B długości, 6 585 090 048 B bloków artefaktów, po dwie nazwy. Inne pliki tej grupy dały saldo +69 632 B. |
| Z cache zniknął klucz `7bbdc2600c7b` | Wszystkie 25 plików pozostało w rollbacku `228ad6886…`. Liczba dowiązań każdego spadła z dwóch do jednego. Zajętość pozostała równa 6 522 843 136 B. |
| Pozostał klucz `3f98608fc468` | 25 plików po dwie nazwy. Bieżące artefakty nadal zajmują 6 523 158 528 B. |

Rozliczenie zmian daje ΔL − ΔD + ΔF = 6 652 705 575 − 61 817 648
− 5 728 247 = **6 585 159 680 B**. Taką samą wartość daje różnica A.
Różnica długości dwóch zmienionych zestawów, 6 590 820 100 −
6 529 002 452, odpowiada dokładnie zmianie D. Tym razem da się wskazać
każdą składową. Spisy są tylko odczytami. Zachowano wszystkie przypięcia
i pierwszy dzienny zapis obserwacji.

## Zmiana numeru urządzenia po restarcie WSL

Podczas późniejszej kompilacji 31 grudnia WSL uruchomił się ponownie.
Dla blokady globalnego budżetu zmienił się numer urządzenia 2096 → 2112.
Inode 1708365, tożsamość maszyny, UUID systemu plików, katalog magazynu
i polityka pozostały zgodne. Stary czytnik odrzucał cały rejestr.

Dla domeny uwierzytelnionej przez Podmana z UUID w kluczu magazynu
wiążemy numery urządzeń blokady i zajętych miejsc kolejki pod tą samą
blokadą plikową. Sprawdzamy każdy inode. Odczyt nie zmienia dziennika.
Nowe numery zapisuje atomowo dopiero kolejna transakcja zmieniająca stan.
Pozostałe domeny wciąż wymagają ścisłej zgodności numeru urządzenia.
Pierwsza kontrola po zmianie odczytała rewizję 753, 32 zamknięte wpisy
i wciąż aktywną rezerwację 60 129 542 144 B. Sam restart hosta nie
rozlicza procesu budowania ani nie upoważnia do zwolnienia miejsca.
