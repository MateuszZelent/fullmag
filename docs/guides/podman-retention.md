# Retencja i obserwacja na głównym Podmanie

## Pomiar zajętych bloków

Z głównego checkoutu lub przypiętej kopii skryptów wykonaj
`python3 -B scripts/podman_storage_watch.py start --allocations --store SHA --run NAZWA`.
Użyj odrębnej nazwy serii i identyfikatora fizycznego magazynu z resolvera.
W kolejnych 14 dobach wywołuj `sample` z tymi samymi argumentami.
`status` odczytuje wyniki bez skanowania. Przy kopii poza repozytorium
podaj też `--main-checkout`. Na WSL działanie zegara wymaga działającego
środowiska z dostępnym gniazdem i usługą użytkownika systemd.

Pojedynczy przebieg GNU du w przestrzeni użytkownika rootless Podmana
liczy przydzielone bloki lokalnych wolumenów, także wyłączonych grup.
Nie podąża za dowiązaniami symbolicznymi. Blokada serii i niezmienne
próbki wykluczają powtórzenie udanego pomiaru tego samego dnia.
Stabilność oznacza zgodną listę wolumenów przed i po pomiarze.
Dane działającej aplikacji mogą się zmieniać w trakcie.
Bajty weryfikacji zawierają się w sumie wolumenu. Nie sumuj
ich ponownie i nie interpretuj wyniku jako zgody na usunięcie.

## Zamknięcie grupy i odzyskanie miejsca

Na głównym rootless Podmanie pełne `worktree-close` po scaleniu uruchamia
eksport zachowanego control i ledger po odłączeniu grupy. Izolowane magazyny
pozostają oddzielne. Operacja nie działa w pętli ani podczas obliczeń solvera.
Dla grup już zamkniętych lub po przerwaniu eksportu użyj
`python3 -B scripts/podman_closed_store.py --worktree-id ID --head SHA`.
Podaj pełny identyfikator i commit z ukończonego wpisu rejestru.
Odczytaj pole `podman_archive` także po zakończeniu rejestracji grupy.

Eksport wymaga odłączonego wolumenu, zwolnionych rezerwacji i właściciela,
zgodnych blokad, tożsamości i dowodów zamknięcia. Jeden eksporter na magazyn
pracuje pod blokadą katalogu archiwum. Limit wejścia wynosi 1 GiB, wymagany
zapas po uwzględnieniu rezerwacji przekracza 22 GiB. Błąd zatrzymuje operację.
Przed ponowieniem sprawdź komunikaty procesu i stan grupy. Nie resetuj blokad.
Zamknięcie diagnostyczne z potwierdzonym uzgodnieniem sesji pozwala jedynie
na osobny eksport. Brak automatycznej migracji starszych układów.

Wolumen `fullmag-shared-control-archive-v1-*` przechowuje prywatny katalog
próby, `records.tar.gz` oraz `receipt.json`. Chroń go jak dane źródłowe.
Jest na tym samym dysku i nie chroni przed jego awarią. Eksport obejmuje
pliki grupy oprócz `private/backend/verification/authoring-contracts/target`.
Pomija metadane katalogu nadrzędnego tego targetu. Weryfikacja obejmuje SHA-256,
pełną listę wpisów, porównanie tar ze źródłem i stabilność drzewa.
Do odtworzenia użyj odizolowanego pustego katalogu w przestrzeni użytkownika
Podmana po sprawdzeniu skrótu z rejestru. Nie nadpisuj czynnego ledgeru.

Po aktualnym potwierdzeniu każdego agenta korzystającego z targetu można
dodać `--confirm-qa ID` albo ustawić `FULLMAG_QA_RETIRE_CONFIRM=ID` wyłącznie
dla jednego zamknięcia. Bez tego target pozostaje. Usuwanie dotyczy tylko
rozpoznanego układu Cargo z potwierdzonym producentem i ABI w tej grupie.
Archiwum i wynik `retired` nie uprawniają do usunięcia całego wolumenu.

Wycofanie całego prywatnego wolumenu wymaga osobnej zgody operatora.
Po usunięciu worktree, potwierdzeniu braku użytkowników, sprawdzeniu danych
i provenance na WSL oraz odtworzeniu archiwum można podać odrębnie
`--retire-after-wsl-verification SHA256` z zatwierdzonym skrótem archiwum.
To oświadczenie operatora o kontroli WSL. Skrypt nie bada semantyki wyników.
Ponawia weryfikację, wymaga braku targetu i używa usunięcia bez wymuszenia.
Po przerwaniu sprawdź stan w Podmanie i rejestrze przed dalszymi działaniami.
