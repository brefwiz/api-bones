#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# The SHELL of ci-coverage-archive and e2e-lane-rust-build: runs a recipe line
# unchanged. Cargo stops at the first target that fails to compile, so a failed
# build is followed by a check of every target, which names each compile error on
# one line, last.
# Each finding once, without the compile progress around it.
findings() {
	grep -aE '^[^ ]+:[0-9]+:[0-9]+: |^error' | LC_ALL=C sort -u >&2
}
bash "$@"
status=$?
if [ "$status" -ne 0 ]; then
	case "$*" in
	*"cargo llvm-cov nextest-archive"*)
		echo "error: coverage archive build exited with status $status; the compile errors of every target follow" >&2
		CARGO_TERM_VERBOSE=false cargo check --locked --keep-going --color never --message-format short --workspace --all-targets --all-features 2>&1 |
			findings
		;;
	*"cargo test --locked --no-run"*)
		echo "error: rust lane test build exited with status $status; the compile errors of every target follow" >&2
		CARGO_TERM_VERBOSE=false cargo check --locked --keep-going --color never --message-format short -p api-bones-contract-rust -p api-bones-sdk-call-gen -p api-bones-sdk-gen --tests 2>&1 |
			findings
		;;
	esac
fi
exit "$status"
