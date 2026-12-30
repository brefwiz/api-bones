# SPDX-License-Identifier: MIT
# The proof of one target of the sdk-call surface: `make sdk-call-<lang>`.
#
# The suite of a target is generated from the compiled program and the goldens
# (`api-bones-sdk-call-gen tests <lang>`), compiled against the packaged artifact and
# run serially against the one fixture server every lane shares. It writes
# $(SDK_CALL_EVIDENCE)/<lang>/sdk-provenance.jsonl, and the evidence check
# holds that file and the committed manifest to the eight rules of green. The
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

.PHONY: sdk-call sdk-call-guard sdk-call-record sdk-call-record-generated sdk-call-tracked-guard sdk-call-generate $(addprefix sdk-call-generate-,$(SDK_CALL_LANGS)) $(addprefix sdk-call-,$(SDK_CALL_LANGS)) sdk-mutation-canary-kotlin sdk-mutation-canary-typescript sdk-call-generate-typescript-browser sdk-call-typescript-browser sdk-call-run-typescript-browser

sdk-call-guard: ## Prove the evidence check, the mutation canary and the packed install go red before they gate a target
	PYTHONDONTWRITEBYTECODE=1 python3 -I scripts/sdk-evidence-check-selftest.py
	PYTHONDONTWRITEBYTECODE=1 python3 -I scripts/sdk-mutation-canary-selftest.py
	node scripts/sdk-install-packed-selftest.mjs
	node --test scripts/npm-lock-canonical.test.mjs

sdk-call: $(addprefix sdk-call-,$(SDK_CALL_LANGS)) sdk-call-tracked-guard ## Prove every target of the sdk-call surface

# The generated suite and manifest of each language must equal what the
# generator writes from tests/sdk-call/features and the members file now.
# SDK_CALL_REGENERATE=1 rewrites them instead.
sdk-call-generate-kotlin: ## Check, or with SDK_CALL_REGENERATE=1 write, the generated kotlin suite and its manifest
	$(SDK_CALL_GEN) tests kotlin $(if $(SDK_CALL_REGENERATE),,--check)

sdk-call-generate-typescript: ## Check, or with SDK_CALL_REGENERATE=1 write, the generated typescript suite and its manifest
	$(SDK_CALL_GEN) tests typescript $(if $(SDK_CALL_REGENERATE),,--check)

# The browser host surface (sdk-browser-host): its features live under
# tests/sdk-browser, its native member names in the browser-host members file.
SDK_BROWSER_ROOT := tests/sdk-browser
SDK_BROWSER_MEMBERS := docs/sdkspec-browser-host.members.toml
SDK_BROWSER_GEN_ARGS = tests typescript --host browser --root $(SDK_BROWSER_ROOT) --members $(SDK_BROWSER_MEMBERS)

sdk-call-generate-typescript-browser: ## Check, or with SDK_CALL_REGENERATE=1 write, the generated browser suite and its manifest
	$(SDK_CALL_GEN) $(SDK_BROWSER_GEN_ARGS) $(if $(SDK_CALL_REGENERATE),,--check)

sdk-call-generate: $(addprefix sdk-call-generate-,$(SDK_CALL_LANGS)) sdk-call-tracked-guard ## Check the generated suite of every language against the features

# The generator and every sdk-call-<lang> suite read the goldens and the
# manifest that e2e-sdk-call-rust records (mk/e2e-fanout.mk). The generated
# trees are rewritten and tarred even when a step fails, so one run yields every
# artifact there is to commit. The generator's own suite snapshots are recorded
# and tarred the same way.
SDK_GEN_FIXTURES := api-bones-sdk-call-gen/tests/fixtures
SDK_GEN_SNAPSHOTS := tests-kotlin/expected tests-ts/expected
# The wrapper goldens of api-bones-sdk-gen (kotlin, swift, typescript), recorded
# by its wrapper_*_golden tests under SDK_GEN_UPDATE_FIXTURES and tarred
# relative to SDK_GEN_WRAPPER_FIXTURES.
SDK_GEN_WRAPPER_FIXTURES := api-bones-sdk-gen/tests/fixtures
SDK_GEN_WRAPPER_GOLDENS := wrapper-kotlin wrapper-swift/golden wrapper-ts

sdk-call-record-generated: ## Write every generated suite, the browser suite included, and tar them
	@mkdir -p target && rm -f target/sdk-generated.tar.gz target/sdk-browser-generated.tar.gz
	@set -u; status=0; \
	trees=""; \
	if [ -e $(SDK_CALL_ROOT)/census-manifest.json ]; then trees=census-manifest.json; fi; \
	for lang in $(SDK_CALL_LANGS); do \
		$(MAKE) --no-print-directory SDK_CALL_REGENERATE=1 sdk-call-generate-$$lang || status=1; \
		for tree in $$lang/generated $$lang/census-manifest.json; do \
			if [ -e $(SDK_CALL_ROOT)/$$tree ]; then trees="$$trees $$tree"; fi; \
		done; \
	done; \
	if [ -n "$$trees" ]; then tar -czf target/sdk-generated.tar.gz -C $(SDK_CALL_ROOT) $$trees || status=1; fi; \
	$(MAKE) --no-print-directory SDK_CALL_REGENERATE=1 sdk-call-generate-typescript-browser || status=1; \
	if [ -d $(SDK_BROWSER_ROOT)/typescript ]; then tar -czf target/sdk-browser-generated.tar.gz -C $(SDK_BROWSER_ROOT) typescript/generated typescript/census-manifest.json || status=1; fi; \
	exit $$status

sdk-call-record: ## Write every generated suite, the generator snapshots and the wrapper goldens and tar them
	@mkdir -p target && rm -f target/sdk-gen-snapshots.tar.gz target/sdk-gen-wrapper-goldens.tar.gz
	@set -u; status=0; failed=""; \
	$(MAKE) --no-print-directory sdk-call-record-generated || { echo "sdk-call-record: FAILED generated suites"; failed="$$failed generated-suites"; status=1; }; \
	SDK_GEN_UPDATE_FIXTURES=1 cargo test --locked --no-fail-fast -p api-bones-sdk-call-gen --test golden tests_kotlin::the_generated_suite_is_the_snapshot || { echo "sdk-call-record: FAILED kotlin snapshot"; failed="$$failed kotlin-snapshot"; status=1; }; \
	SDK_GEN_UPDATE_FIXTURES=1 cargo test --locked --no-fail-fast -p api-bones-sdk-call-gen --test golden tests_ts::the_generated_suite_is_the_snapshot || { echo "sdk-call-record: FAILED ts snapshot"; failed="$$failed ts-snapshot"; status=1; }; \
	snapshots=""; \
	for tree in $(SDK_GEN_SNAPSHOTS); do \
		if [ -d $(SDK_GEN_FIXTURES)/$$tree ]; then snapshots="$$snapshots $$tree"; fi; \
	done; \
	if [ -n "$$snapshots" ]; then tar -czf target/sdk-gen-snapshots.tar.gz -C $(SDK_GEN_FIXTURES) $$snapshots || { failed="$$failed snapshots-tar"; status=1; }; fi; \
	for test in wrapper_kotlin_golden wrapper_swift_golden wrapper_ts_golden; do \
		SDK_GEN_UPDATE_FIXTURES=1 cargo test --locked --no-fail-fast -p api-bones-sdk-gen --test $$test _golden_one || { echo "sdk-call-record: FAILED $$test"; failed="$$failed $$test"; status=1; }; \
	done; \
	tar -czf target/sdk-gen-wrapper-goldens.tar.gz -C $(SDK_GEN_WRAPPER_FIXTURES) $(SDK_GEN_WRAPPER_GOLDENS) || { failed="$$failed wrapper-goldens-tar"; status=1; }; \
	[ -z "$$failed" ] || echo "sdk-call-record: failed steps:$$failed" >&2; \
	exit $$status

# sdk-call-record rewrites these trees, so a check run after it compares them
# with themselves. Only the committed state can turn them green: each must be
# tracked and unchanged.
sdk-call-tracked-guard: ## Fail unless the goldens, every generated suite, the generator snapshots, the wrapper goldens and the browser lane lockfile are committed as they are on disk
	@status=0; \
	for tree in $(SDK_CALL_ROOT)/golden $(SDK_CALL_ROOT)/census-manifest.json $(foreach lang,$(SDK_CALL_LANGS),$(SDK_CALL_ROOT)/$(lang)/generated $(SDK_CALL_ROOT)/$(lang)/census-manifest.json) $(SDK_BROWSER_ROOT)/typescript/generated $(SDK_BROWSER_ROOT)/typescript/census-manifest.json $(SDK_BROWSER_ROOT)/typescript/package-lock.json $(addprefix $(SDK_GEN_FIXTURES)/,$(SDK_GEN_SNAPSHOTS)) $(addprefix $(SDK_GEN_WRAPPER_FIXTURES)/,$(SDK_GEN_WRAPPER_GOLDENS)); do \
		if [ -z "$$(git ls-files -- $$tree)" ]; then \
			echo "sdk-call-tracked-guard: untracked: $$tree"; status=1; \
		elif [ -n "$$(git status --porcelain --untracked-files=all -- $$tree)" ]; then \
			echo "sdk-call-tracked-guard: differs from the committed state: $$tree"; \
			git status --short --untracked-files=all -- $$tree | head -20; status=1; \
		fi; \
	done; \
	test $$status = 0 || echo "sdk-call-tracked-guard: unpack target/sdk-goldens.tar.gz and target/sdk-generated.tar.gz with tar -xzf into $(SDK_CALL_ROOT), and target/sdk-gen-snapshots.tar.gz into $(SDK_GEN_FIXTURES), and target/sdk-gen-wrapper-goldens.tar.gz into $(SDK_GEN_WRAPPER_FIXTURES), and target/sdk-browser-generated.tar.gz into $(SDK_BROWSER_ROOT), and ./package-lock.json of target/sdk-call-evidence-typescript-browser.tar.gz into $(SDK_BROWSER_ROOT)/typescript, and commit them; in CI the first five are results of job gate-e2e-0"; \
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

# The browser host proof: the generated suite of sdk_browser_host.feature runs
# its SDK calls in headless Chromium through @brefwiz/page-bridge, driven by the
# Cucumber lane tests/sdk-browser/typescript. The browser is the CI image's, never fetched
# here. The real fixture runs on the page origin and a second service origin;
# the runner starts both. Evidence goes to $(SDK_CALL_EVIDENCE)/typescript-browser.
# The run records the lock package.json resolves to, its mirror URLs moved to
# the public registry, into the evidence, restores the committed lockfile and
# installs from that one alone; sdk-call-tracked-guard holds the recorded lock
# to the committed copy.
# The lock links the in-tree runtime. The run unpacks over those links the
# wrapper tarball and a copy of the runtime built from that tree and packed at
# the wrapper's peer floor; sdk-install-packed.mjs satisfies their
# dependencies from the installed lockfiles alone.
SDK_BROWSER_PATH_NAMES := chromium chromium-browser google-chrome-stable
# Playwright images keep Chromium outside PATH, under PLAYWRIGHT_BROWSERS_PATH.
SDK_BROWSER_GLOB = $(or $(PLAYWRIGHT_BROWSERS_PATH),/ms-playwright)/chromium-*/chrome-linux*/chrome
SDK_BROWSER_CHROMIUM ?= $(shell { for n in $(SDK_BROWSER_PATH_NAMES); do command -v $$n; done; ls -d $(SDK_BROWSER_GLOB); } 2>/dev/null | head -n 1)

sdk-call-typescript-browser: export CARGO_PROFILE_DEV_DEBUG := 0
sdk-call-typescript-browser: export CARGO_PROFILE_TEST_DEBUG := 0
sdk-call-typescript-browser: sdk-call-guard sdk-call-generate-typescript-browser ## Run the generated browser suite: B01-B09 in headless Chromium against the packaged artifact
	$(E2E_COMPILE_SKIP) cargo build --locked --keep-going -q -p api-bones-sdk-call-fixture --bin sdk-call-fixture
	rm -rf $(SDK_CALL_WORK)/typescript-browser $(SDK_CALL_EVIDENCE)/typescript-browser
	mkdir -p $(SDK_CALL_WORK)/typescript-browser $(SDK_CALL_EVIDENCE)/typescript-browser
	@set -u; status=0; \
	$(MAKE) --no-print-directory sdk-call-run-typescript-browser || status=$$?; \
	tar -czf target/sdk-call-evidence-typescript-browser.tar.gz -C $(SDK_CALL_EVIDENCE)/typescript-browser . ; \
	exit $$status

sdk-call-run-typescript-browser:
	@test -n "$(SDK_BROWSER_CHROMIUM)" || { echo "sdk-call-typescript-browser: SDK_BROWSER_CHROMIUM is unset and no Chromium was found: searched PATH for $(SDK_BROWSER_PATH_NAMES), then $(SDK_BROWSER_GLOB)"; exit 1; }
	@set -eu; \
	work="$(CURDIR)/$(SDK_CALL_WORK)/typescript-browser"; \
	lane="$(CURDIR)/$(SDK_BROWSER_ROOT)/typescript"; \
	real="$(CURDIR)/api-bones-test-service-sdk-ts"; \
	( cd "$$real" && npm pack --silent --pack-destination "$$work" > "$$work/tarball" ); \
	tarball="$$work/$$(cat $$work/tarball)"; \
	rt="$(CURDIR)/api-bones-sdk-runtime-ts"; \
	if [ ! -d "$$rt/dist" ] || [ ! -d "$$rt/node_modules" ] || [ ! -d "$(CURDIR)/api-bones-otel/node_modules" ] || [ ! -d "$(CURDIR)/api-bones-i18n-ts/dist" ]; then \
		( cd "$(CURDIR)/api-bones-i18n-ts" && npm ci --ignore-scripts --no-audit --no-fund && npm run build ); \
		( cd "$(CURDIR)/api-bones-otel" && npm ci --ignore-scripts --no-audit --no-fund && npm run build ); \
		( cd "$$rt" && npm ci --ignore-scripts --no-audit --no-fund && npm run build ); \
	fi; \
	floor=$$(node -p "require('$$real/package.json').peerDependencies['@brefwiz/api-bones-sdk-runtime'].replace(/^[^0-9]*/, '')"); \
	mkdir -p "$$work/runtime"; \
	cp -R "$$rt/package.json" "$$rt/LICENSE" "$$rt/dist" "$$work/runtime/"; \
	( cd "$$work/runtime" && npm pkg set version="$$floor" && npm pack --silent --pack-destination "$$work" > "$$work/runtime-tarball" ); \
	runtime="$$work/$$(cat "$$work/runtime-tarball")"; \
	i18n_floor=$$(node -p "require('$$rt/package.json').peerDependencies['@brefwiz/api-bones-i18n'].replace(/^[^0-9]*/, '')"); \
	rm -rf "$$work/i18n"; mkdir -p "$$work/i18n"; \
	cp -R "$(CURDIR)/api-bones-i18n-ts/package.json" "$(CURDIR)/api-bones-i18n-ts/LICENSE" "$(CURDIR)/api-bones-i18n-ts/dist" "$$work/i18n/"; \
	( cd "$$work/i18n" && npm pkg set version="$$i18n_floor" && npm pack --silent --pack-destination "$$work" > "$$work/i18n-tarball" ); \
	i18n="$$work/$$(cat "$$work/i18n-tarball")"; \
	test -f "$$lane/package-lock.json" || { echo "sdk-call-typescript-browser: $(SDK_BROWSER_ROOT)/typescript/package-lock.json is missing; the lane installs only from a committed lockfile (npm ci), and records the lock package.json resolves to as ./package-lock.json of its evidence"; exit 1; }; \
	test -f "$$lane/generated/pages.ts" -a -f "$$lane/generated/steps.ts" || { echo "sdk-call-typescript-browser: $(SDK_BROWSER_ROOT)/typescript/generated holds no pages.ts and steps.ts; sdk-call-generate-typescript-browser writes them"; exit 1; }; \
	$(MAKE) --no-print-directory sdk-browser-record-lock SDK_BROWSER_LOCK_DIR="$$lane"; \
	cp "$$lane/package-lock.json" "$(CURDIR)/$(SDK_CALL_EVIDENCE)/typescript-browser/package-lock.json"; \
	( cd "$$lane" && git checkout -- package-lock.json ); \
	( cd "$$lane" && npm ci --ignore-scripts --no-audit --no-fund ); \
	node scripts/sdk-install-packed.mjs "$$lane" "$$rt" -- "$$tarball" "$$runtime" "$$i18n"; \
	cd "$$lane" && npm run unit && \
	SDK_BROWSER_PLAN="$$lane/census-manifest.json" SDK_BROWSER_METHODS="$$real/l2-methods.json" \
	SDK_BROWSER_FIXTURE_BIN=$(SDK_CALL_FIXTURE_BIN) SDK_BROWSER_WORK="$$work/site" SDK_BROWSER_EVIDENCE=$(CURDIR)/$(SDK_CALL_EVIDENCE)/typescript-browser \
	SDK_BROWSER_CHROMIUM=$(SDK_BROWSER_CHROMIUM) \
		npm test

# Records the lock of SDK_BROWSER_LOCK_DIR. The registry is read once and handed
# to both the install and the rewrite: a package-manager wrapper may give
# NPM_CONFIG_REGISTRY to installs only, so asking npm again can name another one.
SDK_BROWSER_LOCK_DIR ?= $(CURDIR)/$(SDK_BROWSER_ROOT)/typescript
.PHONY: sdk-browser-record-lock
sdk-browser-record-lock:
	@set -eu; \
	canonical="$(CURDIR)/scripts/npm-lock-canonical.mjs"; \
	cd "$(SDK_BROWSER_LOCK_DIR)"; \
	registry="$${NPM_CONFIG_REGISTRY:-$$(npm config get registry)}"; \
	npm install --package-lock-only --ignore-scripts --no-audit --no-fund --registry="$$registry"; \
	node "$$canonical" package-lock.json "$$registry"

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
	JAVA_OPTS=-Xmx3g kotlinc -nowarn -cp "$(SDK_CALL_CP)$(SDK_CALL_WORK)/kotlin/package.jar:$(SDK_CALL_WORK)/kotlin/classes" -d $(SDK_CALL_WORK)/kotlin/tests $(SDK_CALL_ROOT)/kotlin/generated $(SDK_CALL_ROOT)/native/SegmentsTest.kt $(SDK_CALL_ROOT)/native/SourceRefusalTest.kt; \
	$(call SDK_CALL_ENV,kotlin) SDK_CALL_ARTIFACT_KIND=jar SDK_CALL_ARTIFACT_SHA256=$$(sha256sum $(SDK_CALL_WORK)/kotlin/package.jar | cut -d' ' -f1) \
		SDK_CALL_GENERATED_SHA256=$$(cat $$(find $(SDK_CALL_ROOT)/kotlin/generated -type f | LC_ALL=C sort) | sha256sum | cut -d' ' -f1) \
		java -cp "$(SDK_CALL_CP)$(SDK_CALL_WORK)/kotlin/package.jar:$(SDK_CALL_WORK)/kotlin/classes:$(SDK_CALL_WORK)/kotlin/tests" org.junit.runner.JUnitCore $$(cd $(SDK_CALL_WORK)/kotlin/tests && find . -name '*Test.class' | sed 's|^\./||; s|\.class$$||; s|/|.|g')

# TypeScript: the suite consumes the `npm pack` tarball of the package, run by
# node:test one test at a time with the collector exposed.
.PHONY: sdk-call-run-typescript
# With SDK_CALL_WRAPPER the package is rebuilt from that copy of the generated
# wrapper sources, reusing the installed dependencies of the real package. The
# suite unpacks the wrapper beside the runtime packed from this commit at the
# wrapper's peer floor; their dependencies come from the runtime's locked
# install and those of the generated suite from the lane's, never from a
# registry. The suite runs outside the lane's directory, so its copied
# manifest declares what it imports beyond the packed artifacts' dependencies,
# at the version the lane pins.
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
	rt="$(CURDIR)/api-bones-sdk-runtime-ts"; work="$(CURDIR)/$(SDK_CALL_WORK)/typescript"; \
	if [ ! -d "$$rt/dist" ] || [ ! -d "$$rt/node_modules" ] || [ ! -d "$(CURDIR)/api-bones-otel/node_modules" ] || [ ! -d "$(CURDIR)/api-bones-i18n-ts/dist" ]; then \
		( cd "$(CURDIR)/api-bones-i18n-ts" && npm ci --ignore-scripts --no-audit --no-fund && npm run build ); \
		( cd "$(CURDIR)/api-bones-otel" && npm ci --ignore-scripts --no-audit --no-fund && npm run build ); \
		( cd "$$rt" && npm ci --ignore-scripts --no-audit --no-fund && npm run build ); \
	fi; \
	floor=$$(node -p "require('$$pkg/package.json').peerDependencies['@brefwiz/api-bones-sdk-runtime'].replace(/^[^0-9]*/, '')"); \
	rm -rf "$$work/runtime"; mkdir -p "$$work/runtime"; \
	cp -R "$$rt/package.json" "$$rt/LICENSE" "$$rt/dist" "$$work/runtime/"; \
	( cd "$$work/runtime" && npm pkg set version="$$floor" && npm pack --silent --pack-destination "$$work" > "$$work/runtime-tarball" ); \
	runtime="$$work/$$(cat "$$work/runtime-tarball")"; \
	i18n_floor=$$(node -p "require('$$rt/package.json').peerDependencies['@brefwiz/api-bones-i18n'].replace(/^[^0-9]*/, '')"); \
	rm -rf "$$work/i18n"; mkdir -p "$$work/i18n"; \
	cp -R "$(CURDIR)/api-bones-i18n-ts/package.json" "$(CURDIR)/api-bones-i18n-ts/LICENSE" "$(CURDIR)/api-bones-i18n-ts/dist" "$$work/i18n/"; \
	( cd "$$work/i18n" && npm pkg set version="$$i18n_floor" && npm pack --silent --pack-destination "$$work" > "$$work/i18n-tarball" ); \
	i18n="$$work/$$(cat "$$work/i18n-tarball")"; \
	rm -rf $(SDK_CALL_WORK)/typescript/suite; \
	cp -R $(SDK_CALL_ROOT)/typescript/generated $(SDK_CALL_WORK)/typescript/suite; \
	cp $(SDK_CALL_ROOT)/native/segments.test.ts $(SDK_CALL_WORK)/typescript/suite/; \
	suite_lock="$(CURDIR)/$(SDK_CALL_ROOT)/typescript"; \
	if [ ! -d "$$suite_lock/node_modules" ]; then \
		( cd "$$suite_lock" && npm ci --ignore-scripts --no-audit --no-fund ); \
	fi; \
	fresh=$$(node -p "require('$$suite_lock/package.json').devDependencies['@brefwiz/fresh-instance']"); \
	( cd $(SDK_CALL_WORK)/typescript/suite && npm pkg set "dependencies.@brefwiz/fresh-instance=$$fresh" ); \
	node scripts/sdk-install-packed.mjs $(SDK_CALL_WORK)/typescript/suite "$$rt" "$$suite_lock" -- "$$tarball" "$$runtime" "$$i18n"; \
	node scripts/sdk-bundle-probe.mjs $(SDK_CALL_WORK)/typescript/suite "$$suite_lock"; \
	$(call SDK_CALL_ENV,typescript) SDK_CALL_ARTIFACT_KIND=npm-tarball SDK_CALL_ARTIFACT_SHA256=$$(sha256sum "$$tarball" | cut -d' ' -f1) \
		SDK_CALL_GENERATED_SHA256=$$(cat $$(find $(SDK_CALL_ROOT)/typescript/generated -type f | LC_ALL=C sort) | sha256sum | cut -d' ' -f1) \
		node --expose-gc --test --test-force-exit --test-isolation=none --test-concurrency=1 --test-timeout=90000 $(SDK_CALL_WORK)/typescript/suite/*.test.ts

# Nightly: every mutation of the generated wrapper must turn a scenario red by
# assertion. It rebuilds the package for each one, so it never runs on a push.
sdk-mutation-canary-kotlin: export CARGO_PROFILE_DEV_DEBUG := 0
sdk-mutation-canary-kotlin: export CARGO_PROFILE_TEST_DEBUG := 0
sdk-mutation-canary-kotlin: sdk-call-guard ## Rebuild the Kotlin package from each mutated wrapper; every mutation must turn a scenario red
	cargo build --locked --keep-going -q -p api-bones-sdk-call-fixture --bin sdk-call-fixture
	cargo build --locked --keep-going -q -p api-bones-test-service-l2 --features uniffi,sdk-all
	$(UNIFFI_BINDGEN) generate --library "$(TEST_SERVICE_L2_LIB)" --language kotlin --out-dir $(SDK_CALL_WORK)/mutation/bindings
	$(SDK_GEN) wrapper kotlin --crate tests/l2 --spec $(LANE_WRAPPER_SPEC) --descriptor $(LANE_DESCRIPTOR) --bindings $(SDK_CALL_WORK)/mutation/bindings --out $(SDK_CALL_WORK)/mutation/wrapper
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
