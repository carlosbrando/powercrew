#!/bin/sh
# Fails when a private word is in the name or the content of a file, or in what a commit adds, its message or its author:
#
#   FORBIDDEN_WORDS='one word per line' forbidden-words.sh [COMMITS]
#
# COMMITS is a range such as `main..HEAD`. Capital letters make no difference, and a word is also found inside a
# longer one. The logs of a public repository are public, so this says where a word is and never which one.
set -eu

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
words=$work/words
# An empty line would match everything.
printf '%s\n' "${FORBIDDEN_WORDS:-}" | tr -d '\r' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//; /^$/d' >"$words"
if [ ! -s "$words" ]; then
    echo "No forbidden words were given, so there is nothing to look for."
    # Pull requests from other people never get the secret, and main always should.
    if [ "${GITHUB_EVENT_NAME:-}/${GITHUB_REF:-}" = push/refs/heads/main ]; then
        echo "::warning::The secret FORBIDDEN_WORDS is missing, so nothing looks for private words."
    fi
    exit 0
fi

: >"$work/places"

# Fails only when git itself does: 1 means that nothing was found.
git grep -aniFf "$words" >"$work/lines" || [ $? -eq 1 ]
# `file:line:content`, without the content. The C locale also takes bytes that are not text.
LC_ALL=C sed 's/:\([0-9][0-9]*\):.*/, line \1/' "$work/lines" >>"$work/places"

git -c core.quotePath=false ls-files >"$work/files"
grep -niFf "$words" "$work/files" | sed 's/:.*//; s/^/the name of file number /; s/$/ in git ls-files/' >>"$work/places"

commits=
[ -z "${1:-}" ] || commits=$(git rev-list "$1")
for commit in $commits; do
    git log -1 --format='%an %ae %cn %ce%n%B' "$commit" >"$work/commit"
    if grep -qiFf "$words" "$work/commit"; then
        echo "commit $commit, its message or its author" >>"$work/places"
    fi
    # What a later commit takes out stays in the history.
    git -c core.quotePath=false show --format= --name-only --no-renames --diff-filter=d "$commit" >"$work/added"
    git show --format= --unified=0 --text --no-renames --cc "$commit" >"$work/change"
    LC_ALL=C grep -a '^ *+' "$work/change" >>"$work/added" || true
    if grep -aqiFf "$words" "$work/added"; then
        echo "commit $commit, what it changes" >>"$work/places"
    fi
done

if [ -s "$work/places" ]; then
    echo "There are private words in the places below. Take them out before this goes public."
    # A place that has a word in itself stays out. Its name is counted above.
    grep -viFf "$words" "$work/places" || true
    exit 1
fi
echo "No forbidden words."
