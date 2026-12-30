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
