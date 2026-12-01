# SPDX-License-Identifier: MIT
# The lane harness never reaches a release or a published artifact. The check
# runs inside ci-ffi-golden, which already builds the test service's Layer 2
# as the uniffi library the lane loads. The scan of the published TypeScript
# files runs in ci-e2e-typescript-lane, where they are built. The self-test
# feeds the guard synthetic leaks and runs first, so a guard that cannot fail
# never gates a release.

TESTKIT_GUARD := scripts/testkit-guard.py
TESTKIT_GUARD_SELFTEST := scripts/testkit-guard-selftest.py

.PHONY: testkit-guard testkit-guard-selftest
testkit-guard: ## Fail when a release or published artifact enables `testkit` or exports the harness
	python3 $(TESTKIT_GUARD)

testkit-guard-selftest: ## Prove the release guard fails on synthetic leaks of the harness and passes a clean input
	python3 -I $(TESTKIT_GUARD_SELFTEST)

ci-ffi-golden: testkit-guard-selftest testkit-guard
