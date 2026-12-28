#!/usr/bin/env bash
# Record the website's answers that Limen reads, for the contract test
# (src/limen-registry/tests/contract.rs).
#
# The website's code is not changed: its backend is copied aside, Limen's
# recorder is put among the copy's handler tests, and it is run there. The
# handlers answer; the names in them are the made-up ones of the website's
# own tests.
#
#   TEST_DATABASE_URL=postgres://... scripts/record-website-contract.sh [WEBSITE]
#
# WEBSITE: the website's backend (default ../Limen-website/limen-backend-site).
# TEST_DATABASE_URL: an EMPTY PostgreSQL database for the website's tests —
# they truncate its tables. Never the website's own.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
website="${1:-$here/../Limen-website/limen-backend-site}"
contract="$here/src/limen-registry/tests/contract"
: "${TEST_DATABASE_URL:?set TEST_DATABASE_URL to an empty PostgreSQL database}"
[ -f "$website/go.mod" ] || { echo "no website backend at $website" >&2; exit 1; }

work="$(mktemp -d "${TMPDIR:-/tmp}/limen-contract.XXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir "$work/site" "$work/answers"
# The tree as it is now, without its repository and what it built.
tar -C "$website" --exclude=.git --exclude=bin --exclude=node_modules -cf - . | tar -C "$work/site" -xf -
cp "$contract/record/record_contract_test.go" "$work/site/internal/handlers/"

(cd "$work/site" && LIMEN_CONTRACT_OUT="$work/answers" \
    go test ./internal/handlers/ -run '^TestRecordContractForLimen$' -count=1)
ls "$work/answers"/*.json >/dev/null

# Which website they are from: the commit, and — when the tree has changes
# that are not committed — a digest of those changes to its code.
commit="$(git -C "$website" rev-parse HEAD)"
changed="$(git -C "$website" status --porcelain -- internal cmd pkg go.mod go.sum | wc -l | tr -d ' ')"
digest="none"
if [ "$changed" != "0" ]; then
    digest="$( { git -C "$website" diff HEAD -- internal cmd pkg go.mod go.sum; \
                 git -C "$website" ls-files --others --exclude-standard -- internal cmd pkg \
                   | sort | while read -r f; do sha256sum "$website/$f" | cut -d' ' -f1; echo "$f"; done; } \
               | sha256sum | cut -d' ' -f1)"
fi

find "$contract" -maxdepth 1 \( -name '*.json' -o -name '*.tar.gz' \) -delete
cp "$work/answers"/* "$contract/"
cat > "$contract/WEBSITE" <<META
commit: $commit
uncommitted files in its code: $changed
digest of the uncommitted changes: $digest
recorded: $(date -u +%Y-%m-%d)
META
echo "recorded $(ls "$contract"/*.json | wc -l) answers from the website at $commit ($changed uncommitted file(s))"
