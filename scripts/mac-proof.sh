#!/bin/bash
# Proves the checked out commit on this Mac: `just mac-proof`. Hosted CI has no Mac for that.
#
# APOLLO_TEST_CORE is the folder with the apollo-core that the tests run on: the commit
# APOLLO_CORE_COMMIT in .github/workflows/ci.yml.
#
# It runs every check, also after one that failed. At the end it prints the commit and the numbers
# for the pull request. The output of all checks is in target/mac-proof.log. The exit code is 0 only
# when all of them passed and the commit is still the same, with nothing changed.
set -uo pipefail

refuse() {
    printf 'mac-proof: %s\n' "$*" >&2
    exit 2
}

cd "$(dirname "$0")/.." || exit 2
[ "$(uname -s)" = Darwin ] || refuse "this needs a Mac"
commit=$(git rev-parse --verify HEAD) || refuse "no commit is checked out"
changes=$(git status --porcelain) || refuse "git cannot say what changed"
[ -z "$changes" ] || refuse "the proof is about a commit, and these are not in one:
$changes"
core=${APOLLO_TEST_CORE:-}
[ -x "$core/apollo-core" ] || refuse "set APOLLO_TEST_CORE to the folder of apollo-core"
core=$(cd "$core" && pwd -P)
core_version=$("$core/apollo-core" --version) || refuse "$core/apollo-core does not start"

# The terminal of the person who runs this can be a pane of Apollo, core or tmux.
for name in $(compgen -e | grep -E '^(APOLLO|APC|HC|TMUX)'); do
    unset "$name"
done
export APOLLO_TEST_CORE=$core
export APOLLO_BUILD_COMMIT_OVERRIDE=$commit
export PATH=$core:$PATH

mkdir -p target
: >target/mac-proof.log
failed=()

# What a check printed goes to target/mac-proof.out too, for its numbers.
check() {
    local name=$1
    shift
    printf '\n== %s\n' "$name" | tee -a target/mac-proof.log
    "$@" 2>&1 | tee target/mac-proof.out | tee -a target/mac-proof.log
    if [ "${PIPESTATUS[0]}" -ne 0 ]; then
        failed+=("$name")
        printf '== %s: FAILED\n' "$name" | tee -a target/mac-proof.log
        return 1
    fi
}

program() {
    local version said
    cargo build --locked --features apollo --bins || return
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
    said=$(target/debug/apollo --version) || return
    printf '%s\n' "$said"
    [ -n "$version" ] && [ "$said" = "apollo $version (${commit:0:12})" ]
}

installer() {
    APOLLO_TEST_BIN_DIR=$PWD/target/debug python3 -m unittest scripts.test_apollo_install
}

# Colors would hide the numbers.
plain() { sed $'s/\033\\[[0-9;]*m//g' target/mac-proof.out; }

lint=passed tests='' scripts='' frames='' version='' installed='' accepted=''
check lint just lint || lint=FAILED
check tests just ci-tests
tests=$(plain | sed -n 's/^ *Summary \[[^]]*\] *//p' | tail -1)
scripts=$(plain | awk '/^Ran [0-9]+ tests? in / { sum += $2 } END { print sum + 0 }')
check frames just frames
frames=$(plain | awk -F'[: ]+' '/^[a-z0-9-]+: [0-9]+ frames?$/ { sum += $2; scenes++ } END { print sum + 0 " in " scenes + 0 " scenes" }')
if check program program; then
    version=$(plain | tail -1)
    check installer installer
    installed=$(plain | sed -n 's/^Ran \([0-9]*\) tests\{0,1\} in .*/\1/p' | tail -1)
    check acceptance scripts/apollo-accept.sh "$PWD/target/debug/apollo" --core "$core"
    accepted=$(plain | awk '/^ok /{ ok++ } /^not ok /{ bad++ } /^skip /{ skipped++ } END { print ok + 0 " ok, " bad + 0 " not ok, " skipped + 0 " skipped" }')
else
    failed+=("installer and acceptance, which need the program")
fi
rm -f target/mac-proof.out

[ "$(git rev-parse --verify HEAD)" = "$commit" ] || failed+=("another commit is checked out now")
[ -z "$(git status --porcelain)" ] || failed+=("files changed during the checks")

{
    printf '\nMac proof of %s\n' "$commit"
    printf -- '- macOS %s on %s, %s\n' "$(sw_vers -productVersion)" "$(uname -m)" "$core_version"
    printf -- '- lint: %s\n' "$lint"
    printf -- '- tests: %s\n' "${tests:-no result}"
    printf -- '- tests of scripts: %s run\n' "$scripts"
    printf -- '- frames: %s\n' "$frames"
    printf -- '- program: %s\n' "${version:-wrong or not built}"
    printf -- '- installer: %s tests run\n' "${installed:-0}"
    printf -- '- acceptance: %s\n' "${accepted:-not run}"
    if [ "${#failed[@]}" -eq 0 ]; then
        printf 'All passed.\n'
    else
        printf 'NOT PROVEN. Failed:\n'
        printf -- '- %s\n' "${failed[@]}"
    fi
} | tee -a target/mac-proof.log
[ "${#failed[@]}" -eq 0 ]
