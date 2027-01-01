# Stands in for the command of Unity and for its Editor, which is a process that stays. `open` and `recompile` make the
# Editor know the code that is in the folder by then. What it knows is in the `Library` of the project.
#
# A script `unity.does` next to it runs before each command, and can leave with another code. `unity.tests` has the tests
# of the project, one per line: name, result and category.
here=$(dirname "$0")
if [ -e "$here/unity.does" ]; then . "$here/unity.does"; fi

project=. last='' entry='' report='' filter='' skip=''
for word; do
    case $last in
    --project-path) project=$word ;;
    --entry) entry=$word ;;
    --output) report=$word ;;
    --filter) filter=$word ;;
    -testCategory) skip=$word ;;
    esac
    last=$word
done
case $1:$2 in open:- | open:-* | recompile:-* | close:-* | test:-* | *:) ;; open:* | recompile:* | close:* | test:*) project=$2 ;; esac
library=$project/Library
ask=$library/Powercrew/ask

code() { find "$project" -name Library -prune -o -name '*.cs' -exec cat {} + | cksum; }
learn() {
    code >"$library/editor.knows"
    sed -n 's/.* Version = "\(.*\)".*/\1/p' "$project/Assets/PowercrewStamp/PowercrewStamp.cs" >"$library/editor.version" 2>/dev/null
    return 0
}
# One that is dead and was not collected yet still has its number.
is_open() {
    [ -s "$library/editor.pid" ] || return 1
    case $(ps -o stat= -p "$(cat "$library/editor.pid")") in '' | *Z*) return 1 ;; esac
}
say() { # code name message
    echo "{\"success\": false, \"data\": null, \"errors\": [{\"code\": \"$2\", \"message\": \"$3\"}]}"
    exit "$1"
}
must_be_open() { is_open || say 12 EDITOR_NOT_RUNNING "No running Editor answered"; }

# The tests that were asked for: `^` begins a pattern for names, and `!` a category to leave out.
chosen() { # a file with one of them per line
    grep '^\^' "$1" | sed 's/\\u002E/[.]/g; s/\\u0028/[(]/g; s/\\u0029/[)]/g' >"$library/patterns"
    if [ -e "$here/unity.tests" ]; then cat "$here/unity.tests"; else echo "Boats.Float Passed"; fi |
        while read -r name how kind; do
            if [ -n "$kind" ] && grep -qxF "!$kind" "$1"; then continue; fi
            if [ -s "$library/patterns" ] && ! echo "$name" | grep -qEf "$library/patterns"; then continue; fi
            echo "$name $how"
        done
}

case $1:$entry in
open:*)
    is_open && exit 0
    mkdir -p "$library" "$here/Editor"
    if [ ! -e "$here/Editor/Unity" ]; then
        # It leaves when the folder of the test does.
        echo 'while [ -d "$3/Library" ] && kill -0 $PPID 2>/dev/null; do sleep 0.2; done' >"$here/Editor/Unity.sh"
        cp "$here/unity" "$here/Editor/Unity"
    fi
    project=$(cd "$project" && pwd -P)
    "$here/Editor/Unity" -batchmode -projectPath "$project" </dev/null >/dev/null 2>&1 &
    echo $! >"$library/editor.pid"
    learn
    ;;
recompile:*) must_be_open && learn ;;
close:*) if is_open; then kill "$(cat "$library/editor.pid")" && while is_open; do sleep 0.1; done; fi ;;
status:* | command:) must_be_open ;;
command:PowercrewReady.Look)
    must_be_open
    { cat "$library/editor.version" && echo quiet; } >"$(head -n 1 "$ask")"
    ;;
command:PowercrewTests.Run)
    must_be_open
    {
        echo '{"all": '"$(grep -c . "$here/unity.tests" 2>/dev/null || echo 1)"'}'
        chosen "$ask" | while read -r name how; do
            echo "{\"began\": \"$name\"}"
            echo "{\"ended\": \"$name\", \"how\": \"$how\", \"says\": \"it $how\"}"
        done
        echo '{"over": true}'
    } >>"$(head -n 1 "$ask")"
    ;;
test:*)
    if [ -z "$report" ]; then
        # A test of this stand-in, and not what the real one does: it asks what the open Editor knows.
        while [ "$1" != --results ]; do shift; done
        report=$2
        [ "$(code)" = "$(cat "$library/editor.knows")" ] || say 17 EDITOR_NOT_READY "the Editor has other code"
    elif is_open; then
        say 6 TEST_RUN_ERROR "The project is already open in a running Editor"
    fi
    mkdir -p "$library"
    echo "$filter;$skip" | tr ';' '\n' >"$library/filters"
    chosen "$library/filters" >"$library/chosen"
    {
        echo '<test-run id="2">'
        while read -r name how; do
            echo "<test-case fullname=\"$name\" result=\"$how\" duration=\"0.1\">"
            if [ "$how" = Failed ]; then echo "<failure><message><![CDATA[it failed]]></message></failure>"; fi
            echo "</test-case>"
        done <"$library/chosen"
        echo '</test-run>'
    } >"$report"
    if grep -q ' Failed$' "$library/chosen"; then say 8 TESTS_FAILED "Tests failed"; fi
    ;;
*)
    echo "nobody taught this stand-in: $1" >&2
    exit 1
    ;;
esac
