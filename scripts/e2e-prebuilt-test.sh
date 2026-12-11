# SPDX-License-Identifier: MIT
# Runs one test executable of the e2e archive the way `cargo test` runs it, with
# the arguments of the `cargo test` line it stands in for:
#
#   e2e-prebuilt-test.sh [--locked] [--no-fail-fast] -p <package> (--lib | --test <name>)
#       [--no-default-features] [--features <list>] [<filter> | -- <test args>...]
#
# The executable is found by the key `<package>/<lib|name>` plus a suffix per
# feature flag in the index `$E2E_BINS/tests/INDEX` (key, file, package directory
# relative to the repository root), which the prebuild writes with the same
# keys. It runs from the package directory, as cargo runs it, and compiles
# nothing.
set -euo pipefail

: "${E2E_BINS:?e2e-prebuilt-test: E2E_BINS names the unpacked archive}"

pkg=""
target=""
suffix=""
args=()
while [ $# -gt 0 ]; do
	case "$1" in
	--locked | --no-fail-fast) ;;
	-p) pkg=$2; shift ;;
	--lib) target=lib ;;
	--test) target=$2; shift ;;
	--no-default-features) suffix="$suffix+no-default-features" ;;
	--features) suffix="$suffix+features=$2"; shift ;;
	--) shift; args+=("$@"); break ;;
	-*) echo "e2e-prebuilt-test: unsupported argument $1"; exit 2 ;;
	*) args+=("$1") ;;
	esac
	shift
done
test -n "$pkg" && test -n "$target" || { echo "e2e-prebuilt-test: -p <package> and --lib or --test <name> are required"; exit 2; }

key="$pkg/$target$suffix"
tab=$(printf '\t')
line=$(awk -F"$tab" -v k="$key" '$1 == k { print; exit }' "$E2E_BINS/tests/INDEX") ||
	{ echo "e2e-prebuilt-test: $E2E_BINS/tests/INDEX is unreadable"; exit 1; }
test -n "$line" || { echo "e2e-prebuilt-test: the archive holds no test executable for $key; the prebuild stages it"; exit 1; }
file=$(printf '%s' "$line" | cut -f2)
dir=$(printf '%s' "$line" | cut -f3)

cd "$dir"
export CARGO_MANIFEST_DIR=$PWD

# A failed run ends with the names of its failed steps and tests, so a kept log
# tail names them: a cucumber run prints a failed step where it ran, far above
# its summary, and a libtest run prints its failures before its summary.
log=$(mktemp)
trap 'rm -f "$log"' EXIT
status=0
"$E2E_BINS/tests/$file" ${args[@]+"${args[@]}"} 2>&1 | tee "$log" || status=$?
if [ "$status" -ne 0 ]; then
	{
		echo "e2e-prebuilt-test: $key failed (exit $status); failed steps:"
		grep -n -A8 -e '✘' -e 'Step failed' -e 'Step panicked' -e 'Step skipped' -e '^test .* FAILED' "$log" || echo "  none marked in the output"
	} >&2
fi
exit "$status"
