#!/bin/sh
# Tests .github/scripts/forbidden-words.sh with a made-up repository and made-up words.
set -eu

script=$(cd "$(dirname "$0")/.." && pwd)/.github/scripts/forbidden-words.sh
place=$(mktemp -d "${TMPDIR:-/tmp}/powercrew-test.XXXXXX")
trap 'rm -rf "$place"' EXIT
said=$place/said
mkdir "$place/repository"
cd "$place/repository"

# commit MESSAGE [AUTHOR]
commit() {
    git add -A
    git -c user.name="${2:-Somebody}" commit -q --allow-empty -m "$1"
}

look() { FORBIDDEN_WORDS=$words "$script" "$@" >"$said" 2>&1; }

fail() {
    echo "FAILED: $1"
    sed 's/^/    | /' "$said"
    exit 1
}

finds() {
    if look "HEAD~1..HEAD"; then fail "nothing was found, expected: $1"; fi
    grep -qF -- "$1" "$said" || fail "expected: $1"
    if grep -qi -e zebra -e 'blue whale' "$said"; then fail "the word was shown"; fi
}

git init -q .
# A computer without a name for git refuses to merge.
git config user.name Somebody
git config user.email somebody@example.com
git config commit.gpgsign false
printf 'one\ntwo\n' >notes.txt
commit "Start"
commit "More"

words=
export GITHUB_EVENT_NAME=pull_request GITHUB_REF=refs/pull/1/merge
look || fail "an empty list must pass"
if grep -q '::warning::' "$said"; then fail "somebody else cannot repair this"; fi
GITHUB_EVENT_NAME=push GITHUB_REF=refs/heads/main
look || fail "an empty list must pass on main too"
grep -q '::warning::.*FORBIDDEN_WORDS' "$said" || fail "on main it must say that the secret is missing"
words=$(printf '\n  \n')
look || fail "a list of empty lines must pass"
words=$(printf 'Zebra\r\n\n  blue whale  \n')
look "HEAD~1..HEAD" || fail "a clean repository must pass"

printf 'one\nTheZEBRAs:7:zebra\n' >notes.txt
commit "Change"
finds "notes.txt, line 2"
printf 'a\377b zebra \377 zebra\n' >notes.txt
commit "Bytes"
finds "notes.txt, line 1"
echo fine >notes.txt
echo fine >my-zebra.txt
commit "A file"
finds "the name of file number 1 in git ls-files"
echo "blue whale" >my-zebra.txt
commit "Both"
finds "the name of file number 1 in git ls-files"
git rm -q my-zebra.txt
commit "Without it"
look "HEAD~1..HEAD" || fail "it is clean again"

in_history() {
    commit "Out of the files"
    look || fail "the files are clean"
    if look "HEAD~2..HEAD"; then fail "it is still in the history: $1"; fi
    grep -qF "commit $(git rev-parse HEAD~1), what it changes" "$said" || fail "expected the commit: $1"
    if grep -qF "$(git rev-parse HEAD)" "$said"; then fail "taking it out is fine: $1"; fi
    if grep -qi zebra "$said"; then fail "the word was shown"; fi
}
printf 'one\n+ a\377 ZEBRA\n' >notes.txt
commit "In and out"
echo fine >notes.txt
in_history "content"
: >my-zebra.txt
commit "An empty file"
git mv my-zebra.txt mine.txt
in_history "name"
git checkout -q -b side HEAD~1
echo side >notes.txt
commit "Side"
git checkout -q -
echo ours >notes.txt
commit "Ours"
git merge -q side >/dev/null 2>&1 || true
echo zebra >notes.txt
commit "Merge"
git rev-parse -q --verify HEAD^2 >/dev/null || fail "this was to be a merge"
echo fine >notes.txt
in_history "merge"

commit "About the Blue Whale"
finds "commit $(git rev-parse HEAD), its message or its author"
commit "Fine" "Zebra Jones"
finds "commit $(git rev-parse HEAD), its message or its author"
commit "Fine"
look "HEAD~1..HEAD" || fail "older commits are not looked at"

if look "nowhere..HEAD"; then fail "an unknown range must fail"; fi
cd "$place"
if look; then fail "it must fail outside a repository"; fi

echo "The search for forbidden words works."
