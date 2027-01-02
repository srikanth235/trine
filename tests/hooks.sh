#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
hooks=$PWD/.githooks
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export LC_ALL=C GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
git init -q "$tmp"
cd "$tmp"
git config core.hooksPath "$hooks"
git config user.name Test
git config user.email test@example.org

reject() {
    local reason=$1
    shift
    if "$@" >output 2>&1; then
        echo "unexpected success: $*" >&2
        exit 1
    fi
    grep -Fq "$reason" output || { cat output >&2; exit 1; }
}

git commit -qm 'feat(engine)!: change the API (#1)' --allow-empty
git commit -qm 'docs: explain pairing (#42)' -m 'A longer explanation.' --allow-empty
reject 'commit-msg:' git commit -qm 'a free-form message' --allow-empty
reject 'commit-msg:' git commit -qm 'fix: missing number' --allow-empty
for bad in 'unknown: type (#1)' 'feat(): scope (#1)' 'fix:   (#2)' 'fix: zero (#0)' 'fix:x (#3)'; do
    reject 'commit-msg:' "$hooks/commit-msg" --title "$bad"
done
for generated in 'Merge branch main' 'Revert "old change"' 'fixup! old' 'squash! old' 'amend! old'; do
    printf '%s\n' "$generated" >message
    "$hooks/commit-msg" message
    reject 'commit-msg:' "$hooks/commit-msg" --title "$generated"
done
printf '# template\n\nfix!: accept a breaking change (#5)\n' >message
"$hooks/commit-msg" message
subject=$(printf 'test: %089d (#1)' 1) # 100 characters
"$hooks/commit-msg" --title "$subject"
reject 'limit is 100' "$hooks/commit-msg" --title "${subject/test/style}"

# Only the index should decide whether the commit is clean.
printf 'bad \n' >'two words'
git add 'two words'
printf 'good\n' >'two words'
reject 'trailing whitespace' git commit -qm 'test: staged whitespace (#1)'
git add 'two words'
printf 'bad \n' >'two words'
git commit -qm 'test: clean index (#1)'
mkdir -p example web/src
touch example/.env.example
git add example/.env.example
"$hooks/pre-commit" --all
for file in example/.env.local web/src/types.ts; do
    touch "$file"
    git add -f "$file"
    reject "$file" git commit -qm 'test: unwanted file (#1)'
    git restore --staged "$file"
done
echo 'Git hooks passed'
