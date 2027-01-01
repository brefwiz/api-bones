# Makefile for api-bones

.PHONY: help fmt ci-format ci-lint ci-no-std ci-wasm ci-wasm-test ci-node-exchange-test ci-ffi-golden ci-e2e-ffi-lane ci-e2e-kotlin-lane ci-e2e-typescript-lane ci-test ci-e2e-rust e2e-contract-rust e2e-lane-rust e2e-lane-kotlin ci-coverage \
	ci-sdk-publish-rust-dry-run ci-sdk-publish-typescript-dry-run ci-audit ci-deny build clean \
	proto-lint proto-breaking ci-release-readiness spec-check \
	ci-build-check library-darwin-tree-check sdk-e2e-check sdk-e2e-prebuild sc-001-check ci-doc \
	lockfile ci-lockfile-diff ci-sdk-api-surface-generate sdk-api-surface

.DEFAULT_GOAL := help

# Optional: path to a local advisory-db clone (used by ci-audit).
# CI may pass ADVISORY_DB=<path> to use a local advisory-db clone.
ADVISORY_DB ?=

# Proto codegen reruns on a content hash of its inputs. build/brefwiz-codegen.mk
# is vendored byte-for-byte and never edited here. The step lane's build.rs
# generates from its own proto and from the bones protos it imports.
CODEGEN_INPUTS := tests/l2/proto tests/rust/proto tests/shared/proto tests/wasm-server/proto api-bones-protos/proto tools/wasm-size-probe/tests/fixtures/proto tests/emitter-catalogs/catalogs

include build/brefwiz-codegen.mk

# Coverage runs as an archive build, a run and a report (CDS jobs
# coverage-build and coverage). Both fragments are vendored byte-for-byte and
# never edited here; ci-workflows revendor-build-fragments.py refreshes them.
# The two cucumber lanes are harness = false, which nextest cannot enumerate,
# so they stay out of the archive; the e2e-prebuild job builds them once, except
# the sdk-call contract package, which gate-e2e-0 compiles, and the
# gate-e2e-<n> jobs run them (mk/e2e-fanout.mk).
# The lane crate holds the same steps behind a lane harness; its runs are the
# ci-e2e-ffi-lane and ci-e2e-kotlin-lane targets, which the rust and kotlin lanes chain. Its
# unit tests (the reference dispatcher, the runner contract) are ordinary lib
# tests and stay in the archive; the steps it includes are test code, which
# cargo-llvm-cov leaves out of the report for sitting under `tests/`.
COVERAGE_EXCLUDE := api-bones-contract-rust api-bones-sdk-call-contract-rust api-bones-internal-bdd api-bones-library-roots api-bones-wasm-test-server api-bones-test-service-l2 api-bones-test-service-opener
COVERAGE_ALL_FEATURES := true
COVERAGE_FAIL_UNDER_LINES := 96
COVERAGE_FAIL_UNDER_FUNCTIONS := 96
# The binding generator's entry point is one call into uniffi's own main and
# is built only with the bindgen-cli feature.
COVERAGE_IGNORE_REGEX := api-bones-sdk-ffi/src/bin/

include build/brefwiz-coverage-common.mk
include build/brefwiz-coverage-split.mk

# A failed instrumented compile names the rustc unit that exited non-zero.
ci-coverage-archive: export CARGO_TERM_VERBOSE := true

# The release guard of the lane harness; it adds itself to ci-ffi-golden.
include mk/testkit-guard.mk

# The e2e prebuild, the per-language lanes and their join; its tool variables
# are read by the lane recipes below and by mk/sdk-call.mk.
include mk/e2e-fanout.mk

# The proof of each target of the sdk-call surface and the nightly mutation canary.
include mk/sdk-call.mk

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-15s\033[0m %s\n", $$1, $$2}'

fmt: ## Format code
	cargo fmt --all

ci-format: ## Check formatting (CI)
	cargo fmt --all -- --check

ci-lint: ci-no-std ci-wasm library-darwin-tree-check ## Run Clippy (CI — zero warnings), build every no_std feature set and the wasm32 crates, and gate the macOS dependency trees
	# Clippy runs with --all-features, which turns std on: a no_std-only break
	# never reaches it. ci-no-std builds those feature sets, and nothing else in
	# CI does. The same holds for wasm32: clippy runs on the host target, so
	# ci-wasm is what compiles the crates for the browser.
	# Without --all-features, where tls-native-roots would win, so the bundled
	# webpki root source compiles in each library crate.
	cargo check --locked --keep-going -p api-bones-sdk -p api-bones-batch -p api-bones-page
	: 'A failing run prints its diagnostic lines again last, where a log tail reads them.'
	@log=$$(mktemp); \
	if cargo clippy --locked --keep-going --workspace --all-targets --all-features --no-deps -- -D warnings >"$$log" 2>&1; then \
		cat "$$log"; rm -f "$$log"; \
	else \
		rc=$$?; cat "$$log"; \
		echo "==> ci-lint: clippy exited $$rc; its diagnostic lines:" >&2; \
		grep -aE 'error|panicked|--> ' "$$log" | grep -av 'sccache-wrapper' | tail -n 120 >&2; \
		rm -f "$$log"; exit $$rc; \
	fi

ci-doc: ## Check documentation builds with no broken intra-doc links (CI)
	# Nothing else in this repo compiles documentation: ci-lint is clippy, which
	# never evaluates rustdoc lints. Broken intra-doc links therefore accumulated
	# invisibly until the rustdoc JSON emit in the test job started failing on
	# them — and because rustdoc aborts at the first crate that fails, they
	# surfaced one crate per CI round. This checks the whole workspace at once.
	RUSTDOCFLAGS="-D warnings" cargo doc --locked --keep-going --workspace --all-features --no-deps

ci-no-std: ## Verify no_std compilation (core-only, alloc, alloc+serde regression guard for issue 80)
	cargo check --locked --keep-going --no-default-features
	cargo check --locked --keep-going --no-default-features --features alloc
	cargo check --locked --keep-going --no-default-features --features alloc,serde

ci-wasm: ## Build the runtime seam, the browser transport and the crates on them for wasm32-unknown-unknown (CI)
	cargo build --locked --keep-going --target wasm32-unknown-unknown -p api-bones-rt -p api-bones-transport -p api-bones-stream -p api-bones-page -p api-bones-batch -p api-bones-sdk --features wasm
	cargo build --locked --keep-going --target wasm32-unknown-unknown -p api-bones-connect-l2 --features wasm,sdk-all

# Starts the native Connect server (tests/wasm-server) the wasm suites call and
# stops it, by the pid it recorded, when the recipe's shell exits. The server
# writes its base URL to the address file once it listens; the suites read it
# from API_BONES_TEST_SERVER.
define start_wasm_test_server
set -eu; \
dir=$$(mktemp -d); \
"$${CARGO_TARGET_DIR:-target}/debug/api-bones-wasm-test-server" --addr-file "$$dir/addr" & \
pid=$$!; \
trap 'kill $$pid 2>/dev/null || true; rm -rf "$$dir"' EXIT; \
tries=0; \
while [ ! -s "$$dir/addr" ]; do \
	kill -0 $$pid 2>/dev/null || { echo "api-bones-wasm-test-server exited before it listened" >&2; exit 1; }; \
	tries=$$((tries + 1)); \
	[ $$tries -le 300 ] || { echo "api-bones-wasm-test-server did not write $$dir/addr within 30 s" >&2; exit 1; }; \
	sleep 0.1; \
done; \
API_BONES_TEST_SERVER=$$(cat "$$dir/addr"); \
export API_BONES_TEST_SERVER;
endef

ci-wasm-test: ## Run the api-bones-rt, fetch-transport and SDK wasm-bindgen-test suites in Node (CI)
	# The runner is wasm-bindgen-test-runner from the CI image, which executes
	# the module under Node when no browser is requested.
	cargo build --locked --keep-going -p api-bones-wasm-test-server
	$(start_wasm_test_server) \
	CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner cargo test --locked --target wasm32-unknown-unknown -p api-bones-rt --test wasm && \
	CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner cargo test --locked --target wasm32-unknown-unknown -p api-bones-transport --test fetch_wasm && \
	CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner cargo test --locked --target wasm32-unknown-unknown -p api-bones-transport --features operator-wasm --lib && \
	CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner cargo test --locked --target wasm32-unknown-unknown -p api-bones-sdk --features wasm --test call_wasm && \
	CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner cargo test --locked --target wasm32-unknown-unknown -p api-bones-sdk --features wasm,testkit --test call_wasm -- relay::

ci-node-exchange-test: ## Run the Node-exchange wasm-bindgen-test suite against Postgres (CI)
	@date -u '+ts-stage %FT%TZ ci-node-exchange-test'
	cargo build --locked --keep-going -p api-bones-wasm-test-server
	# The SQL cases run the runtime's own Node exchange, against the Postgres
	# server DATABASE_URL names. The runner exits 0 when a test never settles, so
	# only the summary line proves the suite ran to its end.
	cd api-bones-i18n-ts && npm ci --ignore-scripts --no-audit --no-fund && npm run build
	cd api-bones-sdk-runtime-ts && npm ci --ignore-scripts --no-audit --no-fund && \
		npx tsc src/node-exchange.ts --outDir dist --module nodenext --target es2022 --types node --skipLibCheck
	$(start_wasm_test_server) \
	export API_BONES_NODE_EXCHANGE="$(CURDIR)/api-bones-sdk-runtime-ts/dist/node-exchange.js"; \
	{ status=0; CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner cargo test --locked --target wasm32-unknown-unknown -p api-bones-transport --features node-exchange,testkit,operator-credential --test node_wasm -- --nocapture 2>&1 || status=$$?; echo "ci-node-exchange-test: cargo test and its runner exited with status $$status"; [ "$$status" = 0 ] || : >"$$dir/failed"; } | tee "$$dir/out"; \
	mkdir -p "$(CURDIR)/target" && cp "$$dir/out" "$(CURDIR)/target/ci-node-exchange-test.log"; \
	grep -q '^test result: ok\.' "$$dir/out" || { echo "ci-node-exchange-test: no 'test result: ok' line, a test failed or the runner exited before every test finished" >&2; exit 1; }; \
	[ ! -e "$$dir/failed" ]

# The uniffi binding of the test service, generated from the built library and
# compared with the tracked goldens, one directory per language. A golden that
# is missing or differs fails the target; the generated output stays in
# target/ffi-golden/<language> and the drift diff is printed, capped.
# The binding declares no record and no enum but the error enum `FfiError`,
# the record `FfiCallCtx` and the scaffolding uniffi emits around them; the
# record's members are an allowlist, any other member fails. No declaration,
# parameter and constructor included, names a root, certificate, pin, verifier,
# TLS or insecure switch.
FFI_LIB_EXT := $(if $(filter Darwin,$(shell uname -s)),dylib,so)
FFI_LANGUAGES := kotlin swift python
FFI_GOLDEN_ROOT := tests/testdata/ffi
FFI_OUT_ROOT := target/ffi-golden
# Words an identifier of the binding must never contain (camelCase and
# snake_case identifiers are split into words first).
FFI_FORBIDDEN_WORDS := root|roots|cert|certs|certificate|certificates|pin|pins|pinned|verif|verifier|verify|verification|tls|insecure
# The lines that declare something, per language: functions, parameters and
# constructors included.
FFI_DECL_kotlin := (^|[[:space:]])(fun|constructor|class|interface|object|val|var)([[:space:]]|\()
FFI_DECL_swift := (^|[[:space:]])(func|init|struct|enum|class|protocol|case|var|let)([[:space:]]|\()
FFI_DECL_python := ^[[:space:]]*(def|class)[[:space:]]
# The declarations of a record or an enum, per language, with the one name
# that is allowed.
FFI_TYPES_kotlin := ^[[:space:]]*(public |internal )?(data|enum) class +[A-Za-z0-9_]+
FFI_TYPES_swift := ^[[:space:]]*public (struct|enum) +[A-Za-z0-9_]+
# A python record is `@dataclass` over `class X:`; the scan joins the decorator
# to its class line before matching. An error or data enum is `class X(Exception)`
# or `class X:  # type: ignore`, a flat enum `class X(enum.Enum)`.
FFI_TYPES_python := ^@dataclass(\([^)]*\))? +class +[A-Za-z0-9_]+|^class +[A-Za-z0-9_]+(\((_UniffiRecord|Exception|enum\.Enum|enum\.IntEnum)\)|:  \# type: ignore)|^    class +[A-Za-z0-9_]+\([A-Za-z0-9_]+\)
FFI_ALLOWED_TYPES := FfiError
# The one record the binding carries: what a host says about one call. Its
# members are an allowlist, so it cannot grow one: a member that is not named
# here fails, whatever it is called. Spelled per language.
# baggage: the caller's W3C baggage text; the core bounds it and servers never
# authorize on it (SPEC.md 'Baggage pass-through').
FFI_ALLOWED_RECORDS := FfiCallCtx
FFI_RECORD_MEMBERS_kotlin := traceparent|tracestate|prefetch|baggage
FFI_RECORD_MEMBERS_swift := traceparent|tracestate|prefetch|baggage
FFI_RECORD_MEMBERS_python := traceparent|tracestate|prefetch|baggage
# A member declaration inside the record body, and the prefix that precedes its name.
FFI_RECORD_MEMBER_kotlin := (^|[[:space:]])(var|val) +`?[A-Za-z0-9_]+
FFI_RECORD_MEMBER_swift := (^|[[:space:]])(var|let) +[A-Za-z0-9_]+
FFI_RECORD_MEMBER_python := self\.[A-Za-z0-9_]+ =
FFI_RECORD_PREFIX_kotlin := .*(var|val) +`?
FFI_RECORD_PREFIX_swift := .*(var|let) +
FFI_RECORD_PREFIX_python := ^self\.| =$$
FFI_RECORD_kotlin := ((public|internal) )?data class $(FFI_ALLOWED_RECORDS)
FFI_RECORD_swift := public struct +$(FFI_ALLOWED_RECORDS)
FFI_RECORD_python := @dataclass class +$(FFI_ALLOWED_RECORDS)
# The only declarations accepted besides a record or an enum, matched against
# the whole declaration: the error enum itself, the runtime converters
# (`FfiConverter...`), the handle scaffolding (`FfiHandle`, `FfiListCall`, `NoHandle`) and, in
# python, the variants nested under the error's own base `_UniffiTempFfiError`.
# A record, an enum or a variant of any other base never matches.
FFI_SCAFFOLD_kotlin := ((public|internal) )?enum class $(FFI_ALLOWED_TYPES)
FFI_SCAFFOLD_swift := public (struct|enum) +($(FFI_ALLOWED_TYPES)|FfiConverter[A-Za-z0-9_]*|FfiHandle|FfiListCall|NoHandle)
FFI_SCAFFOLD_python := class +($(FFI_ALLOWED_TYPES)|FfiHandle|FfiListCall|NoHandle)\([A-Za-z0-9_.]*\)|class +[A-Za-z0-9_]+\(_UniffiTemp$(FFI_ALLOWED_TYPES)\)|class +$(FFI_ALLOWED_TYPES):  \# type: ignore|class +InternalError\(Exception\)

ci-ffi-golden: ## Generate the uniffi bindings, compare them with the tracked goldens, and assert the core links no uniffi (CI)
	@if cargo tree --locked -p api-bones-sdk -e normal | grep -qi uniffi; then \
		echo "ci-ffi-golden: api-bones-sdk depends on uniffi; the scaffolding belongs to api-bones-sdk-ffi"; \
		exit 1; \
	fi
	cargo build --locked --keep-going -p api-bones-test-service-l2 --features uniffi,sdk-all
	rm -rf $(FFI_OUT_ROOT) $(FFI_OUT_ROOT).tar.gz
	@set -e; \
	lib="$${CARGO_TARGET_DIR:-target}/debug/libapi_bones_test_service_l2.$(FFI_LIB_EXT)"; \
	test -f "$$lib" || { echo "ci-ffi-golden: $$lib was not built"; exit 1; }; \
	for lang in $(FFI_LANGUAGES); do \
		cargo run --locked -q -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen -- \
			generate --library "$$lib" --language "$$lang" --out-dir "$(FFI_OUT_ROOT)/$$lang"; \
		test -n "$$(find "$(FFI_OUT_ROOT)/$$lang" -type f -size +0 2>/dev/null)" || { echo "ci-ffi-golden: no $$lang output"; exit 1; }; \
	done; \
	for f in "$(FFI_OUT_ROOT)"/python/*.py; do \
		{ echo "# SPDX-License-Identifier: MIT"; cat "$$f"; } > "$$f.spdx" && mv "$$f.spdx" "$$f"; \
	done; \
	tar -czf "$(FFI_OUT_ROOT).tar.gz" -C "$(FFI_OUT_ROOT)" . ; \
	status=0; \
	for lang in $(FFI_LANGUAGES); do \
		case "$$lang" in kotlin) decl='$(FFI_DECL_kotlin)'; types='$(FFI_TYPES_kotlin)'; scaffold='$(FFI_SCAFFOLD_kotlin)|$(FFI_RECORD_kotlin)'; rstart='^data class $(FFI_ALLOWED_RECORDS) '; rend='^\)'; mpat='$(FFI_RECORD_MEMBER_kotlin)'; mpre='$(FFI_RECORD_PREFIX_kotlin)'; mallow='$(FFI_RECORD_MEMBERS_kotlin)';; swift) decl='$(FFI_DECL_swift)'; types='$(FFI_TYPES_swift)'; scaffold='$(FFI_SCAFFOLD_swift)|$(FFI_RECORD_swift)'; rstart='^public struct $(FFI_ALLOWED_RECORDS)[: ]'; rend='^\}'; mpat='$(FFI_RECORD_MEMBER_swift)'; mpre='$(FFI_RECORD_PREFIX_swift)'; mallow='$(FFI_RECORD_MEMBERS_swift)';; python) decl='$(FFI_DECL_python)'; types='$(FFI_TYPES_python)'; scaffold='$(FFI_SCAFFOLD_python)|$(FFI_RECORD_python)'; rstart='^class $(FFI_ALLOWED_RECORDS)[(:]'; rend='^[A-Za-z_@]'; mpat='$(FFI_RECORD_MEMBER_python)'; mpre='$(FFI_RECORD_PREFIX_python)'; mallow='$(FFI_RECORD_MEMBERS_python)';; esac; \
		members=$$(grep -rh -A400 -E "$$rstart" $(FFI_OUT_ROOT)/$$lang | awk -v s="$$rstart" -v e="$$rend" 'BEGIN{inb=0;doc=0} inb==0 && $$0 ~ s {inb=1;next} inb==1 && $$0 ~ e {inb=0;next} inb==1 { if ($$0 ~ /\"\"\"/) {n=gsub(/\"\"\"/,"&"); if (n%2==1) doc=!doc; next} if (doc || $$0 ~ /^[[:space:]]*(\*|\/\*|\/\/|#)/) next; print }' | grep -oE "$$mpat" | sed -E "s/($$mpre)//g" | sort -u || true); \
		if [ -z "$$members" ]; then echo "ci-ffi-golden: $$lang $(FFI_ALLOWED_RECORDS) has no member the scan can read"; status=1; fi; \
		extra_members=$$(printf '%s\n' "$$members" | grep -vxE "$$mallow" | grep -v '^$$' || true); \
		if [ -n "$$extra_members" ]; then echo "ci-ffi-golden: $$lang $(FFI_ALLOWED_RECORDS) carries a member outside $$mallow:"; echo "$$extra_members" | head -20; status=1; fi; \
		hits=$$(grep -rhE "$$decl" $(FFI_OUT_ROOT)/$$lang | while IFS= read -r line; do \
			words=$$(printf '%s' "$$line" | sed -E 's/([A-Z]+)([A-Z][a-z])/\1 \2/g; s/([a-z0-9])([A-Z])/\1 \2/g' | tr 'A-Z_' 'a-z '); \
			if printf '%s' "$$words" | grep -qwE "($(FFI_FORBIDDEN_WORDS))"; then printf '%s\n' "$$line"; fi; \
		done); \
		if [ -n "$$hits" ]; then echo "ci-ffi-golden: $$lang declares a transport-trust name:"; echo "$$hits" | head -20; status=1; fi; \
		extra=$$(find $(FFI_OUT_ROOT)/$$lang -type f -exec sed -E -e '/^@dataclass/{' -e N -e 's/\n/ /' -e '}' {} + | grep -hoE "$$types" | sed -E 's/^[[:space:]]*//' | grep -vxE "$$scaffold" || true); \
		if [ -n "$$extra" ]; then echo "ci-ffi-golden: $$lang declares a record or enum besides $(FFI_ALLOWED_TYPES) and $(FFI_ALLOWED_RECORDS):"; echo "$$extra" | head -20; status=1; fi; \
		if [ ! -d "$(FFI_GOLDEN_ROOT)/$$lang" ]; then \
			echo "ci-ffi-golden: no golden at $(FFI_GOLDEN_ROOT)/$$lang; the generated output follows and is in $(FFI_OUT_ROOT)/$$lang"; \
			find "$(FFI_OUT_ROOT)/$$lang" -type f | sort | while IFS= read -r f; do \
				n=$$(wc -l < "$$f"); \
				echo "ci-ffi-golden: BEGIN $$f ($$n lines; first 120 shown, the whole file is in the ffi-golden artifact)"; \
				head -120 "$$f"; \
				echo "ci-ffi-golden: END $$f ($$n lines)"; \
			done; status=1; \
		elif ! diff -ru $(FFI_GOLDEN_ROOT)/$$lang $(FFI_OUT_ROOT)/$$lang > $(FFI_OUT_ROOT)/$$lang.diff 2>&1; then \
			echo "ci-ffi-golden: $$lang differs from $(FFI_GOLDEN_ROOT)/$$lang; generated output is in $(FFI_OUT_ROOT)/$$lang"; \
			head -200 $(FFI_OUT_ROOT)/$$lang.diff; status=1; \
		fi; \
	done; \
	exit $$status

# ─── The sdk-call lanes ──────────────────────────────────────────────────────
# One run of the Rust cucumber steps per lane. The steps are the only test
# logic: a lane carries each call they make to a dispatcher over the lane
# harness, and the census of the run fails when a lane left an export or an
# idiom unexercised. Each lane writes its evidence to
# $(LANE_EVIDENCE)/<lane>/sdk-provenance.jsonl and tars it to
# target/sdk-evidence-<lane>.tar.gz whether the run passed or not, so the CI
# step that uploads it always finds a file.
LANE_CRATE := api-bones-sdk-lane
LANE_FEATURES := tests/sdk-call/features
LANE_DISPATCH := tests/sdk-call/kotlin/LaneDispatch.kt
LANE_WORK := target/sdk-lane
LANE_EVIDENCE := $(or $(BREFWIZ_SDK_EVIDENCE),target/sdk-evidence)
# The ten pinned jars of both Kotlin proofs, baked into the CI image so no job
# contacts a registry. Compiling and running read them by this one directory.
LANE_JARS ?= /opt/jvm-sdk-lane
LANE_CP = $(shell printf '%s:' $(LANE_JARS)/*.jar)
# The SPEC of the wrapper the lane drives: this repo's SPEC.md declares no
# Kotlin package, so the wrapper golden's fixture SPEC names it.
LANE_WRAPPER_SPEC := api-bones-sdk-gen/tests/fixtures/wrapper-kotlin/spec.fixture.md
LANE_DESCRIPTOR := api-bones-test-service-ts/dist/contract.binpb
# Every proto the Kotlin messages are generated from, with its imports.
LANE_PROTO_ROOTS := tests/l2/proto tests/shared/proto api-bones-protos/proto api-bones-sdk-testkit/proto
# One library carries the four uniffi namespaces the Kotlin side loads.
LANE_NAMESPACES := api_bones_test_service_l2 api_bones_sdk_ffi api_bones_sdk_testkit api_bones_sdk_lane
LANE_LIB = $(E2E_LANE_LIB)
# Set LANE_REGENERATE=1 to rewrite $(LANE_DISPATCH) instead of checking it.
LANE_DISPATCH_MODE = $(if $(LANE_REGENERATE),,--check)

ci-e2e-ffi-lane: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-ffi-lane: export CARGO_PROFILE_TEST_DEBUG := 0
ci-e2e-ffi-lane: ## Run the sdk-call steps through the Rust reference dispatcher over the uniffi exports (SDK_LANE=ffi)
	mkdir -p $(LANE_EVIDENCE)/ffi
	@set -u; status=0; \
	SDK_LANE=ffi BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/ffi SDK_LANE_FEATURES="$(CURDIR)/$(LANE_FEATURES)" \
		$(SDK_LANE_FFI) || status=$$?; \
	tar -czf target/sdk-evidence-ffi.tar.gz -C $(LANE_EVIDENCE)/ffi . ; \
	exit $$status

# The lane library is built once, bound to Kotlin in library mode so the one
# directory holds every namespace, wrapped by the generator, and run under
# java with each namespace pointed at that library. The generated dispatch is
# compared with the committed file before anything compiles, so a wrapper that
# moved without it fails here and not in a scenario. Needs the test service's
# contract descriptor, which ci-sdk-autogenerate writes.
ci-e2e-kotlin-lane: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-kotlin-lane: export CARGO_PROFILE_TEST_DEBUG := 0
ci-e2e-kotlin-lane: ## Run the sdk-call steps through the generated Kotlin dispatch over the Kotlin wrapper (SDK_LANE=kotlin)
	@test -f $(LANE_DESCRIPTOR) || { echo "ci-e2e-kotlin-lane: $(LANE_DESCRIPTOR) is missing; ci-sdk-autogenerate writes it"; exit 1; }
	@test "$$(ls $(LANE_JARS)/*.jar 2>/dev/null | wc -l)" = 10 || { echo "ci-e2e-kotlin-lane: $(LANE_JARS) does not hold the ten pinned jars the CI image bakes"; exit 1; }
	rm -rf $(LANE_WORK)/kotlin
	mkdir -p $(LANE_WORK)/kotlin/classes $(LANE_WORK)/kotlin/proto-java $(LANE_WORK)/kotlin/proto-kotlin $(LANE_EVIDENCE)/kotlin
	$(E2E_COMPILE_SKIP) cargo build --locked --keep-going -p $(LANE_CRATE) --features testkit --lib
	$(UNIFFI_BINDGEN) generate --library $(LANE_LIB) --language kotlin --out-dir $(LANE_WORK)/kotlin/bindings
	$(SDK_GEN) wrapper kotlin --crate tests/l2 --spec $(LANE_WRAPPER_SPEC) --descriptor $(LANE_DESCRIPTOR) --bindings $(LANE_WORK)/kotlin/bindings --out $(LANE_WORK)/kotlin/wrapper
	$(SDK_CALL_GEN) lane kotlin $(LANE_DISPATCH_MODE) --crate tests/l2 --descriptor $(LANE_DESCRIPTOR) --methods $(LANE_WORK)/kotlin/wrapper/l2-methods.json --lane-crate tests/sdk-call/lane --out $(LANE_DISPATCH) || { status=$$?; set -- -C $(LANE_EVIDENCE)/kotlin .; if test -f $(LANE_WORK)/kotlin/LaneDispatch.expected.kt; then set -- "$$@" -C $(CURDIR)/$(LANE_WORK)/kotlin LaneDispatch.expected.kt; fi; tar -czf target/sdk-evidence-kotlin.tar.gz "$$@"; exit $$status; }
	protoc $(foreach root,$(LANE_PROTO_ROOTS),-I $(root)) --java_out=$(LANE_WORK)/kotlin/proto-java --kotlin_out=$(LANE_WORK)/kotlin/proto-kotlin $$(find $(LANE_PROTO_ROOTS) -name '*.proto')
	javac -nowarn -cp "$(LANE_CP)" -d $(LANE_WORK)/kotlin/classes $$(find $(LANE_WORK)/kotlin/proto-java -name '*.java')
	JAVA_OPTS=-Xmx3g kotlinc -nowarn -cp "$(LANE_CP)$(LANE_WORK)/kotlin/classes" -d $(LANE_WORK)/kotlin/classes $(LANE_WORK)/kotlin/wrapper/src/main/kotlin $(LANE_WORK)/kotlin/proto-kotlin $(LANE_DISPATCH)
	printf 'features: "%s"\n' "$(CURDIR)/$(LANE_FEATURES)" | protoc $(foreach root,$(LANE_PROTO_ROOTS),-I $(root)) --encode=bones.sdk.testkit.v1.LaneConfig bones/sdk/testkit/v1/lane.proto > $(LANE_WORK)/kotlin/lane.config
	@set -u; status=0; \
	version=$$(sed -n 's/^version = "\(.*\)"/\1/p' $(LANE_WORK)/kotlin/wrapper/build.gradle.kts); \
	SDK_LANE=kotlin BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/kotlin LANE_WRAPPER_VERSION="$$version" LANE_DISPATCH_SHA256="$$(sha256sum $(LANE_DISPATCH) | cut -d' ' -f1)" \
		java -cp "$(LANE_CP)$(LANE_WORK)/kotlin/classes" $(foreach ns,$(LANE_NAMESPACES),-Duniffi.component.$(ns).libraryOverride=$(LANE_LIB)) \
		com.brefwiz.apibones.testservice.lane.LaneDispatchKt $(LANE_WORK)/kotlin/lane.config || status=$$?; \
	tar -czf target/sdk-evidence-kotlin.tar.gz -C $(LANE_EVIDENCE)/kotlin . ; \
	exit $$status

# The TypeScript lane: the generated dispatch (a Node child of the Rust test
# binary) over the wasm wrapper of the test service, which ts-test builds first.
# The dispatch is compared with what the generator writes before anything
# compiles, so a wrapper that moved without it fails here and not in a scenario.
# It is the transport adapter of the Rust testkit and no Cucumber step, so it
# lives beside the step lane: it is compiled from a copy under target/ that holds
# it and its protobuf tree in their relative places. tsc output runs under node
# with the collector exposed; the step lane's package directory supplies
# node_modules.
# A second run drives the literal Rust steps of the host-interface contract over
# the same dispatch, held to that surface alone, with evidence of its own. A
# third runs the test-only contract's steps over it the same way.
LANE_TS := tests/sdk-call/typescript
LANE_TS_PROGRAM := tests/sdk-call/lane-typescript
LANE_TS_DISPATCH := $(LANE_TS_PROGRAM)/LaneDispatch.ts
LANE_TS_SOURCES := $(LANE_WORK)/typescript/src
# Written by the wrapper build ts-test runs before the lane, at the paths they are committed under; tarred with the evidence so a run that moved them delivers them.
LANE_TS_REGENERATED := api-bones-test-service-sdk-ts/l2-methods.json api-bones-test-service-sdk-ts/api-surface.d.ts api-bones-test-service-opener-ts/l2-methods.json api-bones-test-service-opener-ts/api-surface.d.ts
LANE_TS_DIST := $(LANE_WORK)/typescript/dist
LANE_TS_WRAPPER := $(LANE_WORK)/typescript/wrapper
LANE_TS_GENERATED := $(LANE_TS_WRAPPER)/test-only/dist/generated-l2
# Each cargo test of the lane tees its output and exit status here; the recipe
# prints every status and its failure lines last, where a log tail reads them.
LANE_TS_RUNLOG := $(LANE_WORK)/typescript-runs
# The lane's `testkit` wasm build keeps a target tree of its own: the one the
# job's `ts-lanewasm` cache class restored, else a directory inside the cargo
# target dir.
LANE_TS_WASM_TARGET := $(or $(RUST_CACHE_TARGET_DIR_TS_LANEWASM),$(abspath $(or $(CARGO_TARGET_DIR),target))/sdk-lane-wasm)
ci-e2e-typescript-lane: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-typescript-lane: export CARGO_PROFILE_TEST_DEBUG := 0
ci-e2e-typescript-lane: ## Run the sdk-call steps through the generated TypeScript dispatch over the TypeScript wrapper (SDK_LANE=typescript)
	@date -u '+ts-stage %FT%TZ ci-e2e-typescript-lane'
	@test -f $(LANE_DESCRIPTOR) || { echo "ci-e2e-typescript-lane: $(LANE_DESCRIPTOR) is missing; ts-test builds it"; exit 1; }
	@test -f api-bones-test-service-sdk-ts/l2-methods.json || { echo "ci-e2e-typescript-lane: the test service wrapper is not built; ts-test builds it"; exit 1; }
	rm -f target/sdk-evidence-typescript.tar.gz target/sdk-evidence-typescript-host-interface.tar.gz
	mkdir -p $(LANE_EVIDENCE)/typescript
	@$(SDK_CALL_GEN) lane typescript $(LANE_DISPATCH_MODE) --crate tests/l2 --descriptor $(LANE_DESCRIPTOR) --methods api-bones-test-service-sdk-ts/l2-methods.json --crate tests/l2-opener --descriptor $(LANE_DESCRIPTOR) --methods api-bones-test-service-opener-ts/l2-methods.json --lane-crate tests/sdk-call/lane --out $(LANE_TS_DISPATCH) || { status=$$?; set -- -C $(LANE_EVIDENCE)/typescript .; if test -f $(LANE_WORK)/typescript/LaneDispatch.expected.ts; then set -- "$$@" -C $(CURDIR)/$(LANE_WORK)/typescript LaneDispatch.expected.ts; fi; set -- "$$@" -C $(CURDIR) $(LANE_TS_REGENERATED); tar -czf target/sdk-evidence-typescript.tar.gz "$$@"; exit $$status; }
	cd $(LANE_TS) && npm ci --ignore-scripts --no-audit --no-fund
	rm -rf $(LANE_WORK)/typescript
	mkdir -p $(LANE_TS_SOURCES)/lane-typescript/pb $(LANE_EVIDENCE)/typescript $(LANE_EVIDENCE)/typescript-host-interface
	cp $(LANE_TS_DISPATCH) $(LANE_TS_PROGRAM)/tsconfig.json $(LANE_TS_SOURCES)/lane-typescript/
	printf '{"type":"module"}\n' > $(LANE_TS_SOURCES)/package.json
	ln -s $(CURDIR)/$(LANE_TS)/node_modules $(LANE_TS_SOURCES)/node_modules
	protoc $(foreach root,$(LANE_PROTO_ROOTS),-I $(root)) --plugin=protoc-gen-es=$(LANE_TS)/node_modules/.bin/protoc-gen-es --es_out=$(LANE_TS_SOURCES)/lane-typescript/pb --es_opt=target=ts,import_extension=js bones/sdk/testkit/v1/lane.proto bones/sdk/v1/boundary.proto bones/v1/errors.proto bones/v1/pagination.proto bones/v1/plan_requirement.proto bones/v1/annotations.proto
	cd $(LANE_TS_SOURCES)/lane-typescript && $(CURDIR)/$(LANE_TS)/node_modules/.bin/tsc -p tsconfig.json --outDir $(CURDIR)/$(LANE_TS_DIST)
	printf '{"type":"module"}\n' > $(LANE_TS_DIST)/package.json
	ln -s $(CURDIR)/$(LANE_TS)/node_modules $(LANE_TS_DIST)/node_modules
	# The lane's own wasm: the test-only entry's wasm plus the harness export
	# the dispatch clears the revision cache with. Built apart, stamped into
	# a copy of the wrapper package that replaces the lane's link to it; the
	# published package and its wasm never see the `testkit` feature.
	cargo build --locked --keep-going --target wasm32-unknown-unknown --manifest-path tests/l2/Cargo.toml --features wasm,sdk-all,testkit,test-seed --target-dir $(LANE_TS_WASM_TARGET)
	mkdir -p $(LANE_TS_WRAPPER)
	cp -R api-bones-test-service-sdk-ts/dist api-bones-test-service-sdk-ts/package.json $(LANE_TS_WRAPPER)/
	mkdir -p $(LANE_TS_WRAPPER)/test-only
	cp -R api-bones-test-service-sdk-ts/test-only/dist $(LANE_TS_WRAPPER)/test-only/
	wasm-bindgen --target web --weak-refs --out-name api_bones_test_service_l2 --out-dir $(LANE_TS_GENERATED) $(LANE_TS_WASM_TARGET)/wasm32-unknown-unknown/debug/api_bones_test_service_l2.wasm
	sha=$$(shasum -a 256 $(LANE_TS_GENERATED)/api_bones_test_service_l2_bg.wasm | cut -d' ' -f1); \
		sed -i.bak "s/const WASM_SHA256 = \"[0-9a-f]*\"/const WASM_SHA256 = \"$$sha\"/" $(LANE_TS_GENERATED)/init.js && rm $(LANE_TS_GENERATED)/init.js.bak
	grep -q __testkit_clear_revisions $(LANE_TS_GENERATED)/api_bones_test_service_l2.js
	python3 $(TESTKIT_GUARD) --artifacts
	rm -rf $(LANE_TS)/node_modules/@brefwiz/api-bones-test-service-sdk
	cp -R $(LANE_TS_WRAPPER) $(LANE_TS)/node_modules/@brefwiz/api-bones-test-service-sdk
	@set -u; status=0; rm -rf $(LANE_TS_RUNLOG); mkdir -p $(LANE_TS_RUNLOG); \
	{ SDK_LANE=typescript BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/typescript SDK_LANE_FEATURES="$(CURDIR)/$(LANE_FEATURES)" SDK_LANE_NODE_DISPATCH="$(CURDIR)/$(LANE_TS_DIST)/lane-typescript/LaneDispatch.js" \
		cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_call_direct 2>&1; echo $$? > $(LANE_TS_RUNLOG)/direct.status; } | tee $(LANE_TS_RUNLOG)/direct.log; \
	s=$$(cat $(LANE_TS_RUNLOG)/direct.status); test "$$s" = 0 || status=$$s; \
	tar -czf target/sdk-evidence-typescript.tar.gz -C $(LANE_EVIDENCE)/typescript . -C $(CURDIR) $(LANE_TS_REGENERATED) ; \
	{ SDK_LANE=typescript BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/typescript-host-interface SDK_LANE_NODE_DISPATCH="$(CURDIR)/$(LANE_TS_DIST)/lane-typescript/LaneDispatch.js" \
		cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_host_interface_lane 2>&1; echo $$? > $(LANE_TS_RUNLOG)/host-interface.status; } | tee $(LANE_TS_RUNLOG)/host-interface.log; \
	s=$$(cat $(LANE_TS_RUNLOG)/host-interface.status); test "$$s" = 0 || status=$$s; \
	tar -czf target/sdk-evidence-typescript-host-interface.tar.gz -C $(LANE_EVIDENCE)/typescript-host-interface . ; \
	{ SDK_LANE=typescript BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/typescript-test-only SDK_LANE_NODE_DISPATCH="$(CURDIR)/$(LANE_TS_DIST)/lane-typescript/LaneDispatch.js" \
		cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_test_only_lane 2>&1; echo $$? > $(LANE_TS_RUNLOG)/test-only.status; } | tee $(LANE_TS_RUNLOG)/test-only.log; \
	s=$$(cat $(LANE_TS_RUNLOG)/test-only.status); test "$$s" = 0 || status=$$s; \
	{ SDK_LANE=typescript BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/typescript-client-constructor SDK_LANE_NODE_DISPATCH="$(CURDIR)/$(LANE_TS_DIST)/lane-typescript/LaneDispatch.js" \
		cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_client_constructor_lane 2>&1; echo $$? > $(LANE_TS_RUNLOG)/client-constructor.status; } | tee $(LANE_TS_RUNLOG)/client-constructor.log; \
	s=$$(cat $(LANE_TS_RUNLOG)/client-constructor.status); test "$$s" = 0 || status=$$s; \
	{ SDK_LANE=typescript BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/typescript-peer-refusal SDK_LANE_NODE_DISPATCH="$(CURDIR)/$(LANE_TS_DIST)/lane-typescript/LaneDispatch.js" \
		cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_peer_refusal_lane 2>&1; echo $$? > $(LANE_TS_RUNLOG)/peer-refusal.status; } | tee $(LANE_TS_RUNLOG)/peer-refusal.log; \
	s=$$(cat $(LANE_TS_RUNLOG)/peer-refusal.status); test "$$s" = 0 || status=$$s; \
	{ SDK_LANE=typescript BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/typescript-object SDK_LANE_NODE_DISPATCH="$(CURDIR)/$(LANE_TS_DIST)/lane-typescript/LaneDispatch.js" \
		cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_object 2>&1; echo $$? > $(LANE_TS_RUNLOG)/object.status; } | tee $(LANE_TS_RUNLOG)/object.log; \
	s=$$(cat $(LANE_TS_RUNLOG)/object.status); test "$$s" = 0 || status=$$s; \
	{ SDK_LANE=typescript BREFWIZ_SDK_EVIDENCE=$(LANE_EVIDENCE)/typescript-plan-refusal SDK_LANE_NODE_DISPATCH="$(CURDIR)/$(LANE_TS_DIST)/lane-typescript/LaneDispatch.js" \
		cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_plan_refusal 2>&1; echo $$? > $(LANE_TS_RUNLOG)/plan-refusal.status; } | tee $(LANE_TS_RUNLOG)/plan-refusal.log; \
	s=$$(cat $(LANE_TS_RUNLOG)/plan-refusal.status); test "$$s" = 0 || status=$$s; \
	for run in direct host-interface test-only client-constructor peer-refusal object plan-refusal; do \
		echo "lane typescript: cargo test $$run exited $$(cat $(LANE_TS_RUNLOG)/$$run.status 2>/dev/null || echo unrun)"; \
		grep -E "stopped at|panicked|recorded against|Step failed|failed|error(\[|:)" $(LANE_TS_RUNLOG)/$$run.log 2>/dev/null | grep -v "sccache-wrapper" | tail -n 25 | sed "s/^/lane typescript [$$run]: /"; \
	done; \
	exit $$status

ci-test: ci-e2e-rust sdk-call-tracked-guard ## Run tests with nextest (local one-shot; CI runs the coverage archive)
	# Both cucumber lanes are excluded: their test targets are harness = false,
	# and nextest enumerates targets with `--list`, which such a binary does
	# not accept. ci-e2e-rust runs them. The wasm test server is the wasm32
	# suite's harness, run by ci-wasm-test, not product code.
	cargo nextest run --locked --no-fail-fast --workspace --exclude api-bones-contract-rust --exclude api-bones-sdk-call-contract-rust --exclude api-bones-internal-bdd --exclude api-bones-library-roots --exclude api-bones-wasm-test-server --exclude api-bones-test-service-l2 --all-features --profile ci

# Debuginfo off: this lane links every contract and internal-bdd test binary
# (each carries the localization crate's CLDR data), and the CI worker's target
# volume is bounded. Nothing debugs these runs. The profile env survives a
# recipe that replaces RUSTFLAGS, as the platform's own build actions rely on.
ci-e2e-rust: export CARGO_PROFILE_DEV_DEBUG := 0
ci-e2e-rust: export CARGO_PROFILE_TEST_DEBUG := 0
e2e-lane-rust: export CARGO_PROFILE_DEV_DEBUG := 0
e2e-lane-rust: export CARGO_PROFILE_TEST_DEBUG := 0
# Each two-pass cucumber suite writes JUnit beside this path, one file per pass
# (cucumber-junit-serial.xml, cucumber-junit-isolated-<shard>.xml). A later suite
# overwrites them, so after a failure they hold the failing suite's passes.
ci-e2e-rust: export CUCUMBER_OUT_JUNIT := $(CURDIR)/target/cucumber-junit.xml
e2e-lane-rust: export CUCUMBER_OUT_JUNIT := $(CURDIR)/target/cucumber-junit.xml
# The sdk_wasm_integrity lane alters a copy of the built test-service wrapper
# package, so the wrapper build (ci-sdk-autogenerate ends in `wrapper build-ts`)
# comes first; a missing build fails the lane rather than skipping it. In CI
# the e2e-prebuild job runs it and ships the packages in the archive.
# The local one-shot: every lane, one after the other. CI runs the same
# targets as gate-e2e-0 (rust) and gate-e2e-1 (kotlin).
ci-e2e-rust: ci-sdk-autogenerate ## Run what nextest cannot carry: the Gherkin contracts and doctests (local one-shot; CI fans these out)
	$(MAKE) e2e-doctest-stream
	$(MAKE) e2e-sdk-call-rust
	$(MAKE) e2e-contract-rust
	$(MAKE) e2e-lane-rust
	$(MAKE) e2e-lane-kotlin

e2e-lane-kotlin: ci-e2e-kotlin-lane ci-e2e-ffi-lane ## The Kotlin sdk-call lane (gate-e2e-1 also runs the Kotlin proof)

# The Gherkin contracts, one literal `cargo test` line per target. The target is
# a prerequisite of ci-e2e-lane-0 because the feature-closure checker credits a
# run only through prerequisite edges from a job's make target, never through a
# recursive make or a Make variable. A cucumber suite is its own harness
# (harness = false), so nextest cannot carry it. The contracts are pure
# classification/config assertions: no live stack, synchronous runs. Their
# JUnit stem is their own, so the rust lane's later suites do not overwrite it.
e2e-contract-rust: export CARGO_PROFILE_DEV_DEBUG := 0
e2e-contract-rust: export CARGO_PROFILE_TEST_DEBUG := 0
e2e-contract-rust: export CUCUMBER_OUT_JUNIT := $(CURDIR)/target/cucumber-junit-contract.xml
e2e-contract-rust: ## The Gherkin contracts of api-bones-contract-rust (gate-e2e-0)
	cargo test --locked --no-run --timings -p api-bones-contract-rust --tests
	# The step lane's own unit tests, over its generated stream response type.
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --lib
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_retry_eligibility
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_precondition
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_failure_reach
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_wire_facts
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_error_info
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test error_localization
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_csrf_replay_rule
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_pinned_peer
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test field_labels
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test overridable_defaults
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test delegation_templates
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test error_catalog_declarations
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test keyed_writes
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test docs_public
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test shared_value_types
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test state_catalog
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_stream_control
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_stream_rotation
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_stream_keepalive
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_fleet_connect_bound
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_anchored_peer
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_operator_peer
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_ambient_peer
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_server_only_peer
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_root_store
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_pagination
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_batch
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_batch_identity_guard
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_batch_fleet_transport
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_batch_credential_renewal
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_read_coalescing
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_call_credential_refusals
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_paged_without_batch
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_rate_limit_retry
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_rate_limit_retry_transport
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_throttle_retry_event
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_retry_after
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_plan_requirement
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_public_write_core
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_public_write
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test typed_fields
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test request_guard_factories
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test print_redaction
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test client_sdk_header
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test connect_client_sdk_header
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test translatable_fields
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test admitted_scopes
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test owner_relayed_person
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test agent_disclosure
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test automation_resolvers
	cargo test --locked --no-fail-fast -p api-bones-contract-rust --test task_handles

# sdk-call-record comes first, so the generated suites exist and are tarred
# before any gate below can stop the run. This target does not hold them
# to the committed state: sdk-call-tracked-guard does, as the join of the gate-e2e-<n> jobs
# and as a prerequisite of ci-test and ci-coverage.
# The golden runs are literal `cargo test` lines, which the checkers read; CI
# compiles them first (e2e-lane-rust-build, mk/e2e-fanout.mk). The other runs
# start from the unpacked archive in CI: E2E_CARGO_TEST is then the runner of
# the prebuilt test executables and their --no-run lines compile nothing. The
# sdk-call contract targets and the Gherkin contracts run before this one
# (e2e-sdk-call-rust, e2e-contract-rust).
e2e-lane-rust: sdk-call-record ## The generated suites, then the archived suites (gate-e2e-0)
	# The job has a fixed ceiling and these runs share it. Compile and link a
	# package's test targets before its runs, so its binaries link in parallel
	# rather than one per serial run. The prebuild is per package and directly
	# before that package's runs because a switch of feature graph invalidates
	# the binaries prebuilt earlier. One line per feature graph: cargo unifies
	# features across the packages one command selects, so a combined -p list
	# builds other artifacts than the runs below and they would relink (and it
	# would give api-bones-library-roots the operating system roots it exists to
	# exclude).
	$(E2E_COMPILE_SKIP) cargo test --locked --no-run --timings -p api-bones-library-roots --tests
	$(E2E_CARGO_TEST) -p api-bones-library-roots --test connect_root_store
	# The webpki-only root source never builds under --all-features, where
	# tls-native-roots wins, so the suite and coverage runs cannot reach it.
	# Its unit tests run here, in the one feature combination that compiles it.
	$(E2E_COMPILE_SKIP) cargo test --locked --no-run --timings -p api-bones --lib --no-default-features --features tls-webpki-roots
	$(E2E_CARGO_TEST) -p api-bones --lib --no-default-features --features tls-webpki-roots
	$(E2E_COMPILE_SKIP) cargo test --locked --no-run --timings -p api-bones-internal-bdd --tests
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test connect_code
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test error_type_mode
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test connect_client_headers
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test connect_domain_error_code
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test pagination_max_limit
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test connect_if_match_precondition
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test connect_get_reads
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test connect_public_write_transport
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test proto_vocabulary
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test sdk_wrapper_package
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test sdk_wrapper_native
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test automation_manifest
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test sdk_wasm_integrity
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test sdk_ffi_layer
	$(E2E_CARGO_TEST) -p api-bones-internal-bdd --test lane_census_union

ci-coverage: ci-e2e-rust sdk-call-tracked-guard ## Enforce the line and function floor (one-shot local run with the same gate knobs CI reads)
	cargo llvm-cov nextest --locked --no-fail-fast --workspace $(foreach c,$(COVERAGE_EXCLUDE),--exclude $(c)) --all-features --profile $(COVERAGE_NEXTEST_PROFILE) $(_COVERAGE_IGNORE) $(_COVERAGE_LINE_GATE) $(_COVERAGE_FUNCTION_GATE)

# Publish rehearsals, one per declared SDK language: the release operation
# minus the upload, so a broken include or files list fails at PR time rather
# than after a tag.
ci-sdk-publish-rust-dry-run: ## Rehearse the crate publish without uploading
	cargo package --locked --keep-going -p api-bones-connect --allow-dirty --no-verify

ci-sdk-publish-typescript-dry-run: ts-types-generate ## Rehearse the npm publish without uploading
	cd api-bones-i18n-ts && npm install --no-audit --no-fund && npm run build && npm publish --dry-run
	cd api-bones-connect-ts && npm install --no-audit --no-fund && npm publish --dry-run
	cd api-bones-types && npm install --no-audit --no-fund && npm run build && npm publish --dry-run

build: ## Build the crate
	cargo build --locked --keep-going

ci-audit: ## Run cargo audit (PLATFORM-008 — strict, no default ignores). Pass ADVISORY_DB=... to use a local clone.
	cargo audit $(if $(ADVISORY_DB),--db $(ADVISORY_DB),)

ci-deny: ## CI: dependency license audit
	cargo deny check licenses

clean: ## Clean build artifacts
	cargo clean

# ─── Canonical proto shapes ──────────────────────────────────────────────────

proto-lint: ## Lint proto/bones/v1/*.proto with buf
	buf lint api-bones-protos/proto

proto-breaking: ## Check api-bones-protos/proto/ for breaking changes vs origin/main
	@if git cat-file -e origin/main:api-bones-protos/proto/buf.yaml 2>/dev/null; then \
		buf breaking api-bones-protos/proto --against ".git#branch=origin/main,subdir=api-bones-protos/proto"; \
	elif git cat-file -e origin/main:proto/buf.yaml 2>/dev/null; then \
		echo "proto/ on origin/main — comparing against the pre-move location"; \
		buf breaking api-bones-protos/proto --against ".git#branch=origin/main,subdir=proto"; \
	else \
		echo "proto/ not present on origin/main yet — skipping breaking-change check"; \
	fi

# Release-readiness: run `cargo package` (with verify-compile, not just
# --list) for every publishable workspace member. Catches the failure mode
# where `include = [...]` doesn't actually ship the referenced files inside
# the .crate tarball — e.g. paths using `..` traversal that `cargo package`
# silently drops. This is the EXACT check `cargo publish` does, run at PR
# time so broken include lists fail in CI, not after a tag push.
#
# `--no-verify` would skip the unpack + compile step (the part that caught
# the missing proto bytes for api-bones-protos 0.1.0); we explicitly opt
# INTO verification for the root crate.
#
# Satellite crates (those with a path dep on api-bones) cannot be verify-compiled
# until the parent version is live on crates.io — the verify step substitutes the
# path dep with the registry version. They are packaged (checking include-list
# completeness, the main failure mode) but compiled via the coverage archive / ci-lint instead.
UNIT_CLOSURE_SCRIPT ?= $(firstword $(wildcard /opt/ci-workflows/build/cargo_package_unit_closure.py ../ci-workflows/build/cargo_package_unit_closure.py))

ci-release-readiness: ## CI: package the release unit against itself, in dependency order
	@# release-plz releases every publishable crate here in one run, the root
	@# first: each satellite is packaged and compiled against the tarballs the
	@# same run produces, never against a registry that has not seen them yet.
	python3 $(UNIT_CLOSURE_SCRIPT)

.PHONY: lockfile
lockfile: ## Regenerate Cargo.lock
	cargo generate-lockfile

.PHONY: ci-lockfile-diff
ci-lockfile-diff: ## Assert Cargo.lock satisfies Cargo.toml
	# `cargo generate-lockfile` re-resolves against the live registry, which makes
	# this a moving target: the repo goes red the moment any unrelated transitive
	# dependency publishes a patch, and the only way out is an unrelated re-lock.
	# `--locked` fails only when Cargo.lock genuinely no longer satisfies
	# Cargo.toml, which is the thing worth gating. The canonical form lives in
	# ci-workflows/build/brefwiz-service.mk.
	@cargo metadata --locked --format-version 1 >/dev/null

.PHONY: ci-lockfile-record
ci-lockfile-record: ## CI: on lock drift, leave the resolved Cargo.lock in target/lockfile-record.tar.gz and fail
	@cargo metadata --locked --format-version 1 >/dev/null || { \
	  cargo metadata --format-version 1 >/dev/null \
	  && mkdir -p target \
	  && tar -czf target/lockfile-record.tar.gz Cargo.lock; \
	  exit 1; }

.PHONY: sc-001-check
sc-001-check: ## SC-001: ban tracing_subscriber::fmt in main/bin entry points
	@grep -rn 'tracing_subscriber::fmt().*try_init\|tracing_subscriber::fmt::Subscriber.*try_init' \
	  src/main.rs src/bin/*.rs 2>/dev/null \
	  && (echo 'SC-001 violation: use otel-bootstrap via service-kit instead' && exit 1) || true

.PHONY: ci-build-check
ci-build-check: ## Compile-check all feature combinations
	cargo check --locked --keep-going --workspace --all-targets --all-features
	cargo check --locked --keep-going --no-default-features
	cargo check --locked --keep-going --no-default-features --features tls-webpki-roots

# A binary linking a client library cross-links to macOS from a Linux host, so
# the library crates' dependency trees carry no Apple framework, platform
# certificate verifier or timezone lookup: they select the bundled webpki roots,
# and a final binary that wants the operating system store enables
# `api-bones/connect` itself. A tree missing the package or
# `webpki-roots` fails as loudly as a match.
LIBRARY_DARWIN_TARGETS ?= aarch64-apple-darwin x86_64-apple-darwin
LIBRARY_DARWIN_PACKAGES ?= api-bones-sdk api-bones-batch api-bones-page
LIBRARY_FORBIDDEN_CRATES := security-framework|security-framework-sys|core-foundation|core-foundation-sys|iana-time-zone|rustls-platform-verifier|rustls-native-certs|system-configuration|system-configuration-sys

.PHONY: library-darwin-tree-check
library-darwin-tree-check: ## Assert the api-bones-sdk, -batch and -page dependency trees hold no Apple-framework, platform-verifier or timezone crate for the macOS targets
	@set -eu; \
	failed=""; \
	for package in $(LIBRARY_DARWIN_PACKAGES); do \
	for target in $(LIBRARY_DARWIN_TARGETS); do \
		if ! tree=$$(cargo tree --locked -p "$$package" --target "$$target" -e normal,build --prefix none --format '{p}'); then \
			echo "ERROR: cargo tree failed for $$package on $$target"; failed="$$failed $$package/$$target(tree)"; continue; \
		fi; \
		if ! printf '%s\n' "$$tree" | grep -qE "^$$package " || ! printf '%s\n' "$$tree" | grep -qE '^webpki-roots '; then \
			echo "ERROR: tree for $$package on $$target lacks $$package or webpki-roots"; failed="$$failed $$package/$$target(tree)"; continue; \
		fi; \
		found=$$(printf '%s\n' "$$tree" | grep -E '^($(LIBRARY_FORBIDDEN_CRATES)) ' | sort -u || true); \
		if [ -n "$$found" ]; then \
			echo "ERROR: $$package on $$target carries crates a cross-linked binary cannot hold:"; \
			echo "$$found"; \
			failed="$$failed $$package/$$target(tree)"; \
		else \
			echo "==> $$package on $$target: dependency tree clean"; \
		fi; \
	done; \
	done; \
	if [ -n "$$failed" ]; then echo "library-darwin-tree-check failed:$$failed"; exit 1; fi

.PHONY: sdk-e2e-check
sdk-e2e-check: ## No SDK E2E targets for this library crate
	@echo "sdk-e2e-check: no-op (library crate)"

.PHONY: sdk-e2e-prebuild
sdk-e2e-prebuild: ## No SDK E2E prebuild for this library crate
	@echo "sdk-e2e-prebuild: no-op (library crate)"

.PHONY: spec-check
spec-check: ## L1 ADR-0086: SPEC.md exists and wire_surface is valid
	@SPEC=SPEC.md; \
	: "Mirrors policies/spec.schema.json's wire_surface enum, which owns this"; \
	: "list; 'library' was added there and this copy had drifted behind it."; \
	VALID="proto-source utoipa-legacy mixed-transition library"; \
	[ -f "$$SPEC" ] || { echo "ERROR: $$SPEC missing (ADR-0086 L1)"; exit 1; }; \
	WS=$$(awk 'BEGIN{f=0}/^---/{f=!f;next}f&&/^wire_surface:/{print $$2;exit}' "$$SPEC"); \
	[ -n "$$WS" ] || { echo "ERROR: wire_surface field missing (ADR-0086 L1)"; exit 1; }; \
	echo "$$VALID" | tr ' ' '\n' | grep -qx "$$WS" \
		|| { echo "ERROR: wire_surface='$$WS' invalid. Must be one of: $$VALID"; exit 1; }; \
	echo "spec-check OK: wire_surface=$$WS"

# ─── TypeScript packages ────────────────────────────────────────────────────

.PHONY: ts-types-generate ts-build ts-test ts-lint
# Every TypeScript package in the repo. Enumerated once and looped over rather
# than named per target: these were hardcoded to api-bones-otel alone, so
# api-bones-axios shipped without its build or tests ever running in CI despite
# having both scripts. A list makes adding a package a one-line change and makes
# an omission visible.
TS_PACKAGES := api-bones-otel api-bones-axios api-bones-i18n-ts api-bones-sdk-runtime-ts api-bones-connect-ts api-bones-types
# The wasm contracts are their own TypeScript package; ts-test runs it where npm
# credentials already exist. tests/typescript-floor compiles the generated wrapper
# against the runtime at the generator's floor version: the registry's release, or,
# while the floor is the runtime lane's next version, the in-tree runtime packed at
# it. Its install-runtime.mjs picks which and installs.
# The lanes are excluded from publish/pack, which iterate
# PUBLISHABLE sets, because it ships nothing.
TS_TEST_PACKAGES := $(TS_PACKAGES) api-bones-test-service-ts tests/typescript tests/sdk-call/typescript tests/sdk-wasm/typescript tests/typescript-floor

.PHONY: canonical-check
canonical-check: ## Run the brefwiz canonical structural gates locally
	@if [ -f .ci-workflows/ci-scripts/canonical-check.sh ]; then \
		bash .ci-workflows/ci-scripts/canonical-check.sh; \
	elif [ -f /tmp/ci-workflows/ci-scripts/canonical-check.sh ]; then \
		bash /tmp/ci-workflows/ci-scripts/canonical-check.sh; \
	elif [ -d "$$HOME/git/ci-workflows/ci-scripts" ]; then \
		bash "$$HOME/git/ci-workflows/ci-scripts/canonical-check.sh"; \
	else \
		echo "canonical-check: helper not found in .ci-workflows, /tmp/ci-workflows or ~/git/ci-workflows — fetch ci-workflows first"; \
		exit 1; \
	fi

.PHONY: cds-lint
cds-lint: ## Validate .cds/workflows/ YAML via cdsctl — catches schema breakage that would otherwise make CDS silently drop the branch
	@if [ -f /tmp/ci-workflows/ci-scripts/cds-lint.sh ]; then \
		bash /tmp/ci-workflows/ci-scripts/cds-lint.sh; \
	elif [ -d "$$HOME/git/ci-workflows/ci-scripts" ]; then \
		bash "$$HOME/git/ci-workflows/ci-scripts/cds-lint.sh"; \
	else \
		echo "cds-lint: helper not found in /tmp/ci-workflows or ~/git/ci-workflows — fetch ci-workflows first"; \
		exit 1; \
	fi

.PHONY: ci-ts-suites ci-ts
# Debuginfo off, as the e2e lanes build: nothing debugs these runs.
ci-ts-suites: export CARGO_PROFILE_DEV_DEBUG := 0
ci-ts-suites: export CARGO_PROFILE_TEST_DEBUG := 0
ci-ts-suites: ci-node-exchange-test ts-lint ts-build ts-test ## CI: the TypeScript suites, ahead of the surface diff and the lane

ci-ts: export CARGO_PROFILE_DEV_DEBUG := 0
ci-ts: export CARGO_PROFILE_TEST_DEBUG := 0
ci-ts: ci-ts-suites ci-e2e-typescript-lane sdk-api-surface ## CI: the whole TypeScript lane in one target

.PHONY: ci-jvm-sdk-smoke
# Debuginfo off, as ci-ts builds: the smoke run reuses its test service build.
ci-jvm-sdk-smoke: export CARGO_PROFILE_DEV_DEBUG := 0
ci-jvm-sdk-smoke: export CARGO_PROFILE_TEST_DEBUG := 0
ci-jvm-sdk-smoke: ## CI: Kotlin smoke cases and list-adapter unit tests of the generated test-service package (needs ci-ts's test service build)
	tests/jvm/run-smoke.sh

.PHONY: ci-swift-sdk-smoke
ci-swift-sdk-smoke: export CARGO_PROFILE_DEV_DEBUG := 0
ci-swift-sdk-smoke: export CARGO_PROFILE_TEST_DEBUG := 0
ci-swift-sdk-smoke: ## CI: Swift smoke cases of the generated test-service package, run from a package that depends on it (needs ci-ts's test service build)
	tests/swift/run-smoke.sh

# Public declaration surface of @brefwiz/api-bones-sdk-runtime: every emitted
# declaration file of the built package, concatenated in a stable order. The
# generated file is an intermediate artefact (never committed); the committed
# baseline is api-bones-sdk-runtime-ts/api-surface.d.ts.
ci-sdk-api-surface-generate: ts-build ## CI: emit the sdk-runtime public .d.ts surface for the api-surface snapshot diff
	@cd api-bones-sdk-runtime-ts/dist && \
		{ printf '// SPDX-License-Identifier: MIT\n'; \
		find . -name '*.d.ts' | LC_ALL=C sort | \
		while IFS= read -r f; do printf '// ===== %s =====\n' "$$f"; cat "$$f"; done; } \
		> ../api-surface.generated.d.ts
	@echo "sdk-api-surface: wrote api-bones-sdk-runtime-ts/api-surface.generated.d.ts ($$(wc -l < api-bones-sdk-runtime-ts/api-surface.generated.d.ts) lines)"

sdk-api-surface: export CARGO_PROFILE_DEV_DEBUG := 0
sdk-api-surface: export CARGO_PROFILE_TEST_DEBUG := 0
sdk-api-surface: ci-sdk-api-surface-generate ## Diff the regenerated sdk-runtime public surface against the committed baseline
	@date -u '+ts-stage %FT%TZ sdk-api-surface'
	@if [ -f .ci-workflows/ci-scripts/sdk-api-surface-diff.py ]; then SDK_DIFF=.ci-workflows/ci-scripts/sdk-api-surface-diff.py; \
	elif [ -f /tmp/ci-workflows/ci-scripts/sdk-api-surface-diff.py ]; then SDK_DIFF=/tmp/ci-workflows/ci-scripts/sdk-api-surface-diff.py; \
	elif [ -f /opt/ci-workflows/ci-scripts/sdk-api-surface-diff.py ]; then SDK_DIFF=/opt/ci-workflows/ci-scripts/sdk-api-surface-diff.py; \
	elif [ -d "$$HOME/git/ci-workflows/ci-scripts" ]; then SDK_DIFF="$$HOME/git/ci-workflows/ci-scripts/sdk-api-surface-diff.py"; \
	else echo 'ERROR: sdk-api-surface-diff.py not found (ci-workflows not vendored)'; exit 1; fi; \
	python3 "$$SDK_DIFF" --baseline api-bones-sdk-runtime-ts/api-surface.d.ts --current api-bones-sdk-runtime-ts/api-surface.generated.d.ts

ts-types-generate: ## Generate the api-bones-types schema and TypeScript sources from the Rust crate
	@date -u '+ts-stage %FT%TZ ts-types-generate'
	cd api-bones-types && npm install --no-audit --no-fund && npm run generate

ts-build: ts-types-generate ## Build TypeScript packages
	@date -u '+ts-stage %FT%TZ ts-build'
	@set -e; for pkg in $(TS_PACKAGES); do \
		echo "==> build $$pkg"; \
		( cd $$pkg && npm install --no-audit --no-fund && npm run build ); \
	done

.PHONY: l2-surface
# Regenerates the generator-owned pinned surface that wrapper_ts_golden.rs
# asserts; never hand-edit. Manual target, not part of any CI lane.
l2-surface: ## Regenerate the test service and opener api-surface.d.ts from the wrapper generator
	cargo run --locked -p api-bones-sdk-gen -- wrapper typescript --crate tests/l2 --spec SPEC.md --wasm-sha256 abababababababababababababababababababababababababababababababab --descriptor api-bones-test-service-ts/dist/contract.binpb --out api-bones-test-service-sdk-ts
	cargo run --locked -p api-bones-sdk-gen -- wrapper typescript --crate tests/l2-opener --spec SPEC.md --wasm-sha256 abababababababababababababababababababababababababababababababab --descriptor api-bones-test-service-ts/dist/contract.binpb --out api-bones-test-service-opener-ts

ts-test: ts-types-generate ## Test TypeScript packages
	@date -u '+ts-stage %FT%TZ ts-test'
	: 'Iterates the TEST set, which adds the contract lane. That lane consumes'
	: '@brefwiz/api-bones-connect through its published entry points, so the'
	: 'packages it depends on are built first.'
	@echo "==> prebuild otel"; log=$$(mktemp); \
	if ( cd api-bones-otel && npm install --no-audit --no-fund && npm run build ) >"$$log" 2>&1; then \
		cat "$$log"; rm -f "$$log"; \
	else \
		rc=$$?; cat "$$log"; rm -f "$$log"; \
		echo "TEST-FAIL api-bones-otel exit=$$rc" >&2; exit 1; \
	fi
	@echo "==> prebuild i18n"; log=$$(mktemp); \
	if ( cd api-bones-i18n-ts && npm install --no-audit --no-fund && npm run build ) >"$$log" 2>&1; then \
		cat "$$log"; rm -f "$$log"; \
	else \
		rc=$$?; cat "$$log"; rm -f "$$log"; \
		echo "TEST-FAIL api-bones-i18n-ts exit=$$rc" >&2; exit 1; \
	fi
	@echo "==> prebuild sdk-runtime"; log=$$(mktemp); \
	if ( cd api-bones-sdk-runtime-ts && npm install --no-audit --no-fund && npm run build ) >"$$log" 2>&1; then \
		cat "$$log"; rm -f "$$log"; \
	else \
		rc=$$?; cat "$$log"; rm -f "$$log"; \
		echo "TEST-FAIL api-bones-sdk-runtime-ts exit=$$rc" >&2; exit 1; \
	fi
	@echo "==> prebuild connect"; log=$$(mktemp); \
	if ( cd api-bones-connect-ts && npm install --no-audit --no-fund && npm run build ) >"$$log" 2>&1; then \
		cat "$$log"; rm -f "$$log"; \
	else \
		rc=$$?; cat "$$log"; rm -f "$$log"; \
		echo "TEST-FAIL api-bones-connect-ts exit=$$rc" >&2; exit 1; \
	fi
	: 'The contract lanes serve and read the test service through its package,'
	: 'built (descriptor set from tests/l2/proto, then tsc) once connect is built.'
	@echo "==> prebuild test-service package"; log=$$(mktemp); \
	if ( cd api-bones-test-service-ts && npm install --no-audit --no-fund && npm run build ) >"$$log" 2>&1; then \
		cat "$$log"; rm -f "$$log"; \
	else \
		rc=$$?; cat "$$log"; rm -f "$$log"; \
		echo "TEST-FAIL api-bones-test-service-ts exit=$$rc" >&2; exit 1; \
	fi
	: 'The contract lane imports the wasm wrapper of the test service Layer 2,'
	: 'so it is built (wasm32, bound, compiled) before the lane runs cucumber.'
	@echo "==> prebuild test-service wrapper"; log=$$(mktemp); rcf=$$(mktemp); \
	{ cargo run --locked -p api-bones-sdk-gen -- wrapper build-ts --crate tests/l2 --descriptor api-bones-test-service-ts/dist/contract.binpb --out api-bones-test-service-sdk-ts 2>&1; echo $$? > "$$rcf"; } | tee "$$log"; \
	rc=$$(cat "$$rcf"); rm -f "$$rcf"; \
	if [ "$$rc" = 0 ]; then \
		rm -f "$$log"; \
	else \
		echo "TEST-FAIL api-bones-test-service-sdk-ts exit=$$rc"; \
		grep -nE '^(error|warning: unused)|could not compile|signal|Killed' "$$log" | head -40; \
		tail -n 120 "$$log"; rm -f "$$log"; exit 1; \
	fi
	: 'The opener fixture depends on the built test-service wrapper, its peer.'
	cargo run --locked -p api-bones-sdk-gen -- wrapper build-ts --crate tests/l2-opener --descriptor api-bones-test-service-ts/dist/contract.binpb --out api-bones-test-service-opener-ts
	: 'The wire-facts contract calls TLS peers that fail on the wire, served by'
	: 'a program of the test server crate that its steps start.'
	cargo build --locked --keep-going -p api-bones-wasm-test-server --bin fault-peer
	@set -e; for pkg in $(TS_TEST_PACKAGES); do \
		echo "==> test $$pkg"; \
		log=$$(mktemp); rcf=$$(mktemp); \
		{ ( cd $$pkg && if [ -f install-runtime.mjs ]; then node install-runtime.mjs; else npm install --no-audit --no-fund; fi && export BREFWIZ_SDK_EVIDENCE="$$(mktemp -d)" FAULT_PEER="$(abspath $(or $(CARGO_TARGET_DIR),target))/debug/fault-peer" && npm run test && npm run --if-present test:bare-host ) 2>&1 && rc=0 || rc=$$?; echo $$rc > "$$rcf"; } | tee "$$log"; \
		rc=$$(cat "$$rcf"); rm -f "$$rcf"; \
		if [ "$$rc" = 0 ]; then \
			rm -f "$$log"; \
		else \
			if [ -d "$$pkg/src/generated" ]; then for f in $$pkg/src/generated/*.ts; do [ -e "$$f" ] || continue; echo "==> $$f"; cat "$$f"; done; fi; \
			echo "TEST-FAIL $$pkg exit=$$rc"; \
			grep -nE '^(error|warning: unused)|could not compile|signal|Killed' "$$log" | head -40; \
			tail -n 120 "$$log"; rm -f "$$log"; exit 1; \
		fi; \
	done

ts-lint: ## Lint TypeScript packages (format check + biome)
	@date -u '+ts-stage %FT%TZ ts-lint'
	@set -e; for pkg in $(TS_PACKAGES); do \
		( cd $$pkg && npm install --no-audit --no-fund ); \
	done

.PHONY: pre-commit
pre-commit: ci-format ci-lint ci-test ci-changelog canonical-check cds-lint ## Run all pre-commit checks (ADR-0021)

.PHONY: ci-changelog
ci-changelog: ## CI: verify CHANGELOG.md has entry for current package version (ADR-0021)
	# The canonical check ships in the runner image (ci-internal bakes
	# ci-workflows at /opt/ci-workflows), so it moves with the fleet on a
	# ci-workflows merge. Curling raw.githubusercontent.com pinned this repo
	# to a pre-relocation copy on GitHub and made a lint gate depend on
	# public network reachability.
	@bash /opt/ci-workflows/ci-scripts/check-release-changelog.sh

.PHONY: ci-sdk-autogenerate
ci-sdk-autogenerate: ts-types-generate ## Generate canonical TypeScript typed-field protobuf messages and the api-bones-types sources
	cd api-bones-connect-ts && npm install --no-audit --no-fund && buf generate
	cd tests/typescript && npm install --no-audit --no-fund && buf generate
	: 'The test service wrapper links the built sdk-runtime package, which links otel.'
	cd api-bones-otel && npm install --no-audit --no-fund && npm run build
	cd api-bones-i18n-ts && npm install --no-audit --no-fund && npm run build
	cd api-bones-sdk-runtime-ts && npm install --no-audit --no-fund && npm run build
	: 'The wrapper reads the test contract descriptor set, which the test service package'
	: 'writes on build once connect is built.'
	cd api-bones-connect-ts && npm install --no-audit --no-fund && npm run build
	cd api-bones-test-service-ts && npm install --no-audit --no-fund && npm run build
	: 'Both wrappers build even when one is refused, so one run states every size record to commit.'
	rc=0; \
	$(SDK_GEN) wrapper build-ts --crate tests/l2 --descriptor api-bones-test-service-ts/dist/contract.binpb --out api-bones-test-service-sdk-ts || rc=1; \
	$(SDK_GEN) wrapper build-ts --crate tests/l2-opener --descriptor api-bones-test-service-ts/dist/contract.binpb --out api-bones-test-service-opener-ts || rc=1; \
	exit $$rc
