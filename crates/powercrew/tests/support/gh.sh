# Stands in for the command of GitHub: `gh pr create` opens the pull request 87. Everything that it was asked is in
# `gh.asked` next to it.
echo "$*" >>"${0%.sh}.asked"
case "$1 $2" in
"pr create") echo "https://github.com/example/paper-boats/pull/87" ;;
*)
    echo "nobody taught this stand-in: $1 $2" >&2
    exit 1
    ;;
esac
