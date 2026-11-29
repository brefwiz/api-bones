# SPDX-License-Identifier: MIT
# The proof of one target of the sdk-call surface: `make sdk-call-<lang>`.
#
# The suite of a target is generated from the compiled program and the goldens
# (`api-bones-sdk-call-gen tests <lang>`), compiled against the packaged artifact and
# run serially against the one fixture server every lane shares. It writes
# $(SDK_CALL_EVIDENCE)/<lang>/sdk-provenance.jsonl, and the evidence check
# holds that file and the committed manifest to the seven rules of green. The
# evidence is tarred to target/sdk-call-evidence-<lang>.tar.gz whether the run
# passed or not, so the CI step that uploads it always finds a file.
#
# A suite reads what it cannot know from the environment this recipe sets:
# SDK_CALL_FIXTURE (the fixture's base URL), SDK_CALL_TARGET, SDK_CALL_PACKAGE,
# SDK_CALL_PACKAGE_VERSION, SDK_CALL_ARTIFACT_KIND, SDK_CALL_ARTIFACT_SHA256,
# SDK_CALL_GENERATED_SHA256, SDK_CALL_MANIFEST_SHA256 and SDK_CALL_COMMIT.
# SDK_CALL_WRAPPER names the generated wrapper source directory the package is rebuilt
# from; the nightly mutation canary points it at a mutated copy.

SDK_CALL_LANGS := kotlin typescript
SDK_CALL_ROOT := tests/sdk-call
SDK_CALL_WORK := target/sdk-call
SDK_CALL_EVIDENCE := $(or $(BREFWIZ_SDK_EVIDENCE),target/sdk-evidence)
SDK_CALL_PORT ?= 18080
SDK_CALL_FIXTURE_URL := http://127.0.0.1:$(SDK_CALL_PORT)
SDK_CALL_FIXTURE_BIN ?= $(abspath $(or $(CARGO_TARGET_DIR),target))/debug/sdk-call-fixture
SDK_CALL_FIXTURE_LOG = $(SDK_CALL_WORK)/fixture.log
# Starts the fixture, waits until it prints its SDK_CALL_FIXTURE= line, and
# stops it when the recipe shell exits.
SDK_CALL_FIXTURE_UP = mkdir -p $(SDK_CALL_WORK); \
	SDK_CALL_FIXTURE_BIND=127.0.0.1:$(SDK_CALL_PORT) $(SDK_CALL_FIXTURE_BIN) >$(SDK_CALL_FIXTURE_LOG) 2>&1 & fixture=$$!; \
	trap 'kill $$fixture 2>/dev/null' EXIT; \
	ready=0; for _ in $$(seq 1 50); do grep -q '^SDK_CALL_FIXTURE=' $(SDK_CALL_FIXTURE_LOG) 2>/dev/null && { ready=1; break; }; kill -0 $$fixture 2>/dev/null || break; sleep 0.2; done; \
	test $$ready = 1 || { echo "sdk-call: fixture did not serve 127.0.0.1:$(SDK_CALL_PORT) within 10s"; cat $(SDK_CALL_FIXTURE_LOG); exit 1; }
# The jars the Kotlin suite runs against, baked into the CI image.
SDK_CALL_JARS ?= /opt/jvm-sdk-lane
SDK_CALL_CP = $(shell printf '%s:' $(SDK_CALL_JARS)/*.jar)

# The target of SPEC.md each language proves and the package it consumes.
SDK_CALL_TARGET_kotlin := kotlin
SDK_CALL_PACKAGE_kotlin := com.brefwiz.apibones.testservice
SDK_CALL_TARGET_typescript := typescript
SDK_CALL_PACKAGE_typescript := @brefwiz/api-bones-test-service-sdk
SDK_CALL_PACKAGE_VERSION_kotlin := $(shell sed -n 's/^version = "\(.*\)"/\1/p' tests/l2/Cargo.toml | head -n 1)
# Read in the recipe, from the manifest as JSON: the wrapper build rewrites it
# (keys sorted), and it does so after make parsed this file.
SDK_CALL_PACKAGE_VERSION_typescript = $$(node -p 'require("$(CURDIR)/api-bones-test-service-sdk-ts/package.json").version')

.PHONY: sdk-call sdk-call-guard sdk-call-direct sdk-call-record sdk-call-tracked-guard sdk-call-generate $(addprefix sdk-call-generate-,$(SDK_CALL_LANGS)) $(addprefix sdk-call-,$(SDK_CALL_LANGS)) sdk-mutation-canary-kotlin sdk-mutation-canary-typescript

sdk-call-guard: ## Prove the evidence check and the mutation canary go red before they gate a target
	PYTHONDONTWRITEBYTECODE=1 python3 -I scripts/sdk-evidence-check-selftest.py
	PYTHONDONTWRITEBYTECODE=1 python3 -I scripts/sdk-mutation-canary-selftest.py

sdk-call: $(addprefix sdk-call-,$(SDK_CALL_LANGS)) sdk-call-tracked-guard ## Prove every target of the sdk-call surface

# The generated suite and manifest of each language must equal what the
# generator writes from tests/sdk-call/features and the members file now.
# SDK_CALL_REGENERATE=1 rewrites them instead.
sdk-call-generate-kotlin: ## Check, or with SDK_CALL_REGENERATE=1 write, the generated kotlin suite and its manifest
	$(SDK_CALL_GEN) tests kotlin $(if $(SDK_CALL_REGENERATE),,--check)

sdk-call-generate-typescript: ## Check, or with SDK_CALL_REGENERATE=1 write, the generated typescript suite and its manifest
	$(SDK_CALL_GEN) tests typescript $(if $(SDK_CALL_REGENERATE),,--check)

sdk-call-generate: $(addprefix sdk-call-generate-,$(SDK_CALL_LANGS)) sdk-call-tracked-guard ## Check the generated suite of every language against the features

sdk-call-direct: ## Run the sdk-call contract through the direct lane, recording the goldens
	SDK_CALL_GOLDEN=record cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --test sdk_call

# The direct lane records the goldens, the only run that does; the generator,
# the ffi lane and every sdk-call-<lang> suite read them. Both trees are
# rewritten and tarred even when a step fails, so one run yields every artifact
# there is to commit. The generator's own suite snapshots are recorded and
# tarred the same way.
SDK_GEN_FIXTURES := api-bones-sdk-call-gen/tests/fixtures
SDK_GEN_SNAPSHOTS := tests-kotlin/expected tests-ts/expected

sdk-call-record: ## Record the goldens, write every generated suite and the generator snapshots and tar them
	@mkdir -p target && rm -f target/sdk-goldens.tar.gz target/sdk-generated.tar.gz target/sdk-gen-snapshots.tar.gz
	@set -u; status=0; \
	$(MAKE) --no-print-directory sdk-call-direct || status=1; \
	if [ -d $(SDK_CALL_ROOT)/golden ]; then tar -czf target/sdk-goldens.tar.gz -C $(SDK_CALL_ROOT) golden || status=1; fi; \
	SDK_CALL_MANIFEST=record cargo test --locked --no-fail-fast -p api-bones-sdk-call-contract-rust --lib the_committed_manifest_is_what_the_corpus_renders || status=1; \
	trees=""; \
	if [ -e $(SDK_CALL_ROOT)/census-manifest.json ]; then trees=census-manifest.json; fi; \
	for lang in $(SDK_CALL_LANGS); do \
		$(MAKE) --no-print-directory SDK_CALL_REGENERATE=1 sdk-call-generate-$$lang || status=1; \
		for tree in $$lang/generated $$lang/census-manifest.json; do \
			if [ -e $(SDK_CALL_ROOT)/$$tree ]; then trees="$$trees $$tree"; fi; \
		done; \
	done; \
	if [ -n "$$trees" ]; then tar -czf target/sdk-generated.tar.gz -C $(SDK_CALL_ROOT) $$trees || status=1; fi; \
	SDK_GEN_UPDATE_FIXTURES=1 cargo test --locked --no-fail-fast -p api-bones-sdk-call-gen --test golden tests_kotlin::the_generated_suite_is_the_snapshot && SDK_GEN_UPDATE_FIXTURES=1 cargo test --locked --no-fail-fast -p api-bones-sdk-call-gen --test golden tests_ts::the_generated_suite_is_the_snapshot || status=1; \
	snapshots=""; \
	for tree in $(SDK_GEN_SNAPSHOTS); do \
		if [ -d $(SDK_GEN_FIXTURES)/$$tree ]; then snapshots="$$snapshots $$tree"; fi; \
	done; \
	if [ -n "$$snapshots" ]; then tar -czf target/sdk-gen-snapshots.tar.gz -C $(SDK_GEN_FIXTURES) $$snapshots || status=1; fi; \
	exit $$status

# sdk-call-record rewrites these trees, so a check run after it compares them
# with themselves. Only the committed state can turn them green: each must be
# tracked and unchanged.
sdk-call-tracked-guard: ## Fail unless the goldens, every generated suite and the generator snapshots are committed as they are on disk
	@status=0; \
	for tree in $(SDK_CALL_ROOT)/golden $(SDK_CALL_ROOT)/census-manifest.json $(foreach lang,$(SDK_CALL_LANGS),$(SDK_CALL_ROOT)/$(lang)/generated $(SDK_CALL_ROOT)/$(lang)/census-manifest.json) $(addprefix $(SDK_GEN_FIXTURES)/,$(SDK_GEN_SNAPSHOTS)); do \
		if [ -z "$$(git ls-files -- $$tree)" ]; then \
			echo "sdk-call-tracked-guard: untracked: $$tree"; status=1; \
		elif [ -n "$$(git status --porcelain --untracked-files=all -- $$tree)" ]; then \
			echo "sdk-call-tracked-guard: differs from the committed state: $$tree"; \
			git status --short --untracked-files=all -- $$tree | head -20; status=1; \
		fi; \
	done; \
	test $$status = 0 || echo "sdk-call-tracked-guard: unpack target/sdk-goldens.tar.gz and target/sdk-generated.tar.gz with tar -xzf into $(SDK_CALL_ROOT), and target/sdk-gen-snapshots.tar.gz into $(SDK_GEN_FIXTURES), and commit them"; \
	exit $$status

sdk-call-kotlin: export CARGO_PROFILE_DEV_DEBUG := 0
sdk-call-kotlin: export CARGO_PROFILE_TEST_DEBUG := 0
sdk-call-kotlin: sdk-call-guard sdk-call-generate-kotlin ## Generate, build and run the kotlin suite against the packaged artifact, then hold its evidence to the seven rules
	$(E2E_COMPILE_SKIP) cargo build --locked --keep-going -q -p api-bones-sdk-call-fixture --bin sdk-call-fixture
	rm -rf $(SDK_CALL_WORK)/kotlin $(SDK_CALL_EVIDENCE)/kotlin
	mkdir -p $(SDK_CALL_WORK)/kotlin $(SDK_CALL_EVIDENCE)/kotlin
	@set -u; status=0; \
	$(SDK_CALL_FIXTURE_UP); \
	$(MAKE) --no-print-directory sdk-call-run-kotlin || status=$$?; \
	tar -czf target/sdk-call-evidence-kotlin.tar.gz -C $(SDK_CALL_EVIDENCE)/kotlin . ; \
	test $$status = 0 && python3 -I scripts/sdk-evidence-check.py --evidence $(SDK_CALL_EVIDENCE)/kotlin/sdk-provenance.jsonl --manifest $(SDK_CALL_ROOT)/kotlin/census-manifest.json --target $(SDK_CALL_TARGET_kotlin) --package $(SDK_CALL_PACKAGE_kotlin) || status=1; \
	exit $$status

sdk-call-typescript: export CARGO_PROFILE_DEV_DEBUG := 0
sdk-call-typescript: export CARGO_PROFILE_TEST_DEBUG := 0
sdk-call-typescript: sdk-call-guard sdk-call-generate-typescript ## Generate, build and run the typescript suite against the packaged artifact, then hold its evidence to the seven rules
	$(E2E_COMPILE_SKIP) cargo build --locked --keep-going -q -p api-bones-sdk-call-fixture --bin sdk-call-fixture
	rm -rf $(SDK_CALL_WORK)/typescript $(SDK_CALL_EVIDENCE)/typescript
	mkdir -p $(SDK_CALL_WORK)/typescript $(SDK_CALL_EVIDENCE)/typescript
	@set -u; status=0; \
	$(SDK_CALL_FIXTURE_UP); \
	$(MAKE) --no-print-directory sdk-call-run-typescript || status=$$?; \
	tar -czf target/sdk-call-evidence-typescript.tar.gz -C $(SDK_CALL_EVIDENCE)/typescript . ; \
	test $$status = 0 && python3 -I scripts/sdk-evidence-check.py --evidence $(SDK_CALL_EVIDENCE)/typescript/sdk-provenance.jsonl --manifest $(SDK_CALL_ROOT)/typescript/census-manifest.json --target $(SDK_CALL_TARGET_typescript) --package $(SDK_CALL_PACKAGE_typescript) || status=1; \
	exit $$status

SDK_CALL_ENV = SDK_CALL_FIXTURE=$(SDK_CALL_FIXTURE_URL) BREFWIZ_SDK_EVIDENCE=$(SDK_CALL_EVIDENCE)/$(1) \
	SDK_CALL_TARGET=$(SDK_CALL_TARGET_$(1)) SDK_CALL_PACKAGE=$(SDK_CALL_PACKAGE_$(1)) \
	SDK_CALL_PACKAGE_VERSION=$(SDK_CALL_PACKAGE_VERSION_$(1)) \
	SDK_CALL_MANIFEST_SHA256=$$(sha256sum $(SDK_CALL_ROOT)/$(1)/census-manifest.json | cut -d' ' -f1) \
	SDK_CALL_COMMIT=$$(git rev-parse HEAD)

# Kotlin: the wrapper is generated from the test service's Layer 2 and packaged
# into one jar with the linux-x86_64 library, which the generated JUnit4 file
# consumes. The suite sees no Rust testkit.
.PHONY: sdk-call-run-kotlin
sdk-call-run-kotlin:
	@for jar in junit-4.13.2 hamcrest-core-1.3 kotlin-test- kotlin-test-junit-; do ls $(SDK_CALL_JARS)/$$jar*.jar >/dev/null 2>&1 || { echo "sdk-call-kotlin: $(SDK_CALL_JARS) holds no $$jar jar; the CI image bakes it"; exit 1; }; done
	@test -f $(LANE_DESCRIPTOR) || { echo "sdk-call-kotlin: $(LANE_DESCRIPTOR) is missing; ci-sdk-autogenerate writes it"; exit 1; }
	$(E2E_COMPILE_SKIP) cargo build --locked --keep-going -q -p api-bones-test-service-l2 --features uniffi,sdk-all
	mkdir -p $(SDK_CALL_WORK)/kotlin/classes $(SDK_CALL_WORK)/kotlin/proto-java $(SDK_CALL_WORK)/kotlin/proto-kotlin
	@set -eu; \
	lib="$(TEST_SERVICE_L2_LIB)"; \
	wrapper="$${SDK_CALL_WRAPPER:-}"; \
	if [ -z "$$wrapper" ]; then \
		$(UNIFFI_BINDGEN) generate --library "$$lib" --language kotlin --out-dir $(SDK_CALL_WORK)/kotlin/bindings; \
		$(SDK_GEN) wrapper kotlin --crate tests/l2 --spec $(LANE_WRAPPER_SPEC) --descriptor $(LANE_DESCRIPTOR) --bindings $(SDK_CALL_WORK)/kotlin/bindings --out $(SDK_CALL_WORK)/kotlin/wrapper; \
		wrapper=$(SDK_CALL_WORK)/kotlin/wrapper/src/main/kotlin; \
	fi; \
	protoc $(foreach root,$(LANE_PROTO_ROOTS),-I $(root)) --java_out=$(SDK_CALL_WORK)/kotlin/proto-java --kotlin_out=$(SDK_CALL_WORK)/kotlin/proto-kotlin $$(find $(LANE_PROTO_ROOTS) -name '*.proto'); \
	javac -nowarn -cp "$(SDK_CALL_CP)" -d $(SDK_CALL_WORK)/kotlin/classes $$(find $(SDK_CALL_WORK)/kotlin/proto-java -name '*.java'); \
	JAVA_OPTS=-Xmx3g kotlinc -nowarn -cp "$(SDK_CALL_CP)$(SDK_CALL_WORK)/kotlin/classes" -d $(SDK_CALL_WORK)/kotlin/package.jar "$$wrapper" $(SDK_CALL_WORK)/kotlin/proto-kotlin; \
	mkdir -p $(SDK_CALL_WORK)/kotlin/native/linux-x86-64 && cp "$$lib" $(SDK_CALL_WORK)/kotlin/native/linux-x86-64/; \
	jar uf $(SDK_CALL_WORK)/kotlin/package.jar -C $(SDK_CALL_WORK)/kotlin/native .; \
	JAVA_OPTS=-Xmx3g kotlinc -nowarn -cp "$(SDK_CALL_CP)$(SDK_CALL_WORK)/kotlin/package.jar:$(SDK_CALL_WORK)/kotlin/classes" -d $(SDK_CALL_WORK)/kotlin/tests $(SDK_CALL_ROOT)/kotlin/generated $(SDK_CALL_ROOT)/native/SegmentsTest.kt; \
	$(call SDK_CALL_ENV,kotlin) SDK_CALL_ARTIFACT_KIND=jar SDK_CALL_ARTIFACT_SHA256=$$(sha256sum $(SDK_CALL_WORK)/kotlin/package.jar | cut -d' ' -f1) \
		SDK_CALL_GENERATED_SHA256=$$(cat $$(find $(SDK_CALL_ROOT)/kotlin/generated -type f | LC_ALL=C sort) | sha256sum | cut -d' ' -f1) \
		java -cp "$(SDK_CALL_CP)$(SDK_CALL_WORK)/kotlin/package.jar:$(SDK_CALL_WORK)/kotlin/classes:$(SDK_CALL_WORK)/kotlin/tests" org.junit.runner.JUnitCore $$(cd $(SDK_CALL_WORK)/kotlin/tests && find . -name '*Test.class' | sed 's|^\./||; s|\.class$$||; s|/|.|g')

# TypeScript: the suite consumes the `npm pack` tarball of the package, run by
# node:test one test at a time with the collector exposed.
.PHONY: sdk-call-run-typescript
# With SDK_CALL_WRAPPER the package is rebuilt from that copy of the generated
# wrapper sources, reusing the installed dependencies of the real package.
sdk-call-run-typescript:
	mkdir -p $(SDK_CALL_WORK)/typescript
	@set -eu; \
	real="$(CURDIR)/api-bones-test-service-sdk-ts"; pkg="$$real"; \
	if [ -n "$${SDK_CALL_WRAPPER:-}" ]; then \
		pkg="$(CURDIR)/$(SDK_CALL_WORK)/typescript/package"; \
		rm -rf "$$pkg"; mkdir -p "$$pkg/src"; \
		cp "$$real/package.json" "$$real/tsconfig.json" "$$real/LICENSE" "$$pkg/"; \
		cp -R "$$SDK_CALL_WRAPPER" "$$pkg/src/generated"; \
		ln -s "$$real/node_modules" "$$pkg/node_modules"; \
		( cd "$$pkg" && npm run --silent build ); \
	fi; \
	( cd "$$pkg" && npm pack --silent --pack-destination $(CURDIR)/$(SDK_CALL_WORK)/typescript > $(CURDIR)/$(SDK_CALL_WORK)/typescript/tarball ); \
	tarball="$(CURDIR)/$(SDK_CALL_WORK)/typescript/$$(cat $(SDK_CALL_WORK)/typescript/tarball)"; \
	rm -rf $(SDK_CALL_WORK)/typescript/suite; \
	cp -R $(SDK_CALL_ROOT)/typescript/generated $(SDK_CALL_WORK)/typescript/suite; \
	cp $(SDK_CALL_ROOT)/native/segments.test.ts $(SDK_CALL_WORK)/typescript/suite/; \
	cd $(SDK_CALL_WORK)/typescript/suite && npm install --silent --no-audit --no-fund "$$tarball" && cd $(CURDIR); \
	$(call SDK_CALL_ENV,typescript) SDK_CALL_ARTIFACT_KIND=npm-tarball SDK_CALL_ARTIFACT_SHA256=$$(sha256sum "$$tarball" | cut -d' ' -f1) \
		SDK_CALL_GENERATED_SHA256=$$(cat $$(find $(SDK_CALL_ROOT)/typescript/generated -type f | LC_ALL=C sort) | sha256sum | cut -d' ' -f1) \
		node --expose-gc --test --test-force-exit --test-isolation=none --test-concurrency=1 --test-timeout=90000 $(SDK_CALL_WORK)/typescript/suite/*.test.ts

# Nightly: every mutation of the generated wrapper must turn a scenario red by
# assertion. It rebuilds the package for each one, so it never runs on a push.
sdk-mutation-canary-kotlin: sdk-call-guard ## Rebuild the Kotlin package from each mutated wrapper; every mutation must turn a scenario red
	cargo build --locked --keep-going -q -p api-bones-sdk-call-fixture --bin sdk-call-fixture
	cargo run --locked -q -p api-bones-sdk-ffi --features bindgen-cli --bin uniffi-bindgen -- generate --library "$(abspath $(or $(CARGO_TARGET_DIR),target))/debug/libapi_bones_test_service_l2.$(FFI_LIB_EXT)" --language kotlin --out-dir $(SDK_CALL_WORK)/mutation/bindings
	cargo run --locked -q -p api-bones-sdk-gen -- wrapper kotlin --crate tests/l2 --spec $(LANE_WRAPPER_SPEC) --descriptor $(LANE_DESCRIPTOR) --bindings $(SDK_CALL_WORK)/mutation/bindings --out $(SDK_CALL_WORK)/mutation/wrapper
	@set -u; status=0; \
	$(SDK_CALL_FIXTURE_UP); \
	python3 -I scripts/sdk-mutation-canary.py --lang kotlin --wrapper $(SDK_CALL_WORK)/mutation/wrapper/src/main/kotlin --work $(SDK_CALL_WORK)/mutation/work --report target/mutation-report-kotlin.json \
		-- $(MAKE) --no-print-directory sdk-call-run-kotlin || status=$$?; \
	exit $$status

# The TypeScript wrapper sources are already written by ci-sdk-autogenerate;
# each mutation is built into a package of its own beside the real one.
sdk-mutation-canary-typescript: sdk-call-guard ## Rebuild the TypeScript package from each mutated wrapper; every mutation must turn a scenario red
	@test -d api-bones-test-service-sdk-ts/src/generated || { echo "sdk-mutation-canary-typescript: the wrapper sources are missing; ci-sdk-autogenerate writes them"; exit 1; }
	cargo build --locked --keep-going -q -p api-bones-sdk-call-fixture --bin sdk-call-fixture
	@set -u; status=0; \
	$(SDK_CALL_FIXTURE_UP); \
	python3 -I scripts/sdk-mutation-canary.py --lang typescript --wrapper api-bones-test-service-sdk-ts/src/generated --work $(SDK_CALL_WORK)/mutation-typescript/work --report target/mutation-report-typescript.json \
		-- $(MAKE) --no-print-directory sdk-call-run-typescript || status=$$?; \
	exit $$status
