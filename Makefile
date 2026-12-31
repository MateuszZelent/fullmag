.PHONY: storage-info storage-inventory storage-prepare up down shell fmt check cargo-check cargo-test web-install web-build-static web-build-static-if-needed py-install py-test repo-check smoke install-cli install-cli-dev install-cli-static show-cli-path control-room control-room-stop fem-gpu-build fem-gpu-shell fem-gpu-check fem-gpu-test fem-gpu-native-test

# Every Make recipe runs through this shell boundary.  The resolver supplies
# per-worktree target/cache/temp roots and the core runner holds the build lock
# for the complete recipe body, including nested Docker commands.
SHELL := bash
.SHELLFLAGS := scripts/make_storage_shell.sh -c
.ONESHELL:

FULLMAG_STORAGE_RESOLVER ?= scripts/fullmag_storage.py
FULLMAG_CARGO_TARGET_DIR ?=
# The direct backend may set this private value to the already-owned package
# candidate. Manual/release Make invocations retain the repo-local default.
FULLMAG_INTERNAL_INSTALL_ROOT ?= .fullmag/local

storage-info:
	@"$${FULLMAG_STORAGE_PYTHON:-python3}" "$(FULLMAG_STORAGE_RESOLVER)" resolve --repo-root "$(CURDIR)" --format json

storage-inventory:
	@"$${FULLMAG_STORAGE_PYTHON:-python3}" "$(FULLMAG_STORAGE_RESOLVER)" inventory --repo-root "$(CURDIR)" --format json

storage-prepare:
	@"$${FULLMAG_STORAGE_PYTHON:-python3}" "$(FULLMAG_STORAGE_RESOLVER)" prepare-links --repo-root "$(CURDIR)" --compat --frontend

up:
	docker compose up -d postgres minio nats dev

down:
	docker compose down

shell:
	docker compose exec dev bash

fmt:
	docker compose exec dev cargo fmt --all

check:
	docker compose exec dev cargo check --workspace

cargo-check:
	docker compose run --rm --no-deps dev cargo check --workspace

cargo-test:
	docker compose run --rm --no-deps dev cargo test --workspace

web-install:
	docker compose run --rm --no-deps dev pnpm install --dir apps/control-room

# Next owns cleanup of its managed output directories. The build recipe must
# leave apps/control-room/.next and apps/control-room/out in place so their
# resolver-created storage links survive retries and subsequent builds.
web-build-static:
	@set -e; \
	WEB_APP_DIR="apps/control-room"; \
	if command -v pnpm >/dev/null 2>&1; then \
		PNPM_CMD="pnpm"; \
	elif command -v corepack >/dev/null 2>&1; then \
		PNPM_CMD="corepack pnpm"; \
	else \
		echo "Neither pnpm nor corepack is available on PATH." >&2; \
		exit 127; \
	fi; \
	if [ ! -f "$$WEB_APP_DIR/node_modules/.bin/next" ] || \
		[ ! -f "$$WEB_APP_DIR/node_modules/next/dist/bin/next" ]; then \
		$$PNPM_CMD install --dir "$$WEB_APP_DIR"; \
	fi; \
	rm -rf .fullmag/local/web.new; \
	if ! FULLMAG_CONTROL_ROOM_STATIC_EXPORT=1 $$PNPM_CMD --dir "$$WEB_APP_DIR" run build:webpack; then \
		echo "Static control room build failed; retrying once after Next cleans its managed cache..."; \
		FULLMAG_CONTROL_ROOM_STATIC_EXPORT=1 $$PNPM_CMD --dir "$$WEB_APP_DIR" run build:webpack; \
	fi; \
	mkdir -p .fullmag/local; \
	cp -a "$$WEB_APP_DIR/out" .fullmag/local/web.new; \
	python3 scripts/stage_control_room_static_runtime.py --source "$$WEB_APP_DIR" --destination .fullmag/local/web.new; \
	touch .fullmag/local/web.new/.build-stamp; \
	rm -rf .fullmag/local/web; \
	mv .fullmag/local/web.new .fullmag/local/web; \
	echo "Installed static control room:"; \
	echo "  $(PWD)/.fullmag/local/web"

web-build-static-if-needed:
	@set -e; \
	WEB_APP_DIR="apps/control-room"; \
	stamp=".fullmag/local/web/.build-stamp"; \
	index=".fullmag/local/web/index.html"; \
	if [ ! -f "$$stamp" ] || [ ! -f "$$index" ]; then \
		$(MAKE) web-build-static; \
	else \
		stale_path="$$(find "$$WEB_APP_DIR" \
			\( -path "$$WEB_APP_DIR/node_modules" -o -path "$$WEB_APP_DIR/.next" -o -path "$$WEB_APP_DIR/out" \) -prune \
			-o -type f -newer "$$stamp" -print -quit)"; \
		if [ -n "$$stale_path" ]; then \
			echo "Static control room is stale; rebuilding..."; \
			$(MAKE) web-build-static; \
		else \
			python3 scripts/stage_control_room_static_runtime.py --source "$$WEB_APP_DIR" --destination .fullmag/local/web; \
			echo "Reusing static control room:"; \
			echo "  $(PWD)/.fullmag/local/web"; \
		fi; \
	fi

py-install:
	docker compose run --rm --no-deps dev bash -lc "python3 -m venv .venv && . .venv/bin/activate && pip install -e 'packages/fullmag-py[meshing]'"

py-test:
	docker compose run --rm --no-deps dev bash -lc "python3 -m venv .venv && . .venv/bin/activate && pip install pytest pytest-mock -e 'packages/fullmag-py[meshing]' && python -m unittest discover -s packages/fullmag-py/tests -v"

repo-check:
	docker compose run --rm --no-deps dev python3 scripts/check_repo_consistency.py

smoke:
	docker compose run --rm --no-deps dev bash -lc "python3 -m venv .venv && . .venv/bin/activate && pip install -e 'packages/fullmag-py[meshing]' && /usr/local/cargo/bin/cargo build -p fullmag-cli --bin fullmag && python scripts/run_python_ir_smoke.py --cli target/debug/fullmag"

install-cli: INSTALL_STATIC_WEB=0
install-cli-dev: INSTALL_STATIC_WEB=0
install-cli-static: INSTALL_STATIC_WEB=1
install-cli: FULLMAG_BUILD_INCREMENTAL=0
install-cli-dev: FULLMAG_BUILD_INCREMENTAL=1
install-cli-static: FULLMAG_BUILD_INCREMENTAL=0

install-cli install-cli-dev install-cli-static:
	@set -e; \
	case "$${FULLMAG_INTERNAL_PACKAGE_PROFILE:-baseline-v1}" in \
		baseline-v1) ;; \
		link-zlib-v1) \
			if [ "$@" != "install-cli-dev" ] || [ "$${FULLMAG_DIRECT_COMPOSE:-0}" != "1" ] || [ "$${FULLMAG_BACKEND_CARGO_PROFILE:-}" != "backend-dev" ] || [ "$$(command -v patchelf)" != "/usr/bin/patchelf" ]; then \
				echo "Compressed diagnostics require the qualified direct backend-dev toolchain" >&2; exit 2; \
			fi ;; \
		*) echo "Unknown internal package profile" >&2; exit 2 ;; \
	esac
	@set -e; \
	native_contracts="$${FULLMAG_INTERNAL_NATIVE_CONTRACTS:-}"; \
	case "$$native_contracts" in \
		"") ;; \
		fem-demag-poisson|fem-cuda-activity-trace|fem-cuda-pgbb-reuse|fem-cuda-rk-guard|fem-cpu-pgbb-reuse|fem-cuda-object-average|fem-cpu-threads|fem-cuda-bb-exchange-mass|fem-cuda-mapped-exchange|fem-k0-modal-gpu-adapter-scale|fem-cuda-oersted-vector-potential|fem-cpu-nonlinear|fem-gpu-nonlinear|llg-cpu-cuda|fem-cudss-poisson-budget|fdm-distributed-demag-fft|cpu-mpi) \
			if [ "$@" != "install-cli-dev" ] || [ "$${FULLMAG_DIRECT_COMPOSE:-0}" != "1" ] || [ "$${FULLMAG_BACKEND_CARGO_PROFILE:-}" != "backend-dev" ]; then \
				echo "FULLMAG_INTERNAL_NATIVE_CONTRACTS requires direct Compose install-cli-dev backend-dev" >&2; exit 2; \
			fi ;; \
		*) echo "Unsupported FULLMAG_INTERNAL_NATIVE_CONTRACTS selector: $$native_contracts" >&2; exit 2 ;; \
	esac
	@set -e
	if [ "$${FULLMAG_DIRECT_COMPOSE:-0}" != "1" ]; then \
		python3 scripts/refresh_managed_source_mtimes.py; \
	else \
		echo "Direct Compose source reconciliation owns source freshness; skipping managed mtime refresh."; \
	fi
	mkdir -p "$(FULLMAG_INTERNAL_INSTALL_ROOT)"
	@set -e; \
	cmake_bin=""; \
	if [ -n "$${FULLMAG_CMAKE:-}" ] && [ -x "$${FULLMAG_CMAKE:-}" ]; then \
		cmake_bin="$${FULLMAG_CMAKE}"; \
	elif [ -x "$$HOME/.local/bin/cmake" ]; then \
		cmake_bin="$$HOME/.local/bin/cmake"; \
	elif command -v cmake >/dev/null 2>&1; then \
		cmake_bin="$$(command -v cmake)"; \
	fi; \
	nvcc_bin=""; \
	if [ -x "/usr/local/cuda/bin/nvcc" ]; then \
		nvcc_bin="/usr/local/cuda/bin/nvcc"; \
	elif command -v nvcc >/dev/null 2>&1; then \
		nvcc_bin="$$(command -v nvcc)"; \
	fi; \
	build_log="$(FULLMAG_INTERNAL_INSTALL_ROOT)/install-cli-build.log"; \
	managed_log="$(FULLMAG_INTERNAL_INSTALL_ROOT)/install-cli-managed-fem-gpu.log"; \
	managed_runtime_bin=".fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu-bin"; \
	managed_export_timeout="$${FULLMAG_MANAGED_FEM_GPU_EXPORT_TIMEOUT_SEC:-1800}"; \
	cpu_only="$${FULLMAG_BUILD_CPU_ONLY:-0}"; \
	build_incremental="$(FULLMAG_BUILD_INCREMENTAL)"; \
	cargo_target_dir="$${FULLMAG_CARGO_TARGET_DIR:?storage resolver did not provide FULLMAG_CARGO_TARGET_DIR}"; \
	backend_cargo_profile="$${FULLMAG_BACKEND_CARGO_PROFILE:-release}"; \
	case "$$backend_cargo_profile" in \
		release) cargo_profile_args="--release"; cargo_profile_dir="release" ;; \
		backend-dev) cargo_profile_args="--profile backend-dev"; cargo_profile_dir="backend-dev" ;; \
		*) echo "FULLMAG_BACKEND_CARGO_PROFILE must be release or backend-dev" >&2; exit 2 ;; \
	esac; \
	cargo_target_profile_dir="$$cargo_target_dir/$$cargo_profile_dir"; \
	mkdir -p "$$cargo_target_dir"; \
	if [ ! -w "$$cargo_target_dir" ]; then echo "Fullmag Cargo target directory is not writable: $$cargo_target_dir" >&2; exit 2; fi; \
	cargo_target_fstype="$$(findmnt -no FSTYPE -T "$$cargo_target_dir" 2>/dev/null || true)"; \
	if [ "$$cargo_target_fstype" = "cifs" ]; then echo "Refusing direct CIFS Fullmag Cargo target directory: $$cargo_target_dir" >&2; exit 2; fi; \
	if [ -z "$${FULLMAG_SOURCE_GIT_COMMIT:-}" ] || [ -z "$${FULLMAG_SOURCE_WORKTREE_STATE:-}" ] || [ -z "$${FULLMAG_SOURCE_SNAPSHOT_SHA256:-}" ]; then \
		source_identity_file="$(FULLMAG_INTERNAL_INSTALL_ROOT)/source-identity.json"; mkdir -p "$$(dirname "$$source_identity_file")"; \
		python3 scripts/capture_source_snapshot_identity.py --repo-root . --ignore-non-runtime-dirty --output "$$source_identity_file"; \
		export FULLMAG_SOURCE_GIT_COMMIT="$$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["head_commit_full"])' "$$source_identity_file")"; \
		export FULLMAG_SOURCE_WORKTREE_STATE="$$(python3 -c 'import json,sys; print("dirty" if json.load(open(sys.argv[1], encoding="utf-8"))["source_snapshot_dirty"] else "clean")' "$$source_identity_file")"; \
		export FULLMAG_SOURCE_SNAPSHOT_SHA256="$$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["source_snapshot_sha256"])' "$$source_identity_file")"; \
	fi; \
	unset FULLMAG_LLG_RK45_CONFIGURATION_SHA256; \
	if [ "$${FULLMAG_DIRECT_COMPOSE:-0}" = "1" ] && [ "$$backend_cargo_profile" = "backend-dev" ] && [ "$${FULLMAG_FORCE_LOCAL_FEM_GPU:-0}" = "1" ]; then \
		rk45_configuration="$$(python3 -B scripts/hash_llg_rk45_runtime_sources.py --build-configuration-only)" || rk45_configuration=""; \
		export FULLMAG_LLG_RK45_CONFIGURATION_SHA256="$$rk45_configuration"; \
	fi; \
	if [ "$${FULLMAG_INTERNAL_NATIVE_CONTRACTS:-}" = "cpu-mpi" ]; then \
		cpu_probe_root="$${FULLMAG_FEM_NATIVE_BUILD_ROOT:?}/cpu-mpi"; \
		case "$$cpu_probe_root" in /*) ;; *) echo "FEM native root must be absolute" >&2; exit 2 ;; esac; \
		echo "Checking CPU MPI and parallel MFEM before building the full DEV package..."; \
		"$$cmake_bin" -S native/mpi -B "$$cpu_probe_root" -DCMAKE_BUILD_TYPE=Release -UMFEM_DIR \
			"-DFULLMAG_FEM_ROOT:PATH=$$PWD/backends/fem" "-DFULLMAG_FDM_ROOT:PATH=$$PWD/backends/fdm" \
			"-DFULLMAG_FEM_SOURCE_SNAPSHOT_SHA256:STRING=$${FULLMAG_SOURCE_SNAPSHOT_SHA256:?}"; \
		"$$cmake_bin" --build "$$cpu_probe_root" --target cpu_mpi_runtime_contract fem_mpi_exchange_contract fdm_mpi_exchange_contract fullmag_cpu_mpi_solve \
			--parallel "$${CARGO_BUILD_JOBS:?}"; \
		FULLMAG_CMAKE="$$cmake_bin" python3 -B scripts/run_cpu_mpi_dev_contract.py --early; \
	fi; \
	cargo_cli_api_build() { \
		cargo_feature_set="$$1"; \
		shift; \
		if [ -n "$$cargo_feature_set" ]; then \
			env "$$@" CARGO_TARGET_DIR="$$cargo_target_dir" CARGO_INCREMENTAL="$$build_incremental" cargo +nightly build --locked -p fullmag-cli -p fullmag-api -p fullmag-py-core $$cargo_profile_args --no-default-features --features "$$cargo_feature_set"; \
		else \
			env "$$@" CARGO_TARGET_DIR="$$cargo_target_dir" CARGO_INCREMENTAL="$$build_incremental" cargo +nightly build --locked -p fullmag-cli -p fullmag-api -p fullmag-py-core $$cargo_profile_args --no-default-features; \
		fi; \
	}; \
	build_mode="cpu"; \
	if [ "$$cpu_only" = "1" ]; then \
		echo "FULLMAG_BUILD_CPU_ONLY=1 forces CPU-only launcher build; skipping CUDA and managed FEM GPU export."; \
		echo "Installing Rust launcher without CUDA support..."; \
		cargo_cli_api_build ""; \
	elif [ "$${FULLMAG_FORCE_LOCAL_FEM_CPU:-0}" = "1" ]; then \
		echo "FULLMAG_FORCE_LOCAL_FEM_CPU=1 selects the container-local MFEM FEM CPU launcher."; \
		cargo_cli_api_build "fullmag-cli/fem-gpu fullmag-api/fem-gpu" \
			FULLMAG_USE_MFEM_STACK=ON FULLMAG_FEM_ENABLE_CUDA=OFF \
			FULLMAG_FEM_WITH_SLEPC="$${FULLMAG_FEM_WITH_SLEPC:-OFF}" \
			FULLMAG_FEM_REQUIRE_GPU=0 FULLMAG_FEM_REQUIRE_CEED=0; \
		build_mode="fem-cpu"; \
	elif [ -n "$$nvcc_bin" ] && [ -n "$$cmake_bin" ]; then \
		echo "Installing Rust launcher with CUDA support..."; \
		if [ "$${FULLMAG_FORCE_LOCAL_FEM_GPU:-0}" = "1" ]; then \
			echo "FULLMAG_FORCE_LOCAL_FEM_GPU=1 selects the container-local MFEM/CUDA FEM GPU launcher; managed host export is disabled."; \
			echo "[backend] Building CLI, API, workers, and Python core with one solver feature set..."; \
			cargo_cli_api_build "fullmag-cli/cuda fullmag-cli/fem-gpu fullmag-cli/stage-autosave-hdf5 fullmag-api/cuda fullmag-api/fem-gpu fullmag-api/stage-autosave-hdf5" \
				FULLMAG_USE_MFEM_STACK=ON FULLMAG_FEM_REQUIRE_GPU=1 FULLMAG_FEM_REQUIRE_CEED=1 \
				FULLMAG_CMAKE="$$cmake_bin" CUDACXX="$$nvcc_bin"; \
			build_mode="cuda-fem-gpu"; \
		elif [ "$${FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT:-0}" = "1" ]; then \
			echo "FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 disables managed FEM GPU export; building a CUDA-only launcher without the 'fem-gpu' feature."; \
			cargo_cli_api_build "fullmag-cli/cuda fullmag-api/cuda" \
				FULLMAG_CMAKE="$$cmake_bin" CUDACXX="$$nvcc_bin"; \
			build_mode="cuda"; \
		elif cargo_cli_api_build "fullmag-cli/cuda fullmag-cli/fem-gpu fullmag-api/cuda fullmag-api/fem-gpu" \
			FULLMAG_USE_MFEM_STACK=ON FULLMAG_CMAKE="$$cmake_bin" CUDACXX="$$nvcc_bin" >"$$build_log" 2>&1; then \
			echo "Host FEM GPU backend available; installing launcher with CUDA + FEM GPU support..."; \
			build_mode="cuda-fem-gpu"; \
		else \
			echo "Host FEM GPU backend not available; falling back to CUDA-only launcher."; \
			echo "Probe log: $(abspath $(FULLMAG_INTERNAL_INSTALL_ROOT)/install-cli-build.log)"; \
			CARGO_TARGET_DIR="$$cargo_target_dir" CARGO_INCREMENTAL=0 cargo +nightly clean -p fullmag-fem-sys >/dev/null 2>&1 || true; \
				cargo_cli_api_build "fullmag-cli/cuda fullmag-api/cuda" \
					FULLMAG_CMAKE="$$cmake_bin" CUDACXX="$$nvcc_bin"; \
				build_mode="cuda"; \
				managed_runtime_ready="0"; \
				if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1 && nvidia-smi -L >/dev/null 2>&1; then \
				managed_runtime_stale=""; \
				if [ -x "$$managed_runtime_bin" ]; then \
					managed_runtime_stale="$$(find backends/fem crates/fullmag-fem-sys crates/fullmag-runner crates/fullmag-cli scripts compose.yaml Cargo.lock -type f -newer "$$managed_runtime_bin" 2>/dev/null | head -n 1)"; \
					fi; \
					if [ ! -x "$$managed_runtime_bin" ] || [ "./scripts/export_fem_gpu_runtime.sh" -nt "$$managed_runtime_bin" ] || [ -n "$$managed_runtime_stale" ]; then \
						echo "Exporting managed FEM GPU host runtime bundle..."; \
						if command -v timeout >/dev/null 2>&1; then \
							if timeout "$$managed_export_timeout" ./scripts/export_fem_gpu_runtime.sh >"$$managed_log" 2>&1; then \
								echo "Managed FEM GPU host runtime exported successfully."; \
								managed_runtime_ready="1"; \
							else \
								echo "Managed FEM GPU host runtime export failed; staying on local CUDA-only launcher."; \
								echo "If this was a timeout/hang, set FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 or FULLMAG_BUILD_CPU_ONLY=1."; \
								echo "Managed runtime log: $(abspath $(FULLMAG_INTERNAL_INSTALL_ROOT)/install-cli-managed-fem-gpu.log)"; \
							fi; \
						else \
							if ./scripts/export_fem_gpu_runtime.sh >"$$managed_log" 2>&1; then \
								echo "Managed FEM GPU host runtime exported successfully."; \
								managed_runtime_ready="1"; \
							else \
								echo "Managed FEM GPU host runtime export failed; staying on local CUDA-only launcher."; \
								echo "If this was a timeout/hang, set FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 or FULLMAG_BUILD_CPU_ONLY=1."; \
								echo "Managed runtime log: $(abspath $(FULLMAG_INTERNAL_INSTALL_ROOT)/install-cli-managed-fem-gpu.log)"; \
							fi; \
						fi; \
					else \
						echo "Reusing managed FEM GPU host runtime bundle."; \
						managed_runtime_ready="1"; \
					fi; \
				fi; \
				if [ "$$managed_runtime_ready" = "1" ] && [ -x "$$managed_runtime_bin" ]; then \
					build_mode="cuda+managed-fem-gpu-host"; \
				fi; \
		fi; \
	else \
		echo "Installing Rust launcher without CUDA support..."; \
		cargo_cli_api_build ""; \
		if [ -x "$$managed_runtime_bin" ]; then \
			build_mode="managed-fem-gpu-host"; \
		fi; \
	fi; \
	if [ -n "$${FULLMAG_INTERNAL_NATIVE_CONTRACTS:-}" ]; then \
		if [ -z "$$cmake_bin" ]; then echo "CMake is required for the selected native contract build" >&2; exit 2; fi; \
		fem_native_root="$${FULLMAG_FEM_NATIVE_BUILD_ROOT:-}"; \
		contract_helper="$${FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER:-}"; \
		contract_preparation_root="$${FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT:-}"; \
		contract_native_root="$$fem_native_root"; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fdm-distributed-demag-fft" ]; then contract_native_root="$${FULLMAG_FDM_NATIVE_BUILD_ROOT:-}"; fi; \
		case "$$contract_native_root" in \
			/*) ;; \
			*) echo "The selected native build root must be absolute for native contracts" >&2; exit 2 ;; \
		esac; \
		case "$$contract_helper" in \
			/*) ;; \
			*) echo "FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER must be absolute" >&2; exit 2 ;; \
		esac; \
		case "$$contract_preparation_root" in \
			/*) ;; \
			*) echo "FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT must be absolute" >&2; exit 2 ;; \
		esac; \
		if [ ! -d "$$contract_native_root" ]; then echo "Native build root is not a directory: $$contract_native_root" >&2; exit 2; fi; \
		if [ ! -f "$$contract_helper" ]; then echo "Native contract helper is not a regular file: $$contract_helper" >&2; exit 2; fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" != "fdm-distributed-demag-fft" ] && [ "$$build_mode" != "cuda-fem-gpu" ] && [ "$$build_mode" != "fem-cpu" ]; then \
			echo "The selected FEM native contract requires a local FEM build; got $$build_mode" >&2; exit 2; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fdm-distributed-demag-fft" ] && [ "$$build_mode" != "cuda-fem-gpu" ] && [ "$$build_mode" != "cuda" ]; then \
			echo "Distributed FDM demag qualification requires a CUDA build" >&2; exit 2; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fem-cuda-mapped-exchange" ] && [ "$$build_mode" != "cuda-fem-gpu" ]; then \
			echo "Mapped exchange qualification requires the CUDA FEM build" >&2; exit 2; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fem-cudss-poisson-budget" ] && [ "$$build_mode" != "cuda-fem-gpu" ]; then \
			echo "The cuDSS Poisson contract requires the CUDA FEM build" >&2; exit 2; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fem-cudss-poisson-budget" ]; then \
			echo "Testing FEM GPU Poisson precision, session reuse and provenance..."; \
			CARGO_TARGET_DIR="$$cargo_target_dir" CARGO_INCREMENTAL="$$build_incremental" \
				FULLMAG_CMAKE="$$cmake_bin" CUDACXX="$$nvcc_bin" FULLMAG_USE_MFEM_STACK=ON \
				LD_LIBRARY_PATH="$$fem_native_root/backends/fem:$${FULLMAG_FDM_NATIVE_BUILD_ROOT:-}/backends/fdm:$${LD_LIBRARY_PATH:-}" \
				cargo +nightly test --locked $$cargo_profile_args --no-default-features \
				-p fullmag-ir -p fullmag-plan -p fullmag-runner --lib \
				--features "fullmag-runner/cuda fullmag-runner/fem-gpu" --no-fail-fast -- \
				fem_linear_solver_policy_tests cudss_fp32 persistent_session_distinguishes_demag_factor \
				mixed_poisson_rejects_cpu gpu_demag_linear_solver_maps_native_values \
				gpu_operator_bits_and_linear_solver_values gpu_demag_runtime_metadata_reports_the_resolved_linear_solver; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fem-gpu-nonlinear" ] && [ "$$build_mode" != "cuda-fem-gpu" ]; then \
			echo "Nonlinear FEM GPU qualification requires the CUDA FEM build" >&2; exit 2; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fem-cpu-nonlinear" ] || [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "fem-gpu-nonlinear" ]; then \
			echo "Testing the nonlinear FEM Rust contracts in the selected backend profile..."; \
			if [ "$$build_mode" = "cuda-fem-gpu" ]; then \
				contract_features="fullmag-runner/cuda fullmag-runner/fem-gpu fullmag-cli/cuda fullmag-cli/fem-gpu"; \
			else \
				contract_features="fullmag-runner/fem-gpu fullmag-cli/fem-gpu"; \
			fi; \
			CARGO_TARGET_DIR="$$cargo_target_dir" CARGO_INCREMENTAL="$$build_incremental" \
				FULLMAG_CMAKE="$$cmake_bin" CUDACXX="$$nvcc_bin" FULLMAG_USE_MFEM_STACK=ON \
				LD_LIBRARY_PATH="$$fem_native_root/backends/fem:$${FULLMAG_FDM_NATIVE_BUILD_ROOT:-}/backends/fdm:$${LD_LIBRARY_PATH:-}" \
				cargo +nightly test --locked $$cargo_profile_args --no-default-features \
				-p fullmag-ir -p fullmag-application -p fullmag-plan -p fullmag-fem-sys -p fullmag-runner -p fullmag-cli \
				--features "$$contract_features" --lib --bin fullmag --test conservative_nonlinear_dispersion --no-fail-fast -- \
				conservative_harmonic_balance nonlinear_orbit nonlinear_gpu nonlinear_dispersion nonlinear_waveguide \
				dispersive_nep driven_frc floquet_orbit_source floquet_stability waveguide_orbit \
				autonomous_orbit auto_oscillator spin_torque_target_tests \
				orbit_payload spectral_stability floquet_q0 floquet_hill spectral_studies \
				periodic_driven_2b spectral_explicit_snapshots spectral_pipeline autosave_zarr::tests; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "llg-cpu-cuda" ]; then \
			if [ "$$build_mode" != "cuda-fem-gpu" ]; then echo "LLG requires both CPU and CUDA" >&2; exit 2; fi; \
			echo "Testing explicit LLG CPU and CUDA paths before publication..."; llg_status=0; \
			rk45_binding_required=0; \
			if [ "$${FULLMAG_SOURCE_WORKTREE_STATE:-}" = "clean" ]; then \
				rk45_binding_required="$$(python3 -B scripts/resolve_llg_rk45_build_binding.py --repo-root . --expected)" || exit 1; \
			fi; \
			export FULLMAG_LLG_RK45_BINDING_REQUIRED="$$rk45_binding_required"; \
			llg_libs="$$fem_native_root/backends/fem:$${FULLMAG_FDM_NATIVE_BUILD_ROOT:?}/backends/fdm:$${LD_LIBRARY_PATH:-}"; \
			CARGO_TARGET_DIR="$$cargo_target_dir" CARGO_INCREMENTAL="$$build_incremental" \
				FULLMAG_CMAKE="$$cmake_bin" CUDACXX="$$nvcc_bin" FULLMAG_USE_MFEM_STACK=ON \
				LD_LIBRARY_PATH="$$llg_libs" FULLMAG_LLG_REQUIRE_CUDA=1 FULLMAG_REQUIRE_CUDA_TESTS=1 \
				cargo +nightly test --locked $$cargo_profile_args --no-default-features \
				-p fullmag-engine -p fullmag-ir -p fullmag-runner -p fullmag-cli --lib --bin fullmag \
				--test fdm_adaptive_cpu --test fdm_adaptive_cpu_performance \
				--test thermal_brown_statistics --test fdm_batch_performance --test mtj_m1_1_saf_b1 --test mtj_m2_1_b1_fem_saf \
				--test mtj_m3_3b_multilayer_fdm_thermal --test mtj_m3_3c_four_lane_thermal_fdt_b5 \
				--features "fullmag-runner/cuda fullmag-runner/fem-gpu fullmag-cli/cuda fullmag-cli/fem-gpu" \
				--no-fail-fast -- --test-threads=1 --nocapture \
				rk23_ rk45_ llg_ timestep_qualification::tests solver_qualification_artifact_carries_fail_closed_registry_provenance timestep_execution_identity_ adaptive_fdm_cuda_identity_ adaptive_cpu_ public_adaptive_controller \
				adaptive_attempt_rhs_counts fdm_adaptive_cpu_ relative_error_scaling_ adaptive_cuda_ adaptive_error_reporting_ spatial_damping_only_ \
				abm3_ thermal_ brown_ paused_fdm_ paused_fem_ fdm_cpu_cuda_batch_performance rkky_ab_ m3_3b_ four_lane_ step_toward_stage_end terminal_interval adaptive_batch_limits_work continuation_preserves_entropy \
				authored_data_cannot_override_a_fixed_seed prescribed_pulse_commits nonterminal_events_keep \
				headless_adaptive_runner_batches public_cuda_step_rolls_back_after_every_integrator mechanical_batch_ coupled_fdm_prescribed_strain_ || llg_status=$$?; \
			CARGO_TARGET_DIR="$$cargo_target_dir" CARGO_INCREMENTAL="$$build_incremental" \
				CUDACXX="$$nvcc_bin" FULLMAG_USE_MFEM_STACK=ON \
				LD_LIBRARY_PATH="$$llg_libs" FULLMAG_CMAKE="$$cmake_bin" FULLMAG_LLG_RUST_TEST_STATUS="$$llg_status" \
				python3 -B scripts/run_llg_dev_contract.py || llg_status=$$?; \
			if [ "$$llg_status" != "0" ]; then exit "$$llg_status"; fi; \
		fi; \
		if [ "$$FULLMAG_INTERNAL_NATIVE_CONTRACTS" = "cpu-mpi" ]; then \
			if [ "$$build_mode" != "cuda-fem-gpu" ]; then \
				echo "CPU MPI qualification requires the managed package" >&2; exit 2; \
			fi; \
			fdm_native_root="$${FULLMAG_FDM_NATIVE_BUILD_ROOT:?}"; \
			case "$$fdm_native_root" in /*) ;; *) echo "FDM native root must be absolute" >&2; exit 2 ;; esac; \
			"$$cmake_bin" --build "$$fdm_native_root" --target fdm_mpi_exchange_contract fdm_mpi_elastic_halo_reject --parallel "$${CARGO_BUILD_JOBS:?}"; \
		fi; \
		echo "Building selected native contract target before packaging the library..."; \
		FULLMAG_CMAKE="$$cmake_bin" python3 "$$contract_helper" prepare; \
	fi; \
	mkdir -p "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib"; \
	if [ ! -f "$$cargo_target_profile_dir/lib_fullmag_core.so" ]; then \
		echo "Native Python core build did not produce lib_fullmag_core.so" >&2; exit 2; \
	fi; \
	cp "$$cargo_target_profile_dir/lib_fullmag_core.so" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/_fullmag_core.so.new"; \
	mv -f "$(FULLMAG_INTERNAL_INSTALL_ROOT)/_fullmag_core.so.new" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/_fullmag_core.so"; \
	rm -f "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/"libfullmag_fdm.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/"libfullmag_fem.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/"libfullmag_postprocess.so*; \
	if [ -n "$${FULLMAG_FDM_NATIVE_BUILD_ROOT:-}" ]; then \
		fdm_root="$${FULLMAG_FDM_NATIVE_BUILD_ROOT}"; \
		case "$$fdm_root" in \
			/*) ;; \
			*) echo "FULLMAG_FDM_NATIVE_BUILD_ROOT must be absolute" >&2; exit 2 ;; \
		esac; \
		fdm_dir="$$fdm_root/backends/fdm"; \
		fdm_library="$$(find "$$fdm_dir" -maxdepth 1 -type f -name 'libfullmag_fdm.so*' -print -quit 2>/dev/null || true)"; \
		if [ -z "$$fdm_library" ]; then \
			echo "Configured FULLMAG_FDM_NATIVE_BUILD_ROOT has no regular libfullmag_fdm.so*" >&2; exit 2; \
		fi; \
		if ! cp -a "$$fdm_dir"/libfullmag_fdm.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/"; then \
			echo "Failed to copy FDM library from FULLMAG_FDM_NATIVE_BUILD_ROOT" >&2; exit 2; \
		fi; \
	else \
		fdm_dir=$$(find "$$cargo_target_profile_dir/build" -path '*fullmag-fdm-sys*/out/native-build/backends/fdm/libfullmag_fdm.so.*' -type f -printf '%T@ %h\n' 2>/dev/null | sort -nr | awk 'NR==1 { print $$2 }'); \
		if [ -z "$$fdm_dir" ]; then \
			fdm_dir=$$(find "$$cargo_target_profile_dir" -path '*native-build/backends/fdm/libfullmag_fdm.so.*' -type f -printf '%T@ %h\n' 2>/dev/null | sort -nr | awk 'NR==1 { print $$2 }'); \
		fi; \
		if [ -n "$$fdm_dir" ]; then cp -a "$$fdm_dir"/libfullmag_fdm.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/" 2>/dev/null || true; fi; \
	fi; \
	if [ "$$build_mode" = "cuda-fem-gpu" ] || [ "$$build_mode" = "fem-cpu" ]; then \
		if [ "$$cargo_profile_dir" = "backend-dev" ]; then \
			fem_snapshot="$${FULLMAG_SOURCE_SNAPSHOT_SHA256:?backend-dev FEM source snapshot is required}"; \
			fem_dir=$$(python3 scripts/select_managed_fem_library.py --cargo-target "$$cargo_target_dir" --snapshot "$$fem_snapshot" --profile "$$cargo_profile_dir"); \
			cp -a "$$fem_dir"/libfullmag_fem.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/"; \
		elif [ -n "$${FULLMAG_SOURCE_SNAPSHOT_SHA256:-}" ]; then \
			fem_dir=$$(python3 scripts/select_managed_fem_library.py --cargo-target "$$cargo_target_dir" --snapshot "$${FULLMAG_SOURCE_SNAPSHOT_SHA256}" --profile "$$cargo_profile_dir"); \
			cp -a "$$fem_dir"/libfullmag_fem.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/"; \
		else \
			fem_dir=$$(find "$$cargo_target_profile_dir/build" -path '*fullmag-fem-sys*/out/native-build/backends/fem/libfullmag_fem.so.*' -type f -printf '%T@ %h\n' 2>/dev/null | sort -nr | awk 'NR==1 { print $$2 }'); \
			if [ -z "$$fem_dir" ]; then \
				fem_dir=$$(find "$$cargo_target_profile_dir" -path '*native-build/backends/fem/libfullmag_fem.so.*' -type f -printf '%T@ %h\n' 2>/dev/null | sort -nr | awk 'NR==1 { print $$2 }'); \
			fi; \
			if [ -n "$$fem_dir" ]; then cp -a "$$fem_dir"/libfullmag_fem.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/" 2>/dev/null || true; fi; \
		fi; \
	fi; \
	postprocess_dir="$${FULLMAG_POSTPROCESS_LIB_DIR:-}"; \
	case "$$build_mode" in \
		cuda*) \
			if [ -z "$$postprocess_dir" ]; then \
				postprocess_dir="$${FULLMAG_POSTPROCESS_NATIVE_BUILD_ROOT:-}"; \
				if [ -z "$$postprocess_dir" ]; then \
					postprocess_dir=$$(find "$$cargo_target_profile_dir/build" -path '*/fullmag-postprocess-sys-*/out/postprocess-cmake-build/*' -name 'libfullmag_postprocess.so' -xtype f -printf '%T@ %h\n' 2>/dev/null | sort -nr | head -n 1 | cut -d' ' -f2-); \
				elif [ -f "$$postprocess_dir/CMakeCache.txt" ]; then \
					config=$$(sed -n 's/^CMAKE_BUILD_TYPE:STRING=//p' "$$postprocess_dir/CMakeCache.txt"); \
					case "$$config" in Release|RelWithDebInfo) if [ -d "$$postprocess_dir/$$config" ]; then postprocess_dir="$$postprocess_dir/$$config"; fi ;; esac; \
				fi; \
				if [ -z "$$postprocess_dir" ]; then echo "Missing libfullmag_postprocess.so for $$build_mode" >&2; exit 2; fi; \
			fi ;; \
	esac; \
	if [ -n "$$postprocess_dir" ]; then \
		case "$$postprocess_dir" in /*) ;; *) echo "Postprocess library directory must be absolute" >&2; exit 2 ;; esac; \
		if [ ! -f "$$postprocess_dir/libfullmag_postprocess.so" ]; then \
			echo "Missing libfullmag_postprocess.so in $$postprocess_dir" >&2; exit 2; \
		fi; \
		cp -a "$$postprocess_dir"/libfullmag_postprocess.so* "$(FULLMAG_INTERNAL_INSTALL_ROOT)/lib/"; \
	fi; \
	printf '%s\n' "$$build_mode" > "$(FULLMAG_INTERNAL_INSTALL_ROOT)/launcher-build-mode"
	@mkdir -p "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin"
	@cp "$$cargo_target_profile_dir/fullmag" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-bin.new"
	@mv -f "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-bin.new" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-bin"
	@cp "$$cargo_target_profile_dir/fullmag-api" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api.new"
	@mv -f "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api.new" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api"
	@cp "$$cargo_target_profile_dir/fullmag-api-accepted-worker" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-worker.new"
	@mv -f "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-worker.new" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-worker"
	@cp "$$cargo_target_profile_dir/fullmag-api-accepted-supervisor" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-supervisor.new"
	@mv -f "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-supervisor.new" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-supervisor"
	@for binary in fullmag-api-accepted-scheduler fullmag-runtime-service fullmag-api-resource-pool fullmag-api-accepted-fem-preparer fullmag-api-accepted-fem-preparation-supervisor fullmag-api-accepted-fem-preparation-scheduler fullmag-api-preparation-resource-pool fullmag-api-preparation-retry; do \
		cp "$$cargo_target_profile_dir/$$binary" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/$$binary.new" || exit $$?; \
		mv -f "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/$$binary.new" "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/$$binary" || exit $$?; \
	done
	@if command -v patchelf >/dev/null 2>&1; then \
		patchelf --set-rpath '$$ORIGIN/../lib' "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-bin"; \
		patchelf --set-rpath '$$ORIGIN/../lib' "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api"; \
		patchelf --set-rpath '$$ORIGIN/../lib' "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-worker"; \
		patchelf --set-rpath '$$ORIGIN/../lib' "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag-api-accepted-supervisor"; \
		for binary in fullmag-api-accepted-scheduler fullmag-runtime-service fullmag-api-resource-pool fullmag-api-accepted-fem-preparer fullmag-api-accepted-fem-preparation-supervisor fullmag-api-accepted-fem-preparation-scheduler fullmag-api-preparation-resource-pool fullmag-api-preparation-retry; do \
			patchelf --set-rpath '$$ORIGIN/../lib' "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/$$binary" || exit $$?; \
		done; \
	fi
		@printf '%s\n' '#!/usr/bin/env bash' \
			'SELF_DIR="$$(cd "$$(dirname "$$0")" && pwd)"' \
			'REPO_ROOT="$$(cd "$$SELF_DIR/../../.." && pwd)"' \
			'export FULLMAG_REPO_ROOT="$$REPO_ROOT"' \
			'export FULLMAG_API_PORT="$${FULLMAG_API_PORT:-8081}"' \
			'LOCAL_PYTHON_EXTENSION_ROOT="$$SELF_DIR/.."' \
			'export PYTHONPATH="$$REPO_ROOT/packages/fullmag-py/src$${PYTHONPATH:+:$$PYTHONPATH}:$$LOCAL_PYTHON_EXTENSION_ROOT"' \
			'export FULLMAG_FEM_MESH_CACHE_DIR="$$REPO_ROOT/.fullmag/local/cache/fem_mesh_assets"' \
			'LOCAL_LD_LIBRARY_PATH="$$SELF_DIR/../lib$${LD_LIBRARY_PATH:+:$$LD_LIBRARY_PATH}"' \
			'MANAGED_RUNTIME_ROOT="$${SELF_DIR}/../../runtimes/fem-gpu-host"' \
			'MANAGED_RUNTIME_LAUNCHER="$${MANAGED_RUNTIME_ROOT}/bin/fullmag-fem-gpu"' \
			'MANAGED_RUNTIME_BIN="$${MANAGED_RUNTIME_ROOT}/bin/fullmag-fem-gpu-bin"' \
			'ALLOW_MANAGED_RUNTIME="0"' \
			'if [ -x "$$MANAGED_RUNTIME_LAUNCHER" ] && [ "$${FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT:-0}" != "1" ]; then' \
			'  ALLOW_MANAGED_RUNTIME="1"' \
			'fi' \
			'RESOLVE_RUNTIME_OUTPUT=""' \
			'if [ "$$ALLOW_MANAGED_RUNTIME" = "1" ] && [ "$${FULLMAG_DISABLE_MANAGED_FEM_GPU_RUNTIME:-0}" != "1" ] && [ -x "$$MANAGED_RUNTIME_LAUNCHER" ]; then' \
			'  RESOLVE_RUNTIME_OUTPUT="$$(LD_LIBRARY_PATH="$$LOCAL_LD_LIBRARY_PATH" "$$SELF_DIR/fullmag-bin" resolve-runtime-invocation --shell -- "$$@" 2>/dev/null || true)"' \
			'fi' \
			'PREFERRED_RUNTIME_FAMILY=""' \
			'RESOLVED_RUNTIME_FAMILY=""' \
			'LOCAL_ENGINE_ID=""' \
			'REQUIRES_MANAGED_RUNTIME="0"' \
			'SHOULD_USE_MANAGED_RUNTIME="0"' \
			'if [ -n "$$RESOLVE_RUNTIME_OUTPUT" ]; then' \
			'  while IFS="=" read -r key value; do' \
			'    case "$$key" in' \
			'      preferred_runtime_family) PREFERRED_RUNTIME_FAMILY="$$value" ;;' \
			'      resolved_runtime_family) RESOLVED_RUNTIME_FAMILY="$$value" ;;' \
			'      local_engine_id) LOCAL_ENGINE_ID="$$value" ;;' \
			'      requires_managed_runtime) REQUIRES_MANAGED_RUNTIME="$$value" ;;' \
			'    esac' \
			'  done <<< "$$RESOLVE_RUNTIME_OUTPUT"' \
			'fi' \
			'if [ "$$REQUIRES_MANAGED_RUNTIME" = "1" ]; then' \
			'  SHOULD_USE_MANAGED_RUNTIME="1"' \
			'fi' \
			'if [ "$$PREFERRED_RUNTIME_FAMILY" = "fem-gpu" ] || [ "$$PREFERRED_RUNTIME_FAMILY" = "fem-eigen-gpu" ]; then' \
			'  if [ "$$REQUIRES_MANAGED_RUNTIME" = "1" ] || [ "$$RESOLVED_RUNTIME_FAMILY" != "$$PREFERRED_RUNTIME_FAMILY" ] || [ "$$LOCAL_ENGINE_ID" = "fem_cpu_native" ] || [ "$$LOCAL_ENGINE_ID" = "fem_eigen_cpu_baseline" ]; then' \
			'    SHOULD_USE_MANAGED_RUNTIME="1"' \
			'  fi' \
			'fi' \
			'if [ "$$ALLOW_MANAGED_RUNTIME" = "1" ] && [ "$$SHOULD_USE_MANAGED_RUNTIME" = "1" ] && [ "$${FULLMAG_DISABLE_MANAGED_FEM_GPU_RUNTIME:-0}" != "1" ] && [ -x "$$MANAGED_RUNTIME_LAUNCHER" ]; then' \
			'  OPENMPI_ROOT="$$MANAGED_RUNTIME_ROOT/openmpi"' \
			'  if [ -d "$$OPENMPI_ROOT/share/openmpi" ]; then' \
			'    export OPAL_PREFIX="$$OPENMPI_ROOT"' \
			'    export PATH="$$OPENMPI_ROOT/bin$${PATH:+:$$PATH}"' \
			'    export OMPI_MCA_mca_base_component_path="$$OPENMPI_ROOT/lib/openmpi3"' \
			'    export OMPI_MCA_orte_launch_agent="$$OPENMPI_ROOT/bin/orted"' \
			'    export OMPI_MCA_reachable="$${OMPI_MCA_reachable:-weighted}"' \
			'  fi' \
			'  if [ -d "$$MANAGED_RUNTIME_ROOT/lib/pmix2/share/pmix" ]; then' \
			'    export PMIX_PREFIX="$$MANAGED_RUNTIME_ROOT/lib/pmix2"' \
			'    export PMIX_EXEC_PREFIX="$$MANAGED_RUNTIME_ROOT/lib/pmix2"' \
			'  fi' \
			'  export LD_LIBRARY_PATH="$$MANAGED_RUNTIME_ROOT/lib:$$LOCAL_LD_LIBRARY_PATH"' \
			'  exec "$$MANAGED_RUNTIME_LAUNCHER" "$$@"' \
			'fi' \
		'export LD_LIBRARY_PATH="$$LOCAL_LD_LIBRARY_PATH"' \
		'exec "$$SELF_DIR/fullmag-bin" "$$@"' \
		> "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag"
	@chmod +x "$(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag"
	@if [ "$(INSTALL_STATIC_WEB)" = "1" ]; then $(MAKE) web-build-static-if-needed; fi
	@echo ""
	@echo "Installed repo-local launcher:"
	@echo "  $(abspath $(FULLMAG_INTERNAL_INSTALL_ROOT)/bin/fullmag)"
	@echo "Build mode:"
	@echo "  $$(cat $(FULLMAG_INTERNAL_INSTALL_ROOT)/launcher-build-mode)"
	@echo ""
	@echo "Add it to PATH for this shell:"
	@echo "  export PATH=\"$(abspath $(FULLMAG_INTERNAL_INSTALL_ROOT)/bin):\$$PATH\""

show-cli-path:
	@echo "$(PWD)/.fullmag/local/bin/fullmag"

control-room:
	./scripts/dev-control-room.sh

control-room-stop:
	./scripts/stop-control-room.sh

fem-gpu-build:
	docker compose --profile fem-gpu build fem-gpu

fem-gpu-shell:
	docker compose --profile fem-gpu run --rm fem-gpu bash

fem-gpu-check:
	docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc "FULLMAG_USE_MFEM_STACK=ON cargo +nightly check -p fullmag-runner -p fullmag-cli -p fullmag-api --features 'fem-gpu cuda'"

fem-gpu-test:
	docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc "FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-runner --features fem-gpu native_fem -- --nocapture"

fem-gpu-native-test:
	docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc "FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_exchange_only_matches_cpu_reference_when_mfem_stack_is_available -- --nocapture"
