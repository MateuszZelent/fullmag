# ADR 0097. Pochodzenie, diagnostyka i ponowne użycie pakietu DEV

Propozycja z 30 grudnia 2026 r. Dotyczy wyłącznie DEV. Decyzje release,
kwalifikacji fizyki i CI zachowują własne kryteria. Propozycja uzupełnia
[ADR 0076](0076-single-private-volume-per-dev-group.md). Żadna dotychczasowa
reguła dopuszczenia reuse nie zostaje zastąpiona na etapie pomiarów.

## Kontekst

Dane diagnostyczne ELF i powielane biblioteki mają duży udział w rozmiarze
pakietu. Identyczność nazwy pliku, commita lub ścieżki źródeł nie wystarcza
do wspólnego uruchomienia. Użytkownik musi móc ustalić, który kod zbudował
binaria i który checkout wybrał je do wykonania.

## Decyzja

- Wspólny klucz v1 i dotychczasowe walidatory pozostają rozstrzygające.
  Trafienie wymaga potwierdzenia architektury CUDA, toolchaina, kompilatora,
  składu pakietu, praw dostępu i pełnego SHA każdego artefaktu. Zmianę
  liczby dowiązań pliku zapieczętowanego można ponownie sprawdzić tylko na
  tym samym deskryptorze. Zmiana inode, danych lub praw kończy walidację.
- `backend_dev_inputs.py` zapisuje w prywatnym control porównanie
  `dev-inputs-shadow-v2.json`. Rozdziela `build_origin`, `dev_inputs_v2` i
  `launch_binding`. Zachowuje osobne skróty surowych bajtów i kanonicznego
  JSON. Oryginału producenta nie odtwarzamy z danych konsumenta.
  `authorizes_reuse=false` jest stałą. Przy braku dowodów pozostaje chybienie.
- Pomiar `candidate-zlib-v1` działa na prywatnej kopii pod blokadą grupy.
  Mierzy czas, zapis, bajty i spójność plików. Porównuje skróty wszystkich
  rozpakowanych sekcji DWARF zmienianych programów i rozszerzenia Python.
  Nie zastępuje testu odczytu symboli ani stosów błędów. Profil linkera
  `link-zlib-v1` wymaga własnej kwalifikacji. Raport próby nie odblokowuje
  publikacji. Domyślna publikacja pozostaje `baseline-v1`.
- Deduplikacja znanych aliasów SONAME wymaga oddzielnej kwalifikacji
  ładowania, ABI, narzędzi diagnostycznych, wznowienia i konsumentów.
  Nie wolno zmieniać uprawnień wspólnego inode. Przed pierwszym zastąpieniem
  pliku musi powstać trwały zapis oryginalnego spisu.

## Ograniczony wyjątek dla lokalnego indeksu DEV

W profilu `linux-native-v1` grupa może jawnie włączyć
`FULLMAG_DEV_GIT_INDEX_REUSE=1`. Zmiana trybu wymaga odpowiadającej jej
konfiguracji usługi. Domyślna wartość dla nowej grupy to `0`.
Wyjątek dotyczy tylko lokalnego producenta `direct-compose-build` z
zachowanym `dev_git_index_origin`. Gdy rygor v1 odrzuci zmianę indeksu,
druga kontrola dopuszcza wyłącznie rozpoznane przejście po pełnym dodaniu
pliku do indeksu Git w ramach tego samego commita. Usunięcia, częściowe
dodanie, zmiana treści, niepełny dowód lub obcy producent nie wystarczą.

Przy zajętej blokadzie dwa odczyty źródeł muszą potwierdzić tę samą
zmianę. Porównujemy także pełną wcześniejszą kapsułę, wejścia budowania,
obrazy, cel CUDA i pochodzenie uruchomienia. Pamięć skrótów plików
sprawdza urządzenie, inode, tryb, rozmiar, mtime i ctime z dokładnością
dostępną na montowaniu. Zapis v1 bez tych danych jest pomijany.
Brak lokalnego dowodu kieruje do zwykłej walidacji. Zmiana dowodu
w trakcie potwierdzania zatrzymuje start.

Przed wykonaniem powstaje `dev-git-index-launch-v1.json`. Sonda już
działającej usługi zapisuje odrębny `dev-git-index-comparison-v1.json`.
Oba wpisy wiążą oryginalnego producenta i nowy stan checkoutu. Skróty
oraz wersja binariów pozostają przypisane producentowi. Zapis porównawczy
`dev-inputs-shadow-v2.json` nadal nie daje prawa do startu. Wyjątek nie
obejmuje odzyskiwania, wznowień, aktywacji przypiętych źródeł, profili
natywnej kwalifikacji ani ponownego użycia pomiędzy grupami.

## Konsekwencje i wycofanie

Część pełnych kompilacji pozostaje celowa. Przejście na nowy klucz
wymaga zgodności czytników, porównania z decyzjami v1, braku błędnych
trafień i pomiaru czasu. W razie rozbieżności zachowujemy rygory v1 oraz
raport porównania. Otwartą transakcję aliasów może wznowić wyłącznie
rozumiejący ją obraz. Nie przepisujemy historycznych pakietów w miejscu.

## Dowody

Testy `test_backend_dev_inputs`, `test_backend_package_metrics`,
`test_backend_package_trial`, `test_backend_package_aliases`,
`test_backend_shared_recovery` i `fem_library_tests` obejmują kontrakt.
Dowody z działania solverów i pełną diagnostykę opisuje
[plan weryfikacji](../architecture/fullmag-masterplan-storage-p0-p4.md).
