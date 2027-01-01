# Stands in for the command of GitHub: `gh pr create` opens the pull request 87, and `gh pr view` finds it from then on.
# Everything that it was asked is in `gh.asked` next to it, and the text of the pull request in `gh.body`.
me=${0%.sh}
echo "$*" >>"$me.asked"
case "$1 $2" in
"pr view") cat "$me.pull" 2>/dev/null || exit 1 ;;
"pr create")
    cat >"$me.body"
    echo "https://github.com/example/paper-boats/pull/87" | tee "$me.pull"
    ;;
*)
    echo "nobody taught this stand-in: $1 $2" >&2
    exit 1
    ;;
esac
