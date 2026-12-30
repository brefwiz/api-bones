# SPDX-License-Identifier: MIT
# Build the lanes' files once, run one language per job.
#
# `ci-e2e-prebuild` compiles each binary and library the lanes use, and each
# test executable the rust lane starts from the archive, into dist/e2e, with a
# checksum list, and packs it into dist/e2e-test-bins.tar.zst.
# `ci-e2e-lane E2E_LANE_INDEX=<n>` (n = 0 to 3) unpacks it and compiles
# nothing: it verifies the archive, runs the lane that index names and tars the
# result as target/e2e-lane-<n>.tar.gz. The rust lane (index 0) runs the
# E2E_CARGO_TEST lines through scripts/e2e-prebuilt-test.sh, which starts the
# executable of the archive instead of building it. `ci-e2e-join` reads the
# tarballs back and names every lane that is missing or red.
#
# The sdk-call, contract and golden test targets are not in the archive:
# `ci-e2e-lane-0` compiles and runs the sdk-call package (e2e-sdk-call-rust),
# compiles the others (e2e-lane-rust-build) and runs the Gherkin contracts
# (e2e-contract-rust) before the rust lane starts. The prebuild runs no scenario.
#
#   index  lane        work
#   0      rust        the sdk-call contract, the Gherkin contracts, sdk-call-record
#   1      kotlin      the Kotlin lane, the Kotlin sdk-call proof, the ffi lane
#   2      typescript  the TypeScript sdk-call proof
#   3      typescript-browser  the TypeScript browser host proof (B01-B09, headless Chromium)
#
# With E2E_BINS set, the variables below name the prebuilt files, the build
# lines of the lane recipes turn into no-ops and E2E_CARGO_TEST starts a
# prebuilt test executable; unset, they are the cargo invocations a local run
# uses.

E2E_BINS ?=
ifneq ($(filter ci-e2e-lane ci-e2e-lane-0 e2e-lane-unpack,$(MAKECMDGOALS)),)
E2E_BINS := $(or $(E2E_BINS),$(CURDIR)/dist/e2e)
endif

E2E_OUT := dist/e2e
E2E_ARCHIVE := dist/e2e-test-bins.tar.zst
E2E_JOIN_DIR ?= dist/join
E2E_LANE_INDEX ?=

E2E_LANE_NAME_0 := rust
E2E_LANE_NAME_1 := kotlin
E2E_LANE_NAME_2 := typescript
E2E_LANE_NAME_3 := typescript-browser
E2E_LANES := $(E2E_LANE_NAME_0) $(E2E_LANE_NAME_1) $(E2E_LANE_NAME_2) $(E2E_LANE_NAME_3)
E2E_LANE_INDICES := 0 1 2 3

E2E_LANE_TARGETS_rust := e2e-lane-rust
E2E_LANE_TARGETS_kotlin := e2e-lane-kotlin sdk-call-kotlin
E2E_LANE_TARGETS_typescript := sdk-call-typescript
E2E_LANE_TARGETS_typescript-browser := sdk-call-typescript-browser
# Seconds. A lane that passes its ceiling is killed and dumped. The rust lane
# has none and runs under its job's own limit. The deadline of a lane, with the 30 s the kill
# waits, is under the ceiling of its job, so the status and the evidence are
# uploaded when the lane overruns.
E2E_LANE_DEADLINE_kotlin ?= 1800
E2E_LANE_DEADLINE_typescript ?= 540
E2E_LANE_DEADLINE_typescript-browser ?= 540

# A directory of the archive a lane neither unpacks nor reads. The browser lane
# starts no rust test executable, and its worker's disk does not hold them.
E2E_LANE_SKIP_typescript-browser := tests

E2E_LANE = $(E2E_LANE_NAME_$(E2E_LANE_INDEX))
E2E_SKIP = $(E2E_LANE_SKIP_$(E2E_LANE))
E2E_DEADLINE = $(E2E_LANE_DEADLINE_$(E2E_LANE))
E2E_TARGETS = $(E2E_LANE_TARGETS_$(E2E_LANE))
E2E_CARGO_TARGET = $(abspath $(or $(CARGO_TARGET_DIR),target))

ifneq ($(E2E_BINS),)
export E2E_BINS
SDK_GEN = $(E2E_BINS)/bin/api-bones-sdk-gen
SDK_CALL_GEN = $(E2E_BINS)/bin/api-bones-sdk-call-gen
UNIFFI_BINDGEN = $(E2E_BINS)/bin/uniffi-bindgen
SDK_LANE_FFI = $(E2E_BINS)/bin/sdk-lane-ffi
TEST_SERVICE_L2_LIB = $(E2E_BINS)/lib/libapi_bones_test_service_l2.$(FFI_LIB_EXT)
E2E_LANE_LIB = $(E2E_BINS)/lib/libapi_bones_sdk_lane.$(FFI_LIB_EXT)
SDK_CALL_FIXTURE_BIN = $(E2E_BINS)/bin/sdk-call-fixture
# The tests that start the generator read this and fall back to cargo.
export SDK_GEN_BIN = $(E2E_BINS)/bin/api-bones-sdk-gen
# `:` ignores its arguments, so a build line prefixed with this one never
# compiles and never needs its commas or quotes protected.
E2E_COMPILE_SKIP = : prebuilt
# Starts the prebuilt test executable the `cargo test` arguments name.
E2E_CARGO_TEST = bash scripts/e2e-prebuilt-test.sh
else
SDK_GEN = cargo run --locked -q -p api-bones-sdk-gen --
SDK_CALL_GEN = cargo run --locked -q -p api-bones-sdk-call-gen --
UNIFFI_BINDGEN = cargo run --locked -q -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen --
SDK_LANE_FFI = cargo run --locked -p $(LANE_CRATE) --features testkit --bin sdk-lane-ffi
TEST_SERVICE_L2_LIB = $(E2E_CARGO_TARGET)/debug/libapi_bones_test_service_l2.$(FFI_LIB_EXT)
E2E_LANE_LIB = $(E2E_CARGO_TARGET)/debug/libapi_bones_sdk_lane.$(FFI_LIB_EXT)
E2E_COMPILE_SKIP =
E2E_CARGO_TEST = cargo test --locked --no-fail-fast
endif

.PHONY: e2e-lane-rust-build ci-e2e-prebuild ci-e2e-lane ci-e2e-lane-0 ci-e2e-lane-1 ci-e2e-lane-2 ci-e2e-lane-3 e2e-lane-clean e2e-lane-unpack ci-e2e-join e2e-doctest-stream e2e-sdk-call-rust

# nextest runs no doctests, and a doctest compiles at run time, so this is the
# one test the archive cannot carry. The rotating client refuses a response
# type without stream control at compile time and a compile_fail example on
# rotating_stream proves it.
e2e-doctest-stream: export CARGO_PROFILE_DEV_DEBUG := 0
e2e-doctest-stream: export CARGO_PROFILE_TEST_DEBUG := 0
e2e-doctest-stream: ## Run the stream crate's doctests (compiles; the prebuild job runs it)
	cargo test --locked --doc --no-fail-fast -p api-bones-stream --all-features

# The sdk-call contract targets, all of one package: the direct lane records the
# goldens and the manifest, then the uniffi exports through a Rust `FfiHost`,
# one canary per form of expectation through the direct and the ffi backend
# (ffi_call), the ffi sdk-call contract (sdk_call_ffi), the contracts' literal
# cucumber steps over the idiomatic Layer 2 clients (one target per contract,
# each with its own world and loopback server) and the package's unit tests.
# The canary compares against the goldens, so they are recorded first in the
# same checkout; a fixture change then never leaves stale goldens in the way of
# the run that records them. One recipe line records and tars every artifact
# there is to commit: each recorder runs even when an earlier one failed, and
# the line then fails, before any graded run. Each graded run is a recipe line
# that is one cargo command with literal arguments, and the target is a
# prerequisite of ci-e2e-lane-0: the feature-closure checker reads the run from
# that job's make target, and it reads no Make variable and no recursive make.
# Each suite writes its JUnit beside CUCUMBER_OUT_JUNIT, under a stem the rust
# lane's later suites do not overwrite.
e2e-sdk-call-rust: export CARGO_PROFILE_DEV_DEBUG := 0
e2e-sdk-call-rust: export CARGO_PROFILE_TEST_DEBUG := 0
e2e-sdk-call-rust: export CUCUMBER_OUT_JUNIT := $(CURDIR)/target/cucumber-junit-sdk-call.xml
e2e-sdk-call-rust: ## Compile the sdk-call contract package, record every artifact to commit, run its test targets
	cargo test --locked --no-run --timings -p api-bones-sdk-call-contract-rust --tests
	@mkdir -p target && rm -f target/sdk-goldens.tar.gz
	@set -u; failed=""; \
	SDK_CALL_GOLDEN=record cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_call_direct || failed="$$failed direct-goldens"; \
	if [ -d $(SDK_CALL_ROOT)/golden ]; then tar -czf target/sdk-goldens.tar.gz -C $(SDK_CALL_ROOT) golden || failed="$$failed goldens-tar"; fi; \
	SDK_CALL_MANIFEST=record cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --lib the_committed_manifest_is_what_the_corpus_renders || failed="$$failed manifest"; \
	$(MAKE) --no-print-directory sdk-call-record || failed="$$failed sdk-call-record"; \
	[ -z "$$failed" ] || { echo "e2e-sdk-call-rust: FAILED:$$failed" >&2; exit 1; }
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_call_direct
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test ffi_call
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_call_ffi
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_call
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_client_identity
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_client_constructor
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_cookie_jar
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_credential_peers
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_catalogs
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_fleet_identity
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_host_capability
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_host_navigation
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_host_interface
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_error_violations
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_plan_refusal
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_typed_errors
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_list_collect
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_locale
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_source_refusal
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_client_header
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_test_only
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object_credential
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_npm_bin
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_peer_opener
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_root_members
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object_property
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_call_env
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_static_object
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_peer_refusal
	cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --lib
	cargo test --locked --no-fail-fast -p api-bones-test-service-l2 --lib

# The shell helpers of the prebuild. stage_bin and stage_lib build one target
# and copy its file; stage_tests builds a package's test targets and copies each
# executable, adding a line to tests/INDEX.
define E2E_STAGE_PRELUDE
out=$(E2E_OUT); \
work=$$(mktemp -d); trap 'rm -rf "$$work"' EXIT; \
stage_bin() { \
	name=$$1; shift; \
	cargo build --locked --keep-going --message-format=json-render-diagnostics "$$@" > "$$work/b.json"; \
	exe=$$(jq -r --arg n "$$name" 'select(.reason=="compiler-artifact" and .profile.test==false and .executable!=null and .target.name==$$n) | .executable' "$$work/b.json" | tail -n 1); \
	test -n "$$exe" && test -f "$$exe" || { echo "ci-e2e-prebuild: cargo reported no executable for $$name"; exit 1; }; \
	cp "$$exe" "$$out/bin/$$name"; chmod +x "$$out/bin/$$name"; \
}; \
stage_lib() { \
	stem=$$1; shift; \
	cargo build --locked --keep-going --message-format=json-render-diagnostics "$$@" > "$$work/l.json"; \
	f=$$(jq -r --arg re "/$$stem(-[0-9a-f]+)?\\.$(FFI_LIB_EXT)$$" 'select(.reason=="compiler-artifact") | .filenames[]? | select(test($$re))' "$$work/l.json" | head -n 1); \
	test -n "$$f" && test -f "$$f" || { echo "ci-e2e-prebuild: cargo reported no library $$stem.$(FFI_LIB_EXT)"; exit 1; }; \
	cp "$$f" "$$out/lib/$$stem.$(FFI_LIB_EXT)"; \
}; \
stage_tests() { \
	pkg=$$1; suffix=$$2; shift 2; \
	cargo test --locked --no-run --message-format=json-render-diagnostics "$$@" > "$$work/t.json"; \
	jq -r --arg pkg "$$pkg" --arg suffix "$$suffix" 'select(.reason=="compiler-artifact" and .profile.test==true and .executable!=null) | [$$pkg + "/" + (if (.target.kind | index("test")) then .target.name elif (.target.kind | index("bin")) then "bin-" + .target.name else "lib" end) + $$suffix, .executable, (.manifest_path | sub("/Cargo.toml$$"; ""))] | @tsv' "$$work/t.json" > "$$work/t.tsv"; \
	test -s "$$work/t.tsv" || { echo "ci-e2e-prebuild: cargo reported no test executable for $$pkg$$suffix"; exit 1; }; \
	tab=$$(printf '\t'); \
	while IFS="$$tab" read -r key exe mdir; do \
		! grep -q "^$$key$$tab" "$$out/tests/INDEX" || { echo "ci-e2e-prebuild: two test executables carry the key $$key"; exit 1; }; \
		file=$$(printf '%s' "$$key" | tr '/' '_'); \
		cp "$$exe" "$$out/tests/$$file"; chmod +x "$$out/tests/$$file"; \
		if [ "$$mdir" = "$$PWD" ]; then dir=.; else dir=$${mdir#$$PWD/}; fi; \
		printf '%s\t%s\t%s\n' "$$key" "$$file" "$$dir" >> "$$out/tests/INDEX"; \
	done < "$$work/t.tsv"; \
}
endef

# Every binary and library the lanes use, built with the feature graphs the lane
# recipes use, in one archive. The test executables the rust lane starts from
# the archive travel with
# them under tests/, indexed by `<package>/<lib|test name><feature suffix>`
# (the key scripts/e2e-prebuilt-test.sh derives from a `cargo test` line); each
# stage_tests call builds the same package and feature graph as the lane's
# --no-run line. The TypeScript packages ci-sdk-autogenerate wrote (untracked
# or rewritten files only, links kept) travel with it, so no lane runs npm.
ci-e2e-prebuild: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-prebuild: export CARGO_PROFILE_TEST_DEBUG := 0
ci-e2e-prebuild: ci-sdk-autogenerate ## Build every e2e binary, library and archived rust-lane test executable once and pack them with checksums
	@test -z "$(E2E_BINS)" || { echo "ci-e2e-prebuild: E2E_BINS is set; the prebuild is the step that compiles"; exit 1; }
	@test "$$(uname -m)" = x86_64 || { echo "ci-e2e-prebuild: this worker is $$(uname -m); the Kotlin package carries the linux-x86-64 library, so the archive is built on x86_64"; exit 1; }
	@command -v jq >/dev/null && command -v zstd >/dev/null || { echo "ci-e2e-prebuild: jq and zstd are required"; exit 1; }
	rm -rf $(E2E_OUT) $(E2E_ARCHIVE)
	mkdir -p $(E2E_OUT)/bin $(E2E_OUT)/lib $(E2E_OUT)/tests
	: > $(E2E_OUT)/tests/INDEX
	@set -eu; \
	$(E2E_STAGE_PRELUDE); \
	stage_bin sdk-call-fixture -p api-bones-sdk-call-fixture --bin sdk-call-fixture; \
	stage_bin sdk-lane-ffi -p $(LANE_CRATE) --features testkit --bin sdk-lane-ffi; \
	stage_bin uniffi-bindgen -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen; \
	stage_bin api-bones-sdk-gen -p api-bones-sdk-gen; \
	stage_bin api-bones-sdk-call-gen -p api-bones-sdk-call-gen; \
	stage_lib libapi_bones_sdk_lane -p $(LANE_CRATE) --features testkit --lib; \
	stage_lib libapi_bones_test_service_l2 -p api-bones-test-service-l2 --features uniffi,sdk-all; \
	stage_tests api-bones-library-roots "" -p api-bones-library-roots --tests; \
	stage_tests api-bones "+no-default-features+features=tls-webpki-roots" -p api-bones --lib --no-default-features --features tls-webpki-roots; \
	stage_tests api-bones-internal-bdd "" -p api-bones-internal-bdd --tests;
	$(MAKE) --no-print-directory e2e-doctest-stream
	@set -eu; \
	out=$(E2E_OUT); \
	dirs="$(TS_PACKAGES) api-bones-test-service-ts api-bones-test-service-sdk-ts tests/typescript"; \
	{ git ls-files -z --others -- $$dirs; git ls-files -z --modified -- $$dirs; } | sort -zu | tar --null -T - -cf "$$out/ts.tar"; \
	{ \
		echo "commit=$$(git rev-parse HEAD)"; \
		echo "arch=$$(uname -m)"; \
		echo "root=$$PWD"; \
		echo "target=$(E2E_CARGO_TARGET)"; \
		echo "rustc=$$(rustc -V)"; \
	} > "$$out/BUILD"; \
	( cd "$$out" && find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs sha256sum > SHA256SUMS ); \
	du -sh "$$out" "$$out/bin" "$$out/lib" "$$out/tests" "$$out/ts.tar"; \
	tar --zstd -cf $(E2E_ARCHIVE) -C "$$out" .; \
	du -sh $(E2E_ARCHIVE)

# The test targets the rust lane runs as literal `cargo test` lines, compiled
# before the lane takes its fingerprint snapshot, so a lane that compiles
# anything else is still red. One line per package and feature graph.
e2e-lane-rust-build: export CARGO_PROFILE_DEV_DEBUG := 0
e2e-lane-rust-build: export CARGO_PROFILE_TEST_DEBUG := 0
e2e-lane-rust-build: ## Compile the contract and golden test targets of the rust lane
	cargo test --locked --no-run --timings -p api-bones-contract-rust --tests
	cargo test --locked --no-run --timings -p api-bones-sdk-call-gen --test golden
	cargo test --locked --no-run --timings -p api-bones-sdk-gen --test wrapper_kotlin_golden --test wrapper_swift_golden --test wrapper_ts_golden

# The rust lane. Its prerequisites unpack the archive, which holds the generated
# packages, run the sdk-call guard self-tests for all lanes and the sdk-call
# contract, compile the contract and golden test targets and run the Gherkin
# contracts (a prerequisite, so the feature-closure checker reads the runs from
# this job's make target); ci-e2e-lane takes
# its fingerprint snapshot after those compiles and runs the rest from the archive. The lane's tarball is
# written whether the lane passed or not, so the joiner names a red lane from
# its status; a red prerequisite writes none. A restored target/ cache may hold
# evidence tarballs an earlier run wrote; they are dropped first. Debug info
# off, as the prebuild builds, so the arguments of any rustc call match the
# prebuilt artifacts.
ci-e2e-lane-0: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-lane-0: export CARGO_PROFILE_TEST_DEBUG := 0
ci-e2e-lane-0: e2e-lane-clean e2e-lane-unpack sdk-call-guard e2e-sdk-call-rust e2e-lane-rust-build e2e-contract-rust ## The rust e2e lane: the sdk-call contract and the Gherkin contracts, then the lane from the unpacked archive
	$(MAKE) ci-e2e-lane E2E_LANE_INDEX=0 E2E_BINS=$(CURDIR)/dist/e2e

e2e-lane-clean:
	rm -rf target/e2e-lane-out target/e2e-lane-0.tar.gz target/sdk-goldens.tar.gz target/sdk-generated.tar.gz target/sdk-browser-generated.tar.gz target/sdk-gen-snapshots.tar.gz target/sdk-gen-wrapper-goldens.tar.gz target/sdk-evidence-*.tar.gz target/sdk-call-evidence-*.tar.gz

# The archive lanes: the same wrapper, one index each.
ci-e2e-lane-1: ## The kotlin e2e lane, from the unpacked archive
	$(MAKE) ci-e2e-lane E2E_LANE_INDEX=1 E2E_BINS=$(CURDIR)/dist/e2e

ci-e2e-lane-2: ## The typescript e2e lane, from the unpacked archive
	$(MAKE) ci-e2e-lane E2E_LANE_INDEX=2 E2E_BINS=$(CURDIR)/dist/e2e

ci-e2e-lane-3: ## The typescript browser-host e2e lane (headless Chromium), from the unpacked archive
	$(MAKE) ci-e2e-lane E2E_LANE_INDEX=3 E2E_BINS=$(CURDIR)/dist/e2e

# Unpacks the archive into E2E_BINS unless it is there, and holds it to its
# checksums and to this worker's architecture.
e2e-lane-unpack: ## Unpack and verify the e2e archive into E2E_BINS and its TypeScript packages into the checkout
	@set -eu; \
	case "$(E2E_BINS)" in /*) ;; *) echo "e2e-lane-unpack: E2E_BINS=$(E2E_BINS) is not an absolute path"; exit 1 ;; esac; \
	if [ ! -f "$(E2E_BINS)/BUILD" ]; then \
		test -f $(E2E_ARCHIVE) || { echo "e2e-lane-unpack: neither $(E2E_BINS)/BUILD nor $(E2E_ARCHIVE) exists; download the archive artifact first"; exit 1; }; \
		mkdir -p "$(E2E_BINS)" && tar --zstd -xf $(E2E_ARCHIVE) $(if $(E2E_SKIP),--exclude=./$(E2E_SKIP) )-C "$(E2E_BINS)"; \
	fi; \
	( cd "$(E2E_BINS)" && $(if $(E2E_SKIP),grep -v '  \./$(E2E_SKIP)/' SHA256SUMS | sha256sum -c --quiet -,sha256sum -c --quiet SHA256SUMS) ) || { echo "e2e-lane-unpack: the archive does not match its SHA256SUMS"; exit 1; }; \
	arch=$$(sed -n 's/^arch=//p' "$(E2E_BINS)/BUILD"); \
	test "$$arch" = "$$(uname -m)" || { echo "e2e-lane-unpack: the archive was built on $$arch and this worker is $$(uname -m)"; exit 1; }; \
	tar -xf "$(E2E_BINS)/ts.tar"

# The sdk-call guard self-tests are marked old here: ci-e2e-lane-0 runs them
# once for the pipeline, and ci-e2e-join needs that lane.
# One lane against the unpacked archive. It links the prebuilt files where the
# test executables expect them, runs the lane under a deadline and tars what the
# joiner needs whether the lane passed or not. A lane that compiled anything is
# red: the files of the restored cache's `.fingerprint` directory are the same
# after the run as before it.
ci-e2e-lane: e2e-lane-unpack ## Run one archive e2e lane (E2E_LANE_INDEX=0|1|2|3) from the unpacked archive; the lane compiles nothing
	@set -eu; \
	test -n "$(E2E_TARGETS)" || { echo "ci-e2e-lane: E2E_LANE_INDEX=$(E2E_LANE_INDEX) names no archive lane; use 0, 1, 2 or 3"; exit 1; }; \
	field() { sed -n "s/^$$1=//p" "$(E2E_BINS)/BUILD"; }; \
	root=$$(field root); target=$$(field target); \
	echo "ci-e2e-lane: lane $(E2E_LANE) ($(E2E_LANE_INDEX)); archive commit $$(field commit), $$(field rustc), built in $$root"; \
	if [ "$$root" != "$$PWD" ]; then \
		if [ -e "$$root" ] && [ ! -L "$$root" ]; then echo "ci-e2e-lane: $$root exists and is not a link; the test executables carry it as their source path"; exit 1; fi; \
		mkdir -p "$$(dirname "$$root")" && ln -sfn "$$PWD" "$$root" || { echo "ci-e2e-lane: cannot link $$root to $$PWD"; exit 1; }; \
	fi; \
	mkdir -p "$$target/debug"; \
	for f in "$(E2E_BINS)"/bin/* "$(E2E_BINS)"/lib/*; do ln -sf "$$f" "$$target/debug/"; done; \
	rm -rf target/e2e-lane-out target/e2e-lane-$(E2E_LANE_INDEX).tar.gz; \
	mkdir -p target/e2e-lane-out; \
	dump() { \
		echo "== e2e-lane: processes"; ps -eo pid,etimes,rss,args --forest 2>/dev/null | head -n 200 || true; \
		echo "== e2e-lane: fixture log tail"; tail -n 60 $(SDK_CALL_FIXTURE_LOG) 2>/dev/null || true; \
		echo "== e2e-lane: memory"; cat /sys/fs/cgroup/memory.peak /sys/fs/cgroup/memory.events 2>/dev/null || true; \
	}; \
	fingerprints() { \
		if [ -d "$(E2E_CARGO_TARGET)/debug/.fingerprint" ]; then \
			find "$(E2E_CARGO_TARGET)/debug/.fingerprint" -type f -printf '%p %s %T@\n' | LC_ALL=C sort | sha256sum; \
		else echo none; fi; \
	}; \
	before=$$(fingerprints); \
	status=0; start=$$(date +%s); \
	$(if $(E2E_DEADLINE),timeout -k 30 $(E2E_DEADLINE) )$(MAKE) --no-print-directory -k -o sdk-call-guard $(E2E_TARGETS) || status=$$?; \
	end=$$(date +%s); \
	if [ $$status = 124 ] && [ -n "$(E2E_DEADLINE)" ]; then echo "ci-e2e-lane: lane $(E2E_LANE) passed its $(E2E_DEADLINE)s deadline"; fi; \
	if [ $$status != 0 ]; then dump; fi; \
	if [ "$$(fingerprints)" != "$$before" ]; then \
		echo "ci-e2e-lane: cargo compiled in lane $(E2E_LANE): the files under $(E2E_CARGO_TARGET)/debug/.fingerprint changed during the run; the archive is missing a binary"; \
		status=1; \
	fi; \
	{ \
		echo "lane=$(E2E_LANE)"; echo "index=$(E2E_LANE_INDEX)"; echo "exit=$$status"; \
		echo "commit=$$(git rev-parse HEAD)"; echo "archive_commit=$$(field commit)"; \
		echo "deadline=$(E2E_DEADLINE)"; echo "start=$$start"; echo "end=$$end"; echo "seconds=$$((end - start))"; \
	} > target/e2e-lane-out/e2e-lane-status-$(E2E_LANE_INDEX); \
	files="e2e-lane-status-$(E2E_LANE_INDEX)"; \
	for f in sdk-goldens sdk-generated sdk-browser-generated sdk-gen-snapshots sdk-gen-wrapper-goldens; do \
		if [ -f target/$$f.tar.gz ]; then cp target/$$f.tar.gz target/e2e-lane-out/; files="$$files $$f.tar.gz"; fi; \
	done; \
	for f in sdk-evidence-ffi sdk-evidence-kotlin sdk-call-evidence-kotlin sdk-call-evidence-typescript sdk-call-evidence-typescript-browser; do \
		if [ -f target/$$f.tar.gz ]; then cp target/$$f.tar.gz target/e2e-lane-out/; fi; \
	done; \
	if [ -f target/e2e-lane-out/sdk-call-evidence-typescript-browser.tar.gz ]; then files="$$files sdk-call-evidence-typescript-browser.tar.gz"; fi; \
	tar -czf target/e2e-lane-$(E2E_LANE_INDEX).tar.gz -C target/e2e-lane-out $$files; \
	exit $$status

# The one place the lanes meet. A lane that is missing or red, or that ran on
# a different commit from this checkout, is named and fails the job; lane 0's
# recorded goldens and generated suites and lane 3's recorded browser lockfile are
# unpacked over the checkout and held to the committed state.
ci-e2e-join: ## Check every lane's result and hold the recorded goldens to the committed state
	@set -u; failed=0; head=$$(git rev-parse HEAD); \
	for n in $(E2E_LANE_INDICES); do \
		tarball=$(E2E_JOIN_DIR)/e2e-lane-$$n.tar.gz; \
		if [ ! -f $$tarball ]; then \
			if [ "$$n" = 0 ]; then echo "ci-e2e-join: lane 0 (rust) is red: it wrote no $$tarball, so it failed before the lane ran; its own job log has the failing step"; \
			else echo "ci-e2e-join: lane $$n has no $$tarball"; fi; \
			failed=1; continue; \
		fi; \
		mkdir -p $(E2E_JOIN_DIR)/$$n; \
		tar -xzf $$tarball -C $(E2E_JOIN_DIR)/$$n || { echo "ci-e2e-join: lane $$n: $$tarball does not unpack"; failed=1; continue; }; \
		status=$(E2E_JOIN_DIR)/$$n/e2e-lane-status-$$n; \
		if [ ! -f $$status ]; then echo "ci-e2e-join: lane $$n has no status file"; failed=1; continue; fi; \
		lane=$$(sed -n 's/^lane=//p' $$status); code=$$(sed -n 's/^exit=//p' $$status); \
		commit=$$(sed -n 's/^commit=//p' $$status); seconds=$$(sed -n 's/^seconds=//p' $$status); \
		echo "ci-e2e-join: lane $$n ($$lane): exit $$code in $${seconds}s on $$commit"; \
		if [ "$$code" != 0 ]; then echo "ci-e2e-join: lane $$n ($$lane) is red"; failed=1; fi; \
		if [ "$$commit" != "$$head" ]; then echo "ci-e2e-join: lane $$n ($$lane) ran on $$commit, not on $$head"; failed=1; fi; \
	done; \
	zero=$(E2E_JOIN_DIR)/0; \
	for f in sdk-goldens sdk-generated; do \
		if [ -f $$zero/$$f.tar.gz ]; then tar -xzf $$zero/$$f.tar.gz -C $(SDK_CALL_ROOT) || failed=1; fi; \
	done; \
	if [ -f $$zero/sdk-browser-generated.tar.gz ]; then mkdir -p $(SDK_BROWSER_ROOT) && tar -xzf $$zero/sdk-browser-generated.tar.gz -C $(SDK_BROWSER_ROOT) || failed=1; fi; \
	if [ -f $$zero/sdk-gen-snapshots.tar.gz ]; then tar -xzf $$zero/sdk-gen-snapshots.tar.gz -C $(SDK_GEN_FIXTURES) || failed=1; fi; \
	if [ -f $$zero/sdk-gen-wrapper-goldens.tar.gz ]; then tar -xzf $$zero/sdk-gen-wrapper-goldens.tar.gz -C $(SDK_GEN_WRAPPER_FIXTURES) || failed=1; fi; \
	browser=$(E2E_JOIN_DIR)/3/sdk-call-evidence-typescript-browser.tar.gz; \
	if [ -f $$browser ]; then tar -xzf $$browser -C $(SDK_BROWSER_ROOT)/typescript ./package-lock.json || { echo "ci-e2e-join: lane 3: $$browser holds no package-lock.json"; failed=1; }; \
	else echo "ci-e2e-join: lane 3 recorded no browser lane lockfile: $$browser is missing"; failed=1; fi; \
	$(MAKE) --no-print-directory sdk-call-tracked-guard || failed=1; \
	exit $$failed
