# Stands in for the command of Unity with one Editor. `open` starts it, `recompile` makes it know the code that is in the
# folder by then, and `test` writes its results as NUnit does. What the Editor knows is in `unity.knows` next to it.
knows=${0%.sh}.knows
code() { find "${1:-.}" -name '*.cs' -exec cat {} + | cksum; }
case $1 in
open | recompile) code "${2:-.}" >"$knows" ;;
test)
    project=$2
    while [ "$1" != --results ]; do shift; done
    if [ "$(code "$project")" != "$(cat "$knows")" ]; then
        echo "the Editor has other code" >&2
        exit 17
    fi
    cat >"$2" <<'XML'
<test-run testcasecount="1" result="Passed" total="1" passed="1" failed="0">
  <test-case fullname="Boats.Float" result="Passed" duration="0.1" />
</test-run>
XML
    ;;
*)
    echo "nobody taught this stand-in: $1" >&2
    exit 1
    ;;
esac
