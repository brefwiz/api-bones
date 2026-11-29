# SPDX-License-Identifier: MIT
# Build the kotlin and typescript lanes' files once, run one language per job.
#
# `ci-e2e-prebuild` compiles each binary and library those lanes use into
# dist/e2e, with a checksum list, and packs it into
# dist/e2e-test-bins.tar.zst. `ci-e2e-lane E2E_LANE_INDEX=<n>` (n = 1, 2)
# unpacks it and compiles nothing: it verifies the archive, runs the lane that
# index names and tars the result as target/e2e-lane-<n>.tar.gz. The rust lane
# (index 0) is `ci-e2e-lane-0`: it compiles and runs its own cargo tests, as
# literal `cargo test` lines against warm caches, and seals its tarball with
# `e2e-lane-seal` once they all pass. `ci-e2e-join` reads the tarballs back and
# names every lane that is missing or red.
#
#   index  lane        work
#   0      rust        sdk-call-record, the Gherkin contracts, the ffi lane
#   1      kotlin      the Kotlin lane and the Kotlin sdk-call proof
#   2      typescript  the TypeScript sdk-call proof
#
# With E2E_BINS set, the variables below name the prebuilt files and the build
# lines of the lane recipes turn into no-ops; unset, they are the cargo
# invocations a local run uses.

E2E_BINS ?=
ifneq ($(filter ci-e2e-lane,$(MAKECMDGOALS)),)
E2E_BINS := $(or $(E2E_BINS),$(CURDIR)/dist/e2e)
endif

E2E_OUT := dist/e2e
E2E_ARCHIVE := dist/e2e-test-bins.tar.zst
E2E_JOIN_DIR ?= dist/join
E2E_LANE_INDEX ?=

E2E_LANE_NAME_0 := rust
E2E_LANE_NAME_1 := kotlin
E2E_LANE_NAME_2 := typescript
E2E_LANES := $(E2E_LANE_NAME_0) $(E2E_LANE_NAME_1) $(E2E_LANE_NAME_2)
E2E_LANE_INDICES := 0 1 2

E2E_LANE_TARGETS_kotlin := e2e-lane-kotlin sdk-call-kotlin
E2E_LANE_TARGETS_typescript := sdk-call-typescript
# Seconds. A lane that passes its ceiling is killed and dumped. The rust lane
# runs under its job's own limit. The deadline of a lane, with the 30 s the kill
# waits, is under the ceiling of its job, so the status and the evidence are
# uploaded when the lane overruns.
E2E_LANE_DEADLINE_kotlin ?= 1800
E2E_LANE_DEADLINE_typescript ?= 540

E2E_LANE = $(E2E_LANE_NAME_$(E2E_LANE_INDEX))
E2E_DEADLINE = $(E2E_LANE_DEADLINE_$(E2E_LANE))
E2E_TARGETS = $(E2E_LANE_TARGETS_$(E2E_LANE))
E2E_CARGO_TARGET = $(abspath $(or $(CARGO_TARGET_DIR),target))
# Fixed by the first make of a lane run and inherited by its sub-makes, so the
# seal measures from the start of the lane.
E2E_LANE_START ?=
E2E_LANE_START := $(or $(E2E_LANE_START),$(shell date +%s))
export E2E_LANE_START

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
else
SDK_GEN = cargo run --locked -q -p api-bones-sdk-gen --
SDK_CALL_GEN = cargo run --locked -q -p api-bones-sdk-call-gen --
UNIFFI_BINDGEN = cargo run --locked -q -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen --
SDK_LANE_FFI = cargo run --locked -p $(LANE_CRATE) --features testkit --bin sdk-lane-ffi
TEST_SERVICE_L2_LIB = $(E2E_CARGO_TARGET)/debug/libapi_bones_test_service_l2.$(FFI_LIB_EXT)
E2E_LANE_LIB = $(E2E_CARGO_TARGET)/debug/libapi_bones_sdk_lane.$(FFI_LIB_EXT)
E2E_COMPILE_SKIP =
endif

.PHONY: ci-e2e-prebuild ci-e2e-lane ci-e2e-lane-0 ci-e2e-lane-1 ci-e2e-lane-2 e2e-lane-clean e2e-lane-seal ci-e2e-join e2e-doctest-stream

# nextest runs no doctests, and a doctest compiles at run time, so this is the
# one test the archive cannot carry. The rotating client refuses a response
# type without stream control at compile time and a compile_fail example on
# rotating_stream proves it.
e2e-doctest-stream: export CARGO_PROFILE_DEV_DEBUG := 0
e2e-doctest-stream: export CARGO_PROFILE_TEST_DEBUG := 0
e2e-doctest-stream: ## Run the stream crate's doctests (compiles; the prebuild job runs it)
	cargo test --locked --doc --no-fail-fast -p api-bones-stream --all-features

# The shell helpers of the prebuild. stage_bin and stage_lib build one target
# and copy its file.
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
}
endef

# Every binary and library the kotlin and typescript lanes use, built with the
# feature graphs the lane recipes used, in one archive. The TypeScript packages
# ci-sdk-autogenerate wrote (untracked or rewritten files only, links kept)
# travel with it, so no lane runs npm.
ci-e2e-prebuild: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-prebuild: export CARGO_PROFILE_TEST_DEBUG := 0
ci-e2e-prebuild: ci-sdk-autogenerate ## Build every e2e binary and library the kotlin and typescript lanes use once and pack them with checksums
	@test -z "$(E2E_BINS)" || { echo "ci-e2e-prebuild: E2E_BINS is set; the prebuild is the step that compiles"; exit 1; }
	@test "$$(uname -m)" = x86_64 || { echo "ci-e2e-prebuild: this worker is $$(uname -m); the Kotlin package carries the linux-x86-64 library, so the archive is built on x86_64"; exit 1; }
	@command -v jq >/dev/null && command -v zstd >/dev/null || { echo "ci-e2e-prebuild: jq and zstd are required"; exit 1; }
	rm -rf $(E2E_OUT) $(E2E_ARCHIVE)
	mkdir -p $(E2E_OUT)/bin $(E2E_OUT)/lib
	@set -eu; \
	$(E2E_STAGE_PRELUDE); \
	stage_bin sdk-call-fixture -p api-bones-sdk-call-fixture --bin sdk-call-fixture; \
	stage_bin sdk-lane-ffi -p $(LANE_CRATE) --features testkit --bin sdk-lane-ffi; \
	stage_bin uniffi-bindgen -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen; \
	stage_bin api-bones-sdk-gen -p api-bones-sdk-gen; \
	stage_bin api-bones-sdk-call-gen -p api-bones-sdk-call-gen; \
	stage_lib libapi_bones_sdk_lane -p $(LANE_CRATE) --features testkit --lib; \
	stage_lib libapi_bones_test_service_l2 -p api-bones-test-service-l2 --features uniffi,sdk-all;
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
	du -sh "$$out" "$$out/bin" "$$out/lib" "$$out/ts.tar"; \
	tar --zstd -cf $(E2E_ARCHIVE) -C "$$out" .; \
	du -sh $(E2E_ARCHIVE)

# The rust lane. It compiles and runs its own cargo tests, so a failing run
# stops before the seal and writes no tarball; the joiner names that lane red.
# A restored target/ cache may hold a tarball an earlier run sealed; the lane
# drops those first, so a lane that fails before its seal uploads none. The
# prerequisites run in the order written (the CI make runs without -j).
# Debug info off, as the prebuild builds, so the lane's rustc arguments match
# the prebuilt dependency artifacts.
ci-e2e-lane-0: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-lane-0: export CARGO_PROFILE_TEST_DEBUG := 0
ci-e2e-lane-0: e2e-lane-clean ci-sdk-autogenerate e2e-lane-rust ## The rust e2e lane (compiles its own tests); seals its tarball when every run passed
	$(MAKE) --no-print-directory e2e-lane-seal E2E_LANE_INDEX=0

e2e-lane-clean:
	rm -rf target/e2e-lane-out target/e2e-lane-0.tar.gz target/sdk-goldens.tar.gz target/sdk-generated.tar.gz target/sdk-gen-snapshots.tar.gz target/sdk-evidence-*.tar.gz target/sdk-call-evidence-*.tar.gz

# The evidence tail of a lane: the status file, the recorded goldens, generated
# suites and snapshots, and the lane's tarball.
e2e-lane-seal:
	@set -eu; \
	test -n "$(E2E_LANE)" || { echo "e2e-lane-seal: E2E_LANE_INDEX=$(E2E_LANE_INDEX) names no lane"; exit 1; }; \
	mkdir -p target/e2e-lane-out; rm -f target/e2e-lane-$(E2E_LANE_INDEX).tar.gz; \
	end=$$(date +%s); \
	{ \
		echo "lane=$(E2E_LANE)"; echo "index=$(E2E_LANE_INDEX)"; echo "exit=0"; \
		echo "commit=$$(git rev-parse HEAD)"; \
		echo "start=$(E2E_LANE_START)"; echo "end=$$end"; echo "seconds=$$((end - $(E2E_LANE_START)))"; \
	} > target/e2e-lane-out/e2e-lane-status-$(E2E_LANE_INDEX); \
	files="e2e-lane-status-$(E2E_LANE_INDEX)"; \
	for f in sdk-goldens sdk-generated sdk-gen-snapshots; do \
		if [ -f target/$$f.tar.gz ]; then cp target/$$f.tar.gz target/e2e-lane-out/; files="$$files $$f.tar.gz"; fi; \
	done; \
	for f in sdk-evidence-ffi sdk-evidence-kotlin sdk-call-evidence-kotlin sdk-call-evidence-typescript; do \
		if [ -f target/$$f.tar.gz ]; then cp target/$$f.tar.gz target/e2e-lane-out/; fi; \
	done; \
	tar -czf target/e2e-lane-$(E2E_LANE_INDEX).tar.gz -C target/e2e-lane-out $$files

# The archive lanes: the same wrapper, one index each.
ci-e2e-lane-1: ## The kotlin e2e lane, from the unpacked archive
	$(MAKE) ci-e2e-lane E2E_LANE_INDEX=1 E2E_BINS=$(CURDIR)/dist/e2e

ci-e2e-lane-2: ## The typescript e2e lane, from the unpacked archive
	$(MAKE) ci-e2e-lane E2E_LANE_INDEX=2 E2E_BINS=$(CURDIR)/dist/e2e

# One lane against the unpacked archive. It checks the archive, links the
# prebuilt files where the test executables expect them, runs the lane under a
# deadline and tars what the joiner needs whether the lane passed or not. A
# lane that compiled anything is red: the files of the restored cache's
# `.fingerprint` directory are the same after the run as before it.
ci-e2e-lane: ## Run one archive e2e lane (E2E_LANE_INDEX=1|2) from the unpacked archive; compiles nothing
	@set -eu; \
	test -n "$(E2E_TARGETS)" || { echo "ci-e2e-lane: E2E_LANE_INDEX=$(E2E_LANE_INDEX) names no archive lane; use 1 or 2 (index 0 is ci-e2e-lane-0)"; exit 1; }; \
	case "$(E2E_BINS)" in /*) ;; *) echo "ci-e2e-lane: E2E_BINS=$(E2E_BINS) is not an absolute path"; exit 1 ;; esac; \
	if [ ! -f "$(E2E_BINS)/BUILD" ]; then \
		test -f $(E2E_ARCHIVE) || { echo "ci-e2e-lane: neither $(E2E_BINS)/BUILD nor $(E2E_ARCHIVE) exists; download the archive artifact first"; exit 1; }; \
		mkdir -p "$(E2E_BINS)" && tar --zstd -xf $(E2E_ARCHIVE) -C "$(E2E_BINS)"; \
	fi; \
	( cd "$(E2E_BINS)" && sha256sum -c --quiet SHA256SUMS ) || { echo "ci-e2e-lane: the archive does not match its SHA256SUMS"; exit 1; }; \
	field() { sed -n "s/^$$1=//p" "$(E2E_BINS)/BUILD"; }; \
	test "$$(field arch)" = "$$(uname -m)" || { echo "ci-e2e-lane: the archive was built on $$(field arch) and this worker is $$(uname -m)"; exit 1; }; \
	root=$$(field root); target=$$(field target); \
	echo "ci-e2e-lane: lane $(E2E_LANE) ($(E2E_LANE_INDEX)); archive commit $$(field commit), $$(field rustc), built in $$root"; \
	if [ "$$root" != "$$PWD" ]; then \
		if [ -e "$$root" ] && [ ! -L "$$root" ]; then echo "ci-e2e-lane: $$root exists and is not a link; the test executables carry it as their source path"; exit 1; fi; \
		mkdir -p "$$(dirname "$$root")" && ln -sfn "$$PWD" "$$root" || { echo "ci-e2e-lane: cannot link $$root to $$PWD"; exit 1; }; \
	fi; \
	mkdir -p "$$target/debug"; \
	for f in "$(E2E_BINS)"/bin/* "$(E2E_BINS)"/lib/*; do ln -sf "$$f" "$$target/debug/"; done; \
	tar -xf "$(E2E_BINS)/ts.tar"; \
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
	timeout -k 30 $(E2E_DEADLINE) $(MAKE) --no-print-directory -k $(E2E_TARGETS) || status=$$?; \
	end=$$(date +%s); \
	if [ $$status = 124 ]; then echo "ci-e2e-lane: lane $(E2E_LANE) passed its $(E2E_DEADLINE)s deadline"; fi; \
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
	for f in sdk-goldens sdk-generated sdk-gen-snapshots; do \
		if [ -f target/$$f.tar.gz ]; then cp target/$$f.tar.gz target/e2e-lane-out/; files="$$files $$f.tar.gz"; fi; \
	done; \
	for f in sdk-evidence-ffi sdk-evidence-kotlin sdk-call-evidence-kotlin sdk-call-evidence-typescript; do \
		if [ -f target/$$f.tar.gz ]; then cp target/$$f.tar.gz target/e2e-lane-out/; fi; \
	done; \
	tar -czf target/e2e-lane-$(E2E_LANE_INDEX).tar.gz -C target/e2e-lane-out $$files; \
	exit $$status

# The one place the lanes meet. A lane that is missing or red, or that ran on
# a different commit from this checkout, is named and fails the job; lane 0's
# recorded goldens and generated suites are unpacked over the checkout and held
# to the committed state.
ci-e2e-join: ## Check every lane's result and hold the recorded goldens to the committed state
	@set -u; failed=0; head=$$(git rev-parse HEAD); \
	for n in $(E2E_LANE_INDICES); do \
		tarball=$(E2E_JOIN_DIR)/e2e-lane-$$n.tar.gz; \
		if [ ! -f $$tarball ]; then \
			if [ "$$n" = 0 ]; then echo "ci-e2e-join: lane 0 (rust) is red: it wrote no $$tarball, so it failed before its seal; its own job log has the failing run"; \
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
	if [ -f $$zero/sdk-gen-snapshots.tar.gz ]; then tar -xzf $$zero/sdk-gen-snapshots.tar.gz -C $(SDK_GEN_FIXTURES) || failed=1; fi; \
	$(MAKE) --no-print-directory sdk-call-tracked-guard || failed=1; \
	exit $$failed
