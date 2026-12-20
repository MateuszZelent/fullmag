# Lokalne reguły siatki FEM i woodpile

Baza audytu i gałęzi `717bd2099f86d8deb130a548910fe81758a9b9a3`. Rejestr z 18.12.2026.
Każdy wiersz bez wyniku pomiaru lub uruchomionego testu ma status **NOT VERIFIED**.
Dowód z kodu nie kwalifikuje solvera. Wciśnięcie opisuje geometrię.
[Pomiary, wyniki i ograniczenia](../../validation/2026-12-19-woodpile-mesh-qualification.md) odróżniają próby na rzeczywistej siatce od testów kontraktu.

## Kolejność i kryteria odbioru

- [x] Odtworzyć utratę pól. Porównać scenę, skrypt, IR, wejście Gmsh, raport po generacji i identyfikator siatki użytej w Compute.
- [x] Dodać parametryczny szkielet, powłokę i stabilne reguły. Sprawdzić przesunięcia, obrót, zmianę topologii, odmowy i zgodność starych pól.
- [x] Przeprowadzić edycję i pomiary przez Inspector oraz viewport. Odtworzyć zapis, undo/redo, konflikt, anulowanie, błąd i powrót do ostatniej siatki.
- [ ] Wykonać pomiary poniżej, kwalifikację czterech ścieżek, kontrolę API, przeglądarki i dokumentacji. Przejrzeć diff i dowody, następnie CI, merge i zamknięcie grupy.

| Usterka | Stan i przewidziany dowód |
| --- | --- |
| P0–1 | Utrata opcji w migawce Build. Porównać pole wokół centroidu w Gmsh z zapisaną sceną i Compute.  Gmsh potwierdzony w `test_quality_box_reaches_live_gmsh_and_refines_the_ranked_centroid`. Dalszym dowodem jest test zapisu sceny w Rust. |
| P0–2 | Brak regionów na zwykłej ścieżce. Porównać dwa obiekty o tym samym kształcie w Build, Auto i Compute, również interfejs.  Przeszły `test_interface_fields_reach_build_and_automatic_compute_by_identity` oraz `test_rotated_region_shape_agrees_in_build_auto_compute_and_conformal_occ`. Dotyczą wejścia do realizacji. |
| P0–3 | Sprawdzić brak tablicy, jawną pustą tablicę, pełny raport i obcą generację.  Vitest w `MeshDomainSpecs.dom.test.tsx` odrzuca obcą rewizję i brak statusu. Testy API mają prefiks `mesh_realized_size_fields`. |
| P1–1 | Zmienić drugą z dwóch identycznych reguł i odtworzyć po eksporcie oraz cofnięciu.  Vitest sprawdził duplikowanie i cofanie. Python sprawdził `test_editable_dsl_roundtrip_keeps_stable_identity`. Osobne potwierdzenie archiwum jest w teście Rust `woodpile_project_fms_reopens_edited_geometry_and_distinct_local_rules`. |
| P1–2 | Porównać etykietę i wynik budowy po wybraniu jednego z dwóch obiektów.  Vitest w `MeshDomainSpecs.dom.test.tsx` potwierdził etykietę Build Domain from Selection. Publikacja obejmuje wspólną domenę. |
| P1–3 | Zmienić rozstaw, nazwę i orientację, usunąć cel, ponowić przypisanie.  Przeszły `test_selected_layers_follow_owner_and_reject_changes_of_topology`, `test_study_to_ir_preserves_parameters_under_rename` i testy przypisania par. |

## Rozszerzenie z 19.12.2026 • Mesh → Edge

- [x] Po aktywacji pokazać w jednym widoku wszystkie krzywe CAD, oddzielić wskazanie i wybór. Zweryfikować kliknięcia wielu krawędzi, wyjątki, zmianę poziomu encji i podgląd grubości przed Apply.
- [x] Sprawdzić regułę pochodzącą z katalogu zgodnej geometrii przed budową. Porównać Python, zapis sesji, manifest i ponowny odczyt .fms. Zmiana rewizji, utrata lub niejednoznaczność referencji wymaga odmowy.
- [x] Zmierzyć rzeczywistą siatkę Gmsh dla dwóch odseparowanych sześcianów. Porównać tło, jedną krawędź, wszystkie 24 i 23 z wyjątkiem. Na środkowych 50% każdej krzywej mierzyć długości boków liniowych czworościanów dokładnie na krawędzi. Wymagać co najmniej 20% spadku mediany na wybranych krawędziach obu obiektów względem tła. Na drugim, nietkniętym obiekcie w próbie pojedynczej dopuścić 15% zmiany. Wykluczona krawędź ma być co najmniej 25% grubsza niż przy zaznaczeniu wszystkich. Pominięcie naroży ogranicza wpływ zgodności na końcach, a margines 15% uwzględnia dyskretną zmianę liczby odcinków.
- [x] Dla dwóch prostopadłych prętów po Union sprawdzić wciśnięcia 5 i 3 nm. Niezależnie od generatora sprawdzić oba równania elips na próbkach krzywej z tolerancją 0,01 dla bezwymiarowej reszty i wymagać niezerowej rozpiętości pionowej ponad 1 nm. Dla 25 nm × 10 nm półosi granica odpowiada w przybliżeniu 0,05–0,13 nm błędu normalnego. Sprawdzić ręczne wiązanie i filtr przecięć. Wymagać spadku mediany średnic najbliższych magnetycznych czworościanów o co najmniej 20% przy krzywej względem tła przy tym samym wciśnięciu. Osobno raportować sondy dalekie. Próg jest znacznie słabszy od stosunku celów 1,5 do 12 nm, bo rozmiar tła ogranicza też geometria złącza.
- [x] Budżet każdej z dwóch grup pomiarów to 600 s i 4096 MiB RSS procesu testowego. Rejestrować liczbę próbek i koszty, brak próbek jest błędem. Zachować rozróżnienie między testem pola, rzeczywistą siatką i solverem.

## Kontrole etapów

- `17387ac27784f1cd3777c29ae405a09dbbbc0592` — wykrywanie szczelin. Dwa testy `test_airbox_feature_refinement.GapCoverageTests` przeszły. Dla 257 grup sprawdzono 32 896 par i 18 pól odległości. Test grafu używa atrapy Gmsh. W pełnym module dwa błędy zależności CAD i dwie pominięte próby na hoście wymagają weryfikacji zarządzanej.

- `5c8c4794ef86c786e7da9a4fa7b3d5e26c80a233` — Python, wyrażenia Gmsh, geometria, diagnostyka i próby kwalifikacyjne. W zestawie 50 testów logiki 45 przeszło, 5 prób z zależnościami CAD pominięto. Dodatkowe 12 testów analizy i źródeł referencyjnych przeszło. Regresja wykazała dopuszczenie ponownego użycia siatki pomimo odmiennej polityki interfejsu. Po poprawce test przeszedł. W próbie dwóch identycznych brył na ścieżkach Build i Auto/Compute sprawdzono wejście planera do etapu poprzedzającego Gmsh. Brak jeszcze potwierdzenia po realizacji. Zweryfikowano mapę źródeł 0100.

- `4f475738c6fe7476ee7d2112c051014e74433308` — dedykowany przykład FEM i scenariusz Chromium. Import przykładu bez materializacji, składnia JS i 78 testów kontrolera przeszły. Sesja `woodpile_mesh_qa` ma jeden obiekt `woodpile-coupon`. Uruchomienie przeciw działającej aplikacji pozostaje otwarte.

- `4227715af474b16dee877dce1a132b041b101949` — diagnostyka STL, przekrój i sonda. Z 28 prób 23 przeszły, 5 pominięto z powodu zależności CAD. Sonda zgłasza niejednoznaczność przebiegu po wspólnej ścianie. Powtórzone pobieranie pliku `8_sublayers.stl` z Zenodo dało HTTP 403, odebrano 0 bajtów modelu.

- `5efd2e51f11cd3ae431b14dace6f51adda25148a` — serie wciśnięć, podpowiedzi na podstawie jakości i kierunków magnetyzacji, interfejsy materiałów, weryfikacja składowych kotwicy. 56 z 61 testów Pythona przeszło, 5 pominięto z powodu zależności CAD. Trzy mapy naukowe oraz 63 testy ich kontraktu przeszły. Odświeżono schemat DSL.

- `63cc787b8361dc30271e2b7cb8e944ea6f9651fe` — dziedziczenie, obrazy okresowe i odrzucanie niezgodnych ograniczeń. 67 z 73 testów przeszło, 6 zależnych od bibliotek CAD pominięto.
- `e93d67e984140badb668c41e83c3edb1a9031182` — kontrolery uruchomień i programy kwalifikacji. Przeszło 136 testów kontrolerów, 24 testy logiki pomiarowej i kontrola składni powłoki. Te wyniki nie potwierdzają uruchomienia solvera.
- `1b23e5652c95b3d31888ad7a7b827721f0106f92` — Chromium sprawdza odzyskanie stanu przez odczyt po utracie odpowiedzi, odrzucenie zapisu z błędną rewizją oraz zachowanie obrazów. Przeszło 78 testów kontrolera i kontrola składni JS. Weryfikacja w przeglądarce jest jeszcze otwarta.

- `3471205e76457efc96146503f2d8445726b45936` — warunek całego kwadratu na prostym odcinku pręta i rzeczywiste wymiary okien pomiarowych dla punktu, powierzchni i pary. Dwa nowe testy odtworzyły błędy. Po poprawce 46 prób przeszło, 6 pozostało do weryfikacji CAD.

- `7ea8d0170a6a2a0461c30e1788880b647be570be` — próba rzeczywistego kliknięcia po wcześniejszym wyborze z listy. Po utracie dwóch odpowiedzi przeglądarka ma potwierdzić zgodność treści, klucza i jednego ID budowy oraz odczyt z historii. Przeszło 136 testów kontrolerów i kontrola składni.
- `a172c4ea0bd940c2efa13199bd5ecda3b01375f4` — P0–2 i przypadki 01, 04, 15. Obrót i wysokość cylindra, śledzenie objętości po fragmentacji, stan wnętrza powłoki i odrzucanie niekompletnych pomiarów. 74 z 81 testów Pythona przeszły, 7 pominięto. Przeszło 26 testów procedur pomiarowych i dwie walidacje naukowe. Wymagany test z Gmsh.
- `00adf9c84f16c7e97d89847e5870077a49b0d279` — GCC 11 przerwał dwie próby budowy zależności MFEM. Obejście dla części hostowej jednego źródła CUDA objęte sześcioma testami recepty. Próby `b7365780da2d49f4a15dd404ebb133e9` i `60248738716a44de8605e9994bfd7b17` zakończone błędem.
- `04b662460326dc822cd3505b67ecaf59f2453c7c` — sprawdzenie otwarcia bajtów archiwum projektu przez API, zgodności skrótu, wersji i polityki. 78 testów kontrolera i kontrola składni przeszły.

- `7daf8ff36d64963ef178a089858f2927af441236` — aktualizacja odnośnika do ekstraktora geometrii w mapie źródeł. Przeszło siedem lokalnych kontroli map.
- `2d72a12cf9c1fa2479029deb5c74efd2b10341e2` — dowody pracy w obu motywach i zachowania siatki po zerowym rozmiarze. Kontrola składni JavaScript i 136 testów kontrolerów przeszły. Chromium oczekuje na środowisko DEV.

- `1d471c3c648e090788fd2f6644cb6ca129d7f737` — próba `ca343c890d2f44958d5df30f4f8401c1` wykazała drugi błąd GCC 11 w `nonlininteg_vecconvection_pa.cpp`. Obejście dla części hostowej jednostek CUDA celu MFEM przeszło sześć testów i kompilację obu źródeł.
- `ca9755b692617d1f54d42459960b1e60aff72371` — kontrola E z pomiarem solvera, progami B/E i kosztem. Przed poprawką trzy błędy testów, po niej 66 testów przeszło. Odróżniamy przekroczony budżet od zmierzonej rozbieżności. Wynik fizyczny oczekuje na pakiet natywny.

- `8be8795556f9a71b34360a6f6a48aec23c779318` — próba `7f355b79c77b4196953b3b75342173dd` zakończyła kompilację CUDA, po czym GCC 11 przerwał kompilację CPU w `bilininteg_dgtrace_ea.cpp`. Nowy test wykrył brak zabezpieczenia celu CPU. Po poprawce przeszło siedem testów MFEM, jedenaście konfiguracji hosta i kontrola środowiska SLEPc.

- `c4ec3089cc0b89e3ed4f2509f3aede21b527e484` — Rust, ADR, macierz i API. Własny obraz zależności `sha256:cbcc6f8685524b4280adbc630b74930538412746ba7860d8ed73f8ff9d0e7bdc`, próba `c1be1f562107464b92f08121854ee749`, potwierdzony cel `86-real`. W `69e5b7426b804162b44d91cfa252d9d5` kompilacja zakończyła się z kodem 0, kontroler zatrzymał publikację po zmianie źródeł. Kontrola mountów Compose przeszła, inspekcja potwierdziła dwa odczyty źródeł RO. Powtórzenie przy stabilnych źródłach w `08e5973d91f7402086085fca54698a48` opublikowało pakiet i uruchomiło API. Stan źródeł pakietu `dirty` wyklucza kwalifikację urządzeń.
- `dd9baefb3106aa028f04cf2f1369d5cc42c4000e` — UI i generowane OpenAPI. Po korekcie klucza wiersza Inspectora oraz odpinania Escape przeszło 665 testów w 24 plikach. Codegen `34b063193bd6966bd99b9c96ee2a5e4e0e0b88897ee1324df91bdc69d127f11c`. Próba `dbec0888d8244c05ababf29eaa2b6f17` przeszła wraz z TypeScript, Vitest, ESLint i React Doctor dla 83 plików. W kontroli narzędzia pozostało 26 ostrzeżeń. Przeszło także 59 testów kontrolera i walidacja zmienionych dokumentów naukowych do tego SHA. Osobna kontrola `check-design-t1` zgłasza istniejącą rozbieżność wysokości przycisków również na bazie.

- `ae0390aa5860d9c63c146cf64c28df7cb50ef7f8` — po błędzie objętości i operacji OCC na rdzeniu (`1d36f1051be04dd29b68f0a2d4f9f6ab`) zszyto cztery płaty i zastosowano łuk elipsy. `woodpile-meshing-contracts` w Compose, 204 testy w 13 zestawach bez pominięć (`f8197fe6704f4b6d96358cff52ab331e`), w tym niezmieniona tolerancja objętości i brak przegród. Siedem map źródłowych przeszło kontrolę.

- `12ed353d44b8ae5ecc79eb09bdc7e52f115e0a03` — osiem grup kwalifikacji pokrywa 30 identyfikatorów dokładnie raz. Zachowano budżet czasu i RSS dla każdej próby. Przeszło 59 testów kontrolera. A/B w Gmsh 4.15.2 (`7739f5a175f04b61944d00daba883dbf`) dało stosunek median 0,3970 w środku i 0,9723–1,0513 poza środkiem.

- `9b599cf1ea26e6ff69e95ebd1e2291c56356bbdd` — publiczne instrukcje Inspectora, obiektu Woodpile, trwałych pól i przykładu Python. Przykład wykonano do IR i serii wciśnięć. Sprawdzono IA, przykłady, granicę publikacji i mapy źródłowe. D9/D8 (`a380dd997c834198abf0844d6d22de30`) dało 3,32 i 8,45 nm w narożniku. Wariant z wyjątkiem obniżył minimum mean ratio w magnesie z 0,01975 do 0,00231. F-gap i F-tangent odrzucono przy nieaktualnej regule. F-gap-mesh powstał z osobnymi prętami (`11fd5fb3925648e88ed88cfecbc93758`).

- `ef257d7dbd1be62968c794da6f6e76cb877025ef` — R1 po korekcie interpolacji B-sklejanej przeszedł (`5fc8db4f448740d68365fed67b51db55`). Wcześniejsza próba `570f402c4e314c73ae7b06f5d63a6b24` odtworzyła niemonotoniczność przy biegunie. Po poprawce 206 testów w 13 zestawach przeszło bez pominięć (`f28c7956752a45bc92016367dfcfe764`), w tym brak zamiany CAD na STL po błędzie. Siedem map źródłowych przeszło kontrolę.

- `a8629ddb6904f24bad372d75e057f6003e87af34` — przypadki 03, 04 i 07. Równoległe sondy w Pythonie i w UI rozróżniają najkrótszy pełny odcinek, brak trafienia i ucięcie. Przeszło 15 testów Pythona, kontrole dokumentacji i pełny zestaw frontend-woodpile (`ac6ee2eabf094a25babc715c6c2e7290`).

- `06d8e223adc41df754b9d05d1544ab955b4d19fc` — po zgrupowaniu źródeł odległości 9 i 8 punktów otrzymało osobne pomiary przy jednym wspólnym polu na generację (`1b8d5caacd184ff3995061aa90606411`). Przeszło 210 prób w 14 zestawach (`617224307ea24d279a1c17329d0420b8`) i 5 dotychczasowych kontroli jakości. Próba C0.5 przy promieniu 20 nm ponownie przekroczyła 4096 MiB (`246e90d175f24e37a5abd489507550ae`).

- `9bf80ed39487583981af5701e10985d28097309d` — włączenie `master` do `47faa98a035740ec92ad99732dfd5ecf2b9fbdca`. Jedyny konflikt dotyczył skrótu DSL. Odtworzono schemat z obu zestawów źródeł i nowych opisów pól. Test porównujący pełną zawartość ze schematem z generatora przeszedł. Poza schematem zestaw dodanych i usuniętych linii odpowiada zmianom z `master`. Kontrola białych znaków względem gałęzi bazowej przeszła.

- `1a3379a0cbeb2942fdddaee595ee40e92cb01008` — zapis pomiarów A–E, szczeliny i R1, kontrola odnośników i tabel. [PR #874](https://github.com/MateuszZelent/fullmag/pull/874) utworzony z tą rewizją. W pierwszej próbie Rust `53b004261e63435bbc566244493a1d4e` przeszły moduły IR i planera. Test edycji błędnie oczekiwał powodzenia dla węzła wysuniętego na zakończenie pręta przy przesunięciu 20 nm.

- `989f777bbeb943cf41cd45d865692558f70cecaa` — [CI Control Room](https://github.com/MateuszZelent/fullmag/actions/runs/50435785198/job/155620211413) wykryło trzy wywołania odświeżenia poza kontrolerem viewportu. Zmieniono znaczniki, strefy i przeciąganie. Ponowne sprawdzenie czterech wzorców z `viewport3dInvalidation.test.ts` objęło 285 plików. Kontrola architektury przeszła.

- `debbead382f9005395170786366d4d4cb8c7107c` — w próbie `6eb2bfe7aeee42aca0f9ceff52e53dbb` zaliczono 2 testy IR, 2 planera i 6 edycji geometrii, w tym przesunięcie 15 nm i odmowę dla 20 nm. Dwa testy modyfikacji skryptów wykryły brak wiązań `local_rule.<id>.hmax` w analizie statycznej. Zapis kanoniczny z `by_id` utracił też właściciela.

- `57fc1fbe56d38356dbc65033cb9cca1bc8d4910a` — procedury Compact oraz HXT, 28 testów pomiarów i 59 testów kontrolera. Kontrola `85165ab9fe584450b526ca3b9c855eb9` objęła 668 testów w 25 plikach, w tym 2 testy odpowiedzialności za odświeżanie sceny, TypeScript i ESLint. React Doctor przeskanował 84 pliki i zgłosił 19 ostrzeżeń o złożoności, 6 o kluczach wierszy, 1 o ręcznym przerwaniu skanu i 1 o przeszukiwaniu krótkiej listy kluczy starszego pola Box. Przerwanie zeruje stan bieżącego skanu, a `finally` sprawdza jego tożsamość. Lista kluczy ma stały rozmiar, niezależny od liczby skrzyżowań.

- `2ded768a86dfa437aeff4524b5f89d10fa1842ae` — poprawka ścieżki statycznej `cursor.rs`. W próbie `f390e6e52fe94ca98ea12ee728a1b7cf` przeszły oba testy niezależnej zmiany reguł i odmowy po utracie celu, a także klasyfikacja woodpile. W API 30 z 34 prób przeszło. Wykryto brak kształtu w bezpośrednim odtwarzaniu projektu, dwa niepełne opisy scen i niezgodne środowisko kolejki testowej.

- `a3457c1ad54fd5c9eb14c0d737b196f7161517ba` — próba `8bb2c10d52e54f208f7cd907ec97b953` przeszła 212 testów z Gmsh. Wspólna siatka OCC miała 32 osobne dodatnie markery magnetyczne i powietrze. Grupy 32 brył i granicy zewnętrznej obsłużono 12 zapytaniami odległości dla 528 par.

- `ce24e4e99e383579c6e6479cc0e964715511520e` — odtworzenie edytowanej geometrii bezpośrednio ze sceny. Przed poprawką projekt kończył zapis błędem `Unsupported geometry kind 'Woodpile'`. Po poprawce przeszło 8 testów API Pythona. W skrypcie po zmianie okresu na 94 nm zachowano `object_id`, cele 2 nm i 1,5 nm, wykluczenia i nadpisania obu reguł. Próba Rust `8fcfdd1b85c94d9f9eda89017a8a12f7` potwierdziła dwa pełne zapisy i ponowne otwarcia `.fms` w niezależnych instancjach aplikacji.

- `16815d89e118132241d4727afb6c256fbf0de8f0` — izolacja testowej kolejki od gniazda działającej usługi i uzupełnienie danych testowych scen. Przeszło 59 testów kontrolera oraz 47 testów Rust, w tym 34 API, w próbie `8fcfdd1b85c94d9f9eda89017a8a12f7`. Seria Compact i obie macierze D przeszły w limitach. Szczegóły w [raporcie](../../validation/2026-12-19-woodpile-mesh-qualification.md).

- `cf758f464aff85f55b6bd7bce6ede0cfd1e76abc` — rozdzielenie obszaru pomiaru od rampy. Zmierzono A–F i R1–R2 z ograniczeniami opisanymi w raporcie. Pakiet `2c820fcf4f1149c5bdc57ab77418f077` odpowiada tej rewizji. Próba `d8efa8cca20f49bc86fcd9f3e26d2846` wykazała brak natywnego FEM w osobno zbudowanym module Python.
- `9a5283d3e6bee9a823bce5c644ee17ddf8773b21` — wspólny graf funkcji solvera CLI, API i modułu Python, pełne rozliczenie zamykania procesu. Macierz czterech wywołań Cargo z atrapą i 30 testów bramki pomiarowej przeszły. Obie regresje reprodukowały problem przed poprawką. Ponowna kwalifikacja wymaga przebudowy pakietu.

- `3a76daaa1c87840eeaa8bf9b1aedf6b542ed9e08` — przykład Chromium z jawnym katalogiem wyników w `/state`. Odtworzono `docker_startup_output_mapping_required` i potwierdzono poprawne ścieżki po odczycie przykładu w DSL. Zapis do checkoutu nie jest potrzebny.

- `8419cd08b38a42694219a51952241932d84686b4` — kontrakt wyboru CAD związany z rewizją oraz progi akceptacji przed pomiarem. Zweryfikowano spójność noty z kontraktem i przypadkami pomiarowymi.
- `6eb0730507b95450a0b8114f86f358d5556ff202` — po anulowaniu przed startem uzyskano stan `released` oraz niezmienny dowód `preparation_no_spawn`. Kontroler przeszedł 41 prób. Przypięty plan `497613356729984f6143367821f99ba7cb94f6bec197d0a5cb98919e887fca05` zweryfikował komplet plików i brak wykonania, zamknął uszkodzony backend i zachował pierwotny stan. Archiwizacja `768f397f418e4a49baf83d27898429b1` zakończona statusem `succeeded`.
- `a5150c233d0a9cbd3c959fb1c6fc54652599daf0` — mniej blokad przy rezerwacji i rozpoznawanie zwolnienia przed startem procesu. Odtworzono błąd na próbie `e7edab581fdd4921a551313c8c4e324e` i sprawdzono dowód zwolnienia rzeczywistej dzierżawy. Przegląd źródeł i diff przeszły. Regresje Rust i nowa aktywacja wymagają nowego backendu, status **NOT VERIFIED**.

- `70b4f2309761b60588bcc92572667b7fac7d2a0a` — katalog OCC i reguły CAD w DSL, IR i API. W siedmiu lekkich zestawach Pythona 67 testów przeszło, 17 pominięto z powodu wymaganych zależności. Pomiar Gmsh i kompilacja Rust pozostają otwarte. Review wykryło potrzebę rozdzielenia próbek materiału i powietrza, poprawy własności wolumenów i łuków na nasadkach. Wprowadzono regresje i poprawki.
- `f14346704be01d72d2bf6cfabc24e56c704a4b4e` — wybór encji i obszar zagęszczenia w widoku, obsługa wyjątku, narzędzie Edge. Review ujawniło konflikt wyboru R3F w trakcie gestu. Wyłączono równoległy wybór obiektów w trybie CAD i dodano regresję. Przeszło 78 testów kontraktu przeglądarki, 59 testów kontrolera weryfikacji, Node syntax check, kontrole architektury i API oraz walidacja publicznych instrukcji. TypeScript, generator API, działanie w przeglądarce i solverze pozostają **NOT VERIFIED**.

- `b5d8435186e36f490fd2c11978dd08a8bc558bd8` — stan po włączeniu Edge i zamknięciu poprzedniej próby. Weryfikacja dokumentów i identyfikatorów przeszła. Pakiet próby `bab53f8d05d34bb98a862fa73bd2a308` zbudowany. Dwa pomiary zasobów przed Ready, ostatni etap po 69,149 s przekroczył budżet 60 s. Brak dowodu gotowości.
- `ec4a6415979ac94f51344c807edec2fae79893b6` — nowa grupa Linux DEV ma 180 s na start. Zachowano świeżość próbki, ustawienia istniejących projektów i granice odzyskiwania. Zaliczono 33 testy kontrolera i 8 przypadków usługi. Potwierdzony stop `942b48bede454966b7e147c2adaa45d1` dotyczy pustej grupy, bez uruchomienia obliczeń. Archiwizacja `40f6bccefc2943fbb487ad63100668c0` zakończona z zachowaniem historii i prywatnego rejestru.
- `b556de4f7771e501348229776927b2ae9dfa4c25` — przypisania materiałów po Auto i ponownym imporcie, dokładność parametrów i typy liczb. Obie regresje odtworzone przed zmianą i usunięte. Python lokalnie 69 zaliczonych, 17 pominiętych. Odrzucenie nietrwałego tagu i brakującej rewizji wymaga wykonania w Rust. Kontrola paska narzędzi czeka na generację klienta.
- `f71aaff2f6cb7937e6681fb75f00587e5d961b48` — dwie ścieżki instalacji po jednym wywołaniu Cargo. Test obu katalogów oraz macierz czterech wariantów z atrapą Cargo przeszły.
- `d139d6b292213dcbd62ce3c8fb84b8898b5c28f3` — ponowienie autoryzacji przed uruchomieniem z tą samą rezerwacją, niezależna obsługa pozostałych zasobów przy Stop. Zweryfikowany zakres testów kontrolera i kod ścieżki Pending. Dwa nowe testy `preparation_prelaunch` czekają na wykonanie w grupie zadania.

- `207df098168ca0c3a2da5b8b530d3c4de9e13447` — zapis przeglądów CAD i archiwum wcześniejszej próby. Kontroler DEV `3efefc89ed374d5ea6f6ecb31fc3aa03` potwierdził uruchomienie usług. Pierwsze przygotowanie zaakceptowanej próbki zakończyło się po upływie limitu weryfikacji uprawnienia. Nie wykonano kroku solvera.

- `957bd67840968afe793b35e6e78cf04669258e58` — oryginalne przekroje R0. Po ponownym obliczeniu na czterech źródłach otrzymano identyczny JSON. Sprawdzono siedem map źródeł i odnośniki. Rozpiętość w STL różni się od MPH o 4,64%.
- `d682830abff59f27fa560e2248f8ec6c2b14a411` — 86 testów odzyskiwania. Kontroler potwierdził dla `b881e5a6231e4a1cbb37055cf3c2da44` zwolnienie blokady, zachowanie oryginalnych zapisów oraz zakończenie backendu kodem 0. Solver nie wystartował. SHA-256 potwierdzenia `68fc1b20cdd71dfa9e56a10e1ed0839399e6836e78e5035a431b2c26bf2fbff7`.
- `7b5276097f0eed8018c95a76ccf542034a0baa7e` — odczyt rekordów procesu podczas publikacji i ograniczony czas oczekiwania na sprawdzenie uprawnień w prywatnej grupie DEV. 59 testów kontrolera i kontrola wyboru regresji. Testy Rust wymagają odbudowanej grupy.

- `8f692f3da6615bf43b6100c4c3ceb23138f14057` — zachowanie jednorodnego stanu początkowego próbki po eksporcie do projektu. Import przez działające API potwierdził równoważność Pythona i odczyt geometrii. W sesji QA zbudowano 120 028 Tet4, w tym 64 431 w materiale. Osobna próba ponownego otwarcia w edytorze wykazała odmowę projekcji pustego `value` w presecie.

- `8de862014d2fadb8c0a070318cfe87d75b89b976` — ścieżki i typy OpenAPI z generatora grupy. Wszystkie trzy SHA-256 zgodne z potwierdzeniem `d37e662d3feace0af64764e6a73627f0352261f77ec15425c87aedd72721cedb`. TypeScript przeszedł w próbie `91d8470f861e4b71a207cb6b38110612`. W tej samej próbie zaobserwowano czerwoną regresję ponawiania Apply, błąd ESLint i dwa zgłoszenia sprzątania subskrypcji.

- `35b413e2e30ec6c429682f19dddef108e7510e86` — przykład Ni, porównanie 49 017 węzłów z MPH oraz dwóch siatek Gmsh. Na wybranym przecięciu 28 → 176 odcinków, na kontrolnych po 28.
- `2ca7afd2bc62a164ffd9ef03b22992d09b3e62cd` — scalenie bazy `af5ba41d92ad175eff8a240ff74c52f9fa7d2163`. Regeneracja schematu DSL, 45 testów zakończonych bez błędu, w tym 8 pominiętych lokalnie.
- `3ebf087090d9371c594a9b85c7bfcd2b86896008` — wybór w widoku, trzykrotny Build i ponawianie zapisu tylko w przypiętej sesji. Próba Chromium `51f1a17c17094c2e91808cd52332cb0a` poprzedza poprawkę ponowienia. Kontrola architektury oraz 59 i 78 testów narzędzi przeszły.
- `55ed92d95171dc04335f5fd58e3b723cf18ffcbe` — odczyt nazwanych elementów CSG i pustego pola wektora presetu w pliku FMS. Regresje na podstawie odmowy otwarcia modelu Ni.
- `64085260a19fbf8a6a918a81b740f86b988fb067` — ponowna kwalifikacja przy przeterminowanym pomiarze przed zużyciem pozwolenia. Odtworzenie na 28 prętach, kontrola anulowania, tożsamości i jednokrotnego startu.
- `2cae4796b078342a602baaac0d2e708837f108b2` — po udanym Make i odmowie dopuszczenia Linux odtworzono przekroczenie czasu zapisu stanu usług. Podgląd potwierdził 13 zapisów historii. Z 120 testów 74 wykonano na tmpfs i 46 na ext4. Na obciążonym ext4 jeden test blokad przekroczył 4 s. CI poprzedniego commita zakończyło 36 zadań sukcesem, 14 pominięto.

- `7d314d14011cf028bf3f2aba9eb4e75950b1b9cb` — instrukcja, pochodzenie interfejsów Ni i pomiar 28 prętów. Sprawdzono 49 017 węzłów źródłowych oraz dziewięć zamkniętych pętli przed zagęszczeniem i po nim.
- `713dc6f603cdc0591dbe5ace1eaac51d1c06b3bf` — integracja `4e766cede0b83fbb67515e6e0550552a6ccbf322` z gałęzi master. Ponownie wygenerowany schemat DSL obejmuje Woodpile i HysteresisSupervisor. SHA-256 schematu `e7d351c06913685600697b1e1362b4630781cdd9a16da84d0165dfe50971e74b`. Z 68 testów uruchomiono 60, pominięto osiem.
- `b64b01a714bcba42892237c0c2c12d8811763255` — odczyt dzierżawy tylko podczas zapisu metadanych DEV. Przeszły 32 testy. Po odtworzeniu grupy uruchomienie `01b16714f29946178c1e622894c55635` zakończyło się powodzeniem. Sprawdzono źródła tylko do odczytu i montowania obu usług, następnie wczytano osobno oryginalną powierzchnię i parametryczny model Ni.

- `11e36ceb38bfa5cae9d5c40a71b6594dd3bb2a5c` — ręczna polityka obiektu działa bez odczytu raportu automatycznego. Test regresji, 699 testów Vitest, typy, ESLint i React Doctor w próbie `f4dd05ca50c54013b22908c056fcf098`.

- `cb7ea0795114dc008bbc80c5836d3daba523d490` — ocena kontroli E rozpoznaje nazwy serializowane w Rust i rozróżnia pominięty pusty wektor od braku danych wejściowych. Regresja odtworzyła brak pola. Po zmianie 30 testów prób kwalifikacyjnych przeszło. Wynik testów jednostkowych nie zamyka pomiaru E.

- `3bd0eddec2736c80343e4e0132fc1416d76eb6bc` — podgląd przesuniętych warstw. Przed poprawką cztery wysokości warstw X miały wartość zero. Po poprawce testy obejmują 56 końców, a Chromium po HMR potwierdziło te pozycje w buforze WebGL. Kontrola `812d49d8d9e04ac3972e8c4ea154b731` obejmuje 700 testów w 29 plikach oraz typy, lint i React Doctor. Próba przeglądarkowa `223e4f4b5609403aa2b23097d12a9fde` zakończyła się później przy pobieraniu katalogu CAD przez proxy QA.

- `972c046429b7eb4a26b251f53a8c4375029928f3` — pełny model Ni. Potwierdzono przypisanie wszystkich Tet4 i węzłów, dziewięć pól z kroku 0, energie, zakres różnicy na granicy i rozmiary na końcach. Przeszło siedem kontroli map źródeł, testy dokumentacji publicznej i kontrola odsyłaczy.
- `9995ad29ea1397a985eca45f27e4b964fcdfd6f9` — rozliczenie przerwanego procesu sterującego Chromium. Regresja wykazała odmowę dla zakończonego procesu z utraconym wynikiem. Potem przeszło 79 testów i kontroler potwierdził dla `d681d672b33e45049fd673e985b50b15` stan `failed-confirmed`, brak wyniku oraz zwolnienie dzierżawy. Oba modele testowe zachowały rewizję 1 i pustą listę poleceń.

- `534033bd51e9756235b6d53fd9034507fb60c276` — powtarzalność pomiaru początkowego 28 prętów. Zgodność dziewięciu skrótów i energii w dwóch próbach, kontrola równania Gilberta i całek P1, kontrola odsyłaczy i tabel. Identyfikatory obu prób oraz ograniczenia są w raporcie.

- `f5e8fc8275d82a7fb8d4e5b8eae4b82b749ebbed` — przed zmianą próba `3770675115af4996ace0fd68f2d6d841` odtworzyła odmowę po przedawnieniu próbki. Po zmianie `3841b9ca8d244aada803ec0b369c40d7` potwierdza 92 testy Rust w 11 zestawach i zgodne skróty 2016 plików, także odmowę po zmianie właściciela i anulowaniu. Kod zewnętrznego procesu to 130, niezależny odczyt receiptu i logów potwierdził `succeeded` oraz `exit_code=0`. Ponadto przeszło 59 testów kontrolera.

- `e9b550f5f2bfac01a7fb1b26e439f750b7d81f1e` — limit pobrania katalogu dla dużych geometrii i test widoku 28 prętów. Próba `d18f6d24d09c4f2fa5423d6eef33cf2e` potwierdza 700 testów Vitest w 29 plikach, kontrolę typów, ESLint i React Doctor. Przeszło także 79 testów kontrolera, test tras proxy i test Rust budżetu katalogu. Pełny przebieg Chromium wymaga serwera z tym limitem.

- `3c78bb0e83f1d35dbbbdcb52e930ee9fe5823447` — szybsza identyfikacja przecięć na rzeczywistych krzywych OCC. Na archiwalnym katalogu potwierdzono 688 z 688 przecięć. Próba `b2c37ffac9be44dcabb7144207a6a806` wykryła zbyt mały obszar w teście zakończeń. Po powiększeniu go do 320 nm w obu kierunkach poziomych przeszło 240 testów, w tym pomiary Gmsh `8f65532e1476419a97f8f674d84418d0`.

- `29d7a4988f6dcbe99d96bc8fdec740e1f700a8ef` — publiczne instrukcje wyboru CAD, pomiary na dwóch bryłach i poruszającym się styku. Kontrole dokumentacji i 36 wykonanych zadań CI przeszły. Na tym pakiecie uruchomiono natywną próbę 28 prętów i potwierdzono ponownie siatkę B.

- `e53ff8237051b0ba2a120e92e861b9cbd2fcfc60` — próba `94f49270cf004e3cbc258ea5f7aacfcf` potwierdziła przedwczesne anulowanie trzech zapytań o katalog CAD. Po poprawce próba `7017e483dbcf4126be00a55121e6edc8` potwierdziła w Chromium położenia 56 końców, cztery łuki, edycję strefy, trzy budowy na próbce kontrolnej oraz właściwe odtworzenie reguł. Próba `09ea2a98661f42969580185be94d3e3c` przeszła, w tym 700 testów Vitest, typy, ESLint i React Doctor.

- `80e94a22c15aeb3aea7d6f4e7c05d874ad34b6af` — zestawienie 22 kroków PG-BB i kontroli pola Ni z badaniem w przeglądarce. Walidacja map źródłowych i tabel raportu.
- `611598b3a0004e53d9a514046bfe1a7de871307e` — integracja master. CI 50592860210 przeszło. W grupie DEV próba `b810ede740fb40dcb20f6371cc7800af` i pomiary Compact CPU `635a1907d4104fd2be677b8f02763075` oraz GPU `62b5f3cb02a7439783c526b8684c7851` potwierdziły wszystkie poziomy łącznie z globalnym E.
- `496f9d44a5fba3c7713c389dd8d54efda431673f` — opis odmowy Armijo i brak fałszywej zbieżności w UI. Odtworzono błąd na obu komunikatach z Ni. Po zmianie 731 testów w 32 plikach, kontrola typów, ESLint i React Doctor przeszły w próbie `a2af84bfc6a94d50b2ef3b779e2beeed`.
- `f080477a57a045352b1e7bb0a8698381b9d41a2e` — ponowna walidacja zgody na start pod blokadą współdzieloną. Regresja `ee881fc6556b45c9a80522f539e035f4` odtworzyła konflikt z odczytem. Po korekcie 93 testy w 11 zestawach Rust przeszły w próbie `62a9e8fbaecb414886db2afc9a15a14e`. Sesje tworzone przez testy używają tmpfs kontenera. Zapis trwały i działanie pod obciążeniem dysku wymagają osobnego sprawdzenia w działającej aplikacji.
- `a650ecc87bda6ec3373b0c76ee72eebf15656c5d` — zarządzana kontrola testów źródeł i pochodnych energii FEM w grupie zadania. 60 testów kontrolera i kontrola składni Pythona 3.10. Wykonanie wymaga zgodnego pakietu z czystej rewizji.
- `a6acc7a633ef0955244cbe96c750c8f9b1209a1b` — opis ostatniej odrzuconej próby oraz wycofanie zmian kierunku NCG i stanu pomocniczego na CPU i GPU. Kontrola noty 0580, przegląd naukowy i sprawdzenie diffu. Do potwierdzenia w kompilacji, testach natywnych i działającym solverze.

- `6353198bc603c2895f8bfaf8b87b42f7a6925842` — raport wymiany B/E, diagnostyka Ni i granice wcześniejszych prób. Pakiet DEV `863ee2504f8b45b5bcd42c5f8dbfa77e` zbudowany z tej rewizji, odczytano zgodne potwierdzenia zakończenia i weryfikacji. Próba testów natywnych `737f1d03e5ab4fffbf77035d11e22bc7` nie ma potwierdzenia zakończenia. Po 90 s zapisu stdout zachowano blokadę kontrolera. Kompilacja obu programów oraz test kontraktu źródłowego widoczne w częściowym logu. Brak wyniku testu pochodnej energii. W tej wersji potwierdzono ponownie obliczone pole Ni, a API odrzuciło krok 0.
- `79aadd9123acc8494d83c4654a7ce4da7f78a6a9` — walidacja stacjonarnej relaksacji CPU przy publikacji i odczycie, także bez wyjścia modalnego. Regresja na zapisanym błędzie Ni, kontrola zapisu i odczytu stanu oraz zgodności kryteriów w teście Rust, 60 testów kontrolera i walidacja noty 0580. [Etap Rust w CI](https://github.com/MateuszZelent/fullmag/actions/runs/50658207986/job/156315163467) sprawdził poprawiony przypadek kroku 0. Lokalna aktualizacja grupy odmówiła startu przy aktywnej blokadzie. Pełne powtórzenie z poprawką oraz test odczytu z rzeczywistym poprzednikiem CAS nadal wymagają osobnego potwierdzenia.
- `032acff495bc84626600dddf34bb653ca98f6340` — współdzielony odczyt rejestru hosta przy powtórnym sprawdzeniu wykorzystanego uprawnienia. Test obejmuje oba magazyny, blokowanie zapisu, epokę, token i brak drugiego startu. Po odtworzeniu odmowy na Ni i zmianie selektora przeszło 60 testów kontrolera. Powtórzenie na GPU wymaga aktualizacji grupy.
- `b9ff67a60a30dd6677cc73180f2cfbbf4708ebd0` — zwarty JSON dla dużych tablic po aktualizacji diagnostyki, bez zmiany limitów. Na dwóch zachowanych punktach odtworzono przekroczenie limitu i potwierdzono poprawność danych w rozmiarze poniżej limitu. Sprawdzono YAML i 60 testów kontrolera. Dodano regresję Rust z pozytywną i negatywną kontrolą rozmiaru oraz sprawdzeniem indeksu v3.
- `9f2ef7a815919390a1bd592a97af92ccb8ee3a4c` — w próbach R3 ograniczenie rozmiaru bazy do 128, sprawdzenie styczności i zgodności rejestrów zbieżności, jawny brak potwierdzenia fizyki. Dwa testy R3 i kontroler wykazały brakujące zabezpieczenia. Po zmianie 30 testów pomiarowych i 60 kontrolera przeszło. Odczyt obu rzeczywistych punktów odrzucił pierwszy numerycznie, a drugi poprawnie pozostawił bez kwalifikacji fizycznej. Walidacja noty naukowej przeszła.

- `1ca721984c1223a5438b49beb4bd68d5dd0cd3ea` — raport porównania tekstury 3D i dwóch prób dynamiki, instrukcja użycia w Control Room i Pythonie, rzeczywisty zrzut Edge, wizualizacja wektorów z potwierdzonego stanu. Walidacja map źródeł, odsyłaczy i przykładów oraz kontrola granic dokumentacji publicznej przeszły. Przegląd niezależny potwierdził zgodność obu pól z raportem i brak koniecznych korekt w zapisie metadanych i odczycie rejestru.
- `8edc01a2e6ad3a1126d8e1c0dc11e101a6e72350` — [test przeglądarkowy](https://github.com/MateuszZelent/fullmag/actions/runs/50672895207/job/156361296337) doliczył odczyt statusu konta MicroLab do 14 wywołań edycji tekstury. Odtworzono błąd z zarejestrowanej sekwencji. Osobno rozliczono jeden odczyt w tle, zachowując ślad, limit całego dokumentu i liczenie każdego zapisu oraz ponownego odczytu. Przeszło pięć testów Node, odtworzenie żądań z CI i kontrola składni.

- `2e2c4fe1b43a6173dec6b6a1534c05e27c65f5f6` — uzupełnienie rejestru etapów i przeglądu odpowiedzi dla obu tolerancji, sprawdzono 87/87 wcześniejszych commitów.
- `0c2f6d413f457d59cc8508d6d3718dfdbc4ae6bb` — poprawa fazy wymuszonej odpowiedzi FEM CPU, wymiany i statycznego pola wewnętrznego dla otwartego P1 bez DMI. Na wektorach Ni z dwóch poprzednich prób niezależne porównanie wymiany krawędziowej z macierzą kartezjańską dało błędy względne 1,32 × 10⁻¹⁴ i 1,28 × 10⁻¹⁴. Dla małego testu różnicy centralnej maksymalny błąd wzoru spadł z 85 do 5,37 × 10⁻⁹. Kontrola recept 60/60, mapa źródeł i selektory CI poprawne. Recenzenci wskazali włączenie preconditionera dla otwartego P1, kontrolę jego znaku, jawny błąd montażu, oznaczenie testów DenseReference i prawidłowe urządzenie w teście GPU. Uwagi uwzględniono. Testy C++ i Rust podłączono do CI. Lokalna przebudowa nadal zablokowana przez kontroler próby `737f1d03e5ab4fffbf77035d11e22bc7`. Wymagane ponowne obliczenie Ni i niezależna weryfikacja LLG.

## Przegląd niezależny

Wstępny przegląd wstrzymał integrację. Dla każdej pozycji potrzebne jest ponowne sprawdzenie na docelowych źródłach.

- Geometria i pomiary. Skrajny obrys, rozłączenie wnętrz, porównanie okien pomiarowych, własność po fragmentacji i warunki pełnego pokrycia. Poprawki przeszły testy logiki i testy CAD dla pojedynczej pary. Na ośmiu podwarstwach sprawdzono 56 końców, 688 łuków i pomiary wokół czterech wybranych krzywych. Pozostają ograniczenia powłoki i rozdzielczości na końcach.
- Kontrakt API. Rozmiar i układ współrzędnych regionu, przestarzała generacja, zmiana polityki interfejsu bez budowy. Dodano regresje Pythona i Rust.
- Interfejs. Przesunięcie i obrót podglądu, przynależność wybranej powierzchni, spójność markerów z listą, oddzielenie intencji od raportu oraz ponowienie po utracie odpowiedzi. Dodano próby w Vitest i Playwright.

## Przypadki użytkownika

| Nr | Próba i wymagana obserwacja |
| --- | --- |
| 01 | Warstwy, wyjątek i lokalne nadpisanie. Liczność trafień i osobny pomiar każdego węzła.  D9/D8 potwierdzone z Gmsh. Odrębny cel po nadpisaniu sprawdzono w `test_equal_balls_share_one_distance_field_with_per_hit_coverage`. |
| 02 | Kilka zbliżeń tej samej pary. Kotwica rozróżnia składowe albo wymaga nowego wyboru.  `test_pair_anchor_uses_connected_clipped_interfaces_and_rejects_lost_selection` i `test_gap_anchor_components_use_shared_faces_not_corner_contact` przeszły. |
| 03 | Szczelina. Sondy w powietrzu, brak mostka materiałowego.  F-gap-mesh potwierdza rozłączenie. `test_narrow_gap_control_refines_air_between_spheres` wykazał większą liczbę komórek w szczelinie. |
| 04 | Przekładka. Liczba przekroczeń elementów wzdłuż normalnej.  `test_probe_separates_air_matter_and_outside` potwierdza długości i liczbę przecięć. Spójność markerów kontroluje `test_missing_extra_and_duplicate_physical_air_are_diagnosed_together`. Liczba Tet4 nie daje gwarancji liczby warstw. |
| 05 | Cienka warstwa. Niezależna kontrola przekroju i płaszczyzny lub jawna odmowa metody.  `test_fields_cannot_vanish_in_swept_or_be_clamped_by_global_floor` sprawdza jawną odmowę. Narzędzia przekrojów wymagają Tet4. |
| 06 | Łuk i koniec. Odchyłka od obrysu analitycznego.  `test_capsule_volume_includes_both_caps` i `test_occ_inner_meridians_are_monotone_up_to_both_poles` przeszły. Na zakończeniach R1 wykonano 12 sond. |
| 07 | Karb. Dwie ściany tego samego właściciela.  `test_minimum_chord_excludes_clipped_hits_and_never_promotes_a_miss` oraz Vitest w `localMeshSection.test.ts` przeszły. Minimum dotyczy skończonego zbioru sond. |
| 08 | Krawędź i naroże. Pas i kula o różnych rozmiarach.  `test_spatial_queries_obey_frame_owner_and_missing_hits` sprawdza pomiary stref. Dla łamanej stosuje się odcinki. Brak kwalifikacji osobliwego maksimum pola. |
| 09 | Airbox. Zmiana lokalna i pomiar w dalekim powietrzu.  `test_curvature_control_refines_air_next_to_spheres` oraz `test_owner_transition_uses_body_background_even_with_coarser_air` przeszły. Wpływ rozmiaru domeny na fizykę bada się osobno. |
| 10 | Wir lub ściana. Statyczna reguła na podstawie pola, bez transferu podczas ewolucji.  `test_angle_proposal_uses_one_part_and_refuses_unmatched_undefined_or_uniform_fields` potwierdza statyczną sugestię. |
| 11 | Para materiałów. Powierzchnia wspólna i wykluczenia.  `test_material_pairs_install_only_actual_shared_surfaces_for_the_physical_pair` i `test_material_pair_expansion_is_explicit_atomic_and_excludes_only_selected_grains` przeszły. |
| 12 | Periodyczność. Sprawdzenie obu stron albo udokumentowana odmowa.  `test_explicit_periodic_corner_repeats_zone_and_transition_as_distinct_hits` oraz `test_automatic_scene_keeps_explicit_mesh_pairs_and_rejects_physical_pbc` przeszły. |
| 13 | STL. Jednostki, zamknięcie, skala, diagnostyka i ręczna strefa.  `test_imported_preflight_and_manual_zone_reach_shared_build_report` potwierdza połączenie importu z ręcznym polem. R0 ma osobną lukę w danych. |
| 14 | Defekty. Grupa sąsiednich tetów, lokalizacja i ponowne pomiary.  `test_quality_uses_signed_volume_and_face_connected_groups` potwierdza klasyfikację. P0–1 obejmuje rzeczywiste ponowne zagęszczenie. |
| 15 | Seria wciśnięć. Stałe identyfikatory oraz utrata zgodności przy zmianie typu styku.  `test_penetration_series_keeps_initial_binding_and_blocks_topology_changes` oraz przypadki F ze zmianą stanu przeszły. Porównanie różnych dodatnich wciśnięć pozostaje osobną próbą. |

## Próby i kryteria zadeklarowane przed pomiarem

Parametry kuponu w nm wynoszą 300 × 60 × 20, rozstaw 90, wciśnięcie 2. Kontrola środka dotyczy części wspólnej operandów w płaszczyźnie połowy odległości osi. Dla 2 nm oczekujemy 684 nm². Przekrój sumy nie jest tym polem.
Przyjmujemy robocze progi dla tego testu regresji. Błąd arytmetyczny pola analitycznego do 10⁻⁹ względnie, odchyłka obrysu siatki do jednego lokalnego h, zero odwróconych tetów i zerowa liczba niezamierzonych przegród. Dla B spadek mediany długości krawędzi w rdzeniu o co najmniej 20% względem A i zmiana mediany poza zasięgiem do 15%. Zapewnia to margines wobec żądanego zmniejszenia h o 60% i toleruje zmianę triangulacji. Brak próbek oznacza brak pomiaru. Dla C względna różnica energii wymiany i momentu pomiędzy dwoma najdrobniejszymi poziomami do 2% przy identycznych warunkach i normalizacji momentu do nasycenia. Próg służy wykrywaniu zmian na poziomie kilku procent, bez kwalifikacji dokładności eksperymentalnej. Raportować też wartości surowe. Budżet jednej próby do 10 min i 4 GiB lub niższy limit grupy, aby równoległa praca pozostała możliwa. Przekroczenie budżetu oznaczyć osobno.

| Próba | Oczekiwany dowód lub luka |
| --- | --- |
| A | Tło 5 nm. Dziewięć lokalnych pomiarów, jakość, DOF, czas i pamięć.  Pomiar wykonany. Dziewięć okien, 20 478 węzłów. |
| B | Jeden środek 2 nm. Porównanie z pozostałymi ośmioma.  Kryterium lokalności spełnione, stosunek median 0,3970. |
| C | Ten sam zasięg, 1 i 0,5 nm. Obrys, jakość i zbieżność fizyczna.  C1 zmierzony. C0.5 przy promieniu 20 nm dwukrotnie przekroczył budżet pamięci. Przy promieniu 10 nm zmierzono wszystkie trzy siatki serii Compact. Próba wymiany w chwili początkowej spełniła tolerancje Compact na FEM CPU i GPU. Zbieżność statyki i RF na powłoce Ni pozostaje otwarta. |
| D | 9 i 8 aktywnych węzłów. Ponadto 16 × 16 i więcej niż 32 grupy.  D9 i D8 zmierzone. Pokrycie 32 896 par przy 257 grupach sprawdzone w teście konstrukcji pola. Zmierzono 256/256 i 289/289 węzłów. Osobna próba Gmsh dla 33 grup wykazała 528 par i 12 zapytań odległości. |
| E | Globalne 2 nm. Koszt i wynik w porównaniu z B.  Zmierzono siatkę, 185 339 węzłów. Po poprawie odczytu raportu wszystkie cztery obserwable spełniły kryteria na CPU i GPU. Zmiana energii 1,055%, B ma o 88,51% mniej węzłów od E. |
| F | Wciśnięcia 0,5 / 1 / 4 nm, styczność i szczelina. Powtórzyć A–C.  Odmowa zmiany stanu i próba 2 nm szczeliny potwierdzone. Zmierzono 10 z 12 dodatnich przypadków. Test lokalności B/A przeszedł dla każdego wciśnięcia. Przy 0,5 i 1 nm poziom C0.5 dwukrotnie przekroczył budżet pamięci. |
| R0 | Zgodne sumy czterech plików [Zenodo](https://zenodo.org/records/18552513). Potwierdzone osiem podwarstw, jedna powłoka i wspólna wnęka w przekroju. Odczyt trzech przekrojów z obu źródeł wykazał rozpiętość 4110 zamiast 4310 nm. Kryterium 2% niespełnione. Ujęto różnice R2 i ograniczenia R3. |
| R1 | Odsunięcie Ni 30 nm. Ciągłość, naroże i grubość po normalnej na odcinku prostym.  Pomiar potwierdzony. 18 sond, zakres 29,56–30,40 nm. |
| R2 | Osiem podwarstw. Tło, węzły, końce oraz oba zakresy. Oddzielić rekonstrukcję od źródła.  Pierwsza próba obu stref przekroczyła 600 s. Po grupowaniu zmierzono wszystkie pięć wariantów. Tło i same węzły nie spełniły tolerancji położenia końców. Pozostałe trzy warianty przeszły. Dla obu stref potwierdzono 111/111 trafień. |
| R3 | Statyka 0,2 / 0,8 T i kąty 0° / 45°, porównanie trybu 14,26 GHz tylko dla zgodnego modelu.  Obie próby R1 przekroczyły 600 s. Na oddzielnej powłoce 28 prętów zmierzono stan początkowy i 22 zaakceptowane kroki przy 0,794 T i 45°. PG-BB zatrzymał się na 0,02771 A/m. Po zewnętrznej korekcie i ponownym obliczeniu pola potwierdzono 0,000511 A/m przy progu 0,003 A/m. API odrzuciło krok 0. Pierwsze zapisane pole RF z 14,26 GHz ma resztę pełnego równania LLG równą 1,823. Widmo niepotwierdzone. Próby R2 zatrzymuje blokada kontrolera. |
