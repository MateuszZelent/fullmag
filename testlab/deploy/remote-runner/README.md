# FullMagValid — zdalny runner na stacji roboczej zespołu

Ten zestaw pozwala podłączyć dowolną stację roboczą z sieci uczelnianej (`<CAMPUS_CIDR>`) do centralnego Hubu **FullMagValid** (`https://valid.fullmag.mzelent.pl:8443`) bez uruchamiania lokalnego portalu i bez dostępu sieciowego do bazy SQLite.

## Podłączenie nowej stacji w 3 krokach

1. Otwórz `https://valid.fullmag.mzelent.pl:8443` i zaloguj się przez GitHub.
2. Kliknij ikonę klucza (**Stacje robocze i tokeny API**) w górnym pasku, utwórz token `fmv_...` dla tej stacji (np. `Runner solvera (Docker)`) i skopiuj wygenerowaną konfigurację `.env`.
3. Zapisz plik `testlab/deploy/remote-runner/.env` (na bazie `.env.example`) i uruchom wybranego runnera:

```bash
# Tylko runner solverów (CPU / GPU):
docker compose --env-file testlab/deploy/remote-runner/.env -f testlab/deploy/remote-runner/compose.yaml --profile solver up -d --build

# Tylko runner UI (Playwright):
docker compose --env-file testlab/deploy/remote-runner/.env -f testlab/deploy/remote-runner/compose.yaml --profile ui up -d --build

# Oba runnery jednocześnie:
docker compose --env-file testlab/deploy/remote-runner/.env -f testlab/deploy/remote-runner/compose.yaml --profile all up -d --build

# Oba runnery + GPU NVIDIA i lokalny MuMax3 Oracle (bez /var/run/docker.sock):
docker compose --env-file testlab/deploy/remote-runner/.env \
  -f testlab/deploy/remote-runner/compose.yaml \
  -f testlab/deploy/remote-runner/compose.mumax3-gpu.yaml \
  --profile all up -d --build
```

### Obraz workera z przypiętej rewizji

W zarejestrowanym checkoutcie Fullmaga przygotuj obraz z czystego commita
w grupie Compose tego checkoutu. Z katalogu głównego repozytorium wykonaj

```bash
python3 -B scripts/ci/build_testlab_solver.py --source-root "$PWD" --revision "$(git rev-parse HEAD)"
```

Wynik `passed` zawiera identyfikator obrazu, tag kandydata, SHA commita
i skrót wejść. Ta operacja nie uruchamia workera. Przed podmianą porównaj
identyfikator i etykiety z wynikiem kontroli, zachowaj poprzedni obraz
i sprawdź kolejkę. Przy pustej kolejce wdróż zweryfikowany obraz pod
dotychczasowym tagiem usługi przez `up -d --no-build --pull never --no-deps runner-solver`
z jej dotychczasowymi plikami Compose, konfiguracją stacji i nakładką GPU.
Po wdrożeniu sprawdź identyfikator uruchomionego obrazu i zgłoszenie stacji
w Hubie. Provisioner z uruchomionego checkoutu pobiera nowy kod po restarcie.

### MuMax3 Oracle na stacji roboczej z GPU

Nakładka `compose.mumax3-gpu.yaml` przekazuje GPU NVIDIA do `runner-solver`, montuje binarkę `mumax3` oraz biblioteki `libcufft`/`libcurand` w trybie **tylko do odczytu** (bez `/var/run/docker.sock`) i zapisuje skompilowane kernele PTX w nazwanym wolumenie `mumax3_kernel_cache`. Worker automatycznie wykrywa `FULLMAGVALID_MUMAX3_BIN` i dopisuje `mumax3` do swoich `capabilities`. Upewnij się, że token workera w Hubie ma włączone środowisko `env-mumax3-oracle`.

### Provisioner checkoutów (`systemd --user`)

Aby utrzymać lokalnego agenta `fullmag-provisioner` z automatycznym restartem po restarcie WSL/Linux, uruchom `testlab/deploy/remote-runner/start-provisioner.mjs` jako usługę `systemd --user` z `Restart=always`. Ustaw również `FMV_NODE_ID` w `testlab/deploy/remote-runner/.env` na nazwę hosta stacji roboczej (np. wynik `hostname`), aby kontenery `runner-solver` i `runner-ui` zgłaszały ten sam `node_id` co hostowy provisioner zamiast losowego ID kontenera Docker.

Gdy żaden backend slotu nie działa, provisioner czyta listę zbudowanych pakietów w krótkim kontenerze pomocniczym `fullmagvalid-inventory-scan-<uuid>`, a przycinanie magazynu wykonuje w `fullmagvalid-store-collect-<uuid>`. Oba mają etykietę `com.fullmag.valid-provisioner.helper`. Po przekroczeniu czasu provisioner usuwa własny kontener, odkłada następny skan (od 2 do 30 minut) i co minutę sprząta swoje kontenery, które nigdy nie wystartowały. Innych kontenerów nie usuwa. Zmiany w kodzie provisionera działają dopiero po restarcie usługi.

## Bezpieczeństwo i odwoływanie dostępu

- Cała komunikacja odbywa się wyłącznie wychodząco (HTTPS TLS 1.3 + `Authorization: Bearer fmv_...`) — stacja robocza nie musi otwierać żadnych portów przychodzących.
- W razie kompromitacji lub wycofania stacji wystarczy kliknąć **Unieważnij** w oknie tokenów Hubu — dostęp wygasa natychmiastowo.
