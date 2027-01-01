# Stands in for Codex in one good round, `codex exec --json [resume ID] -`. It keeps the message in the file of the
# conversation, writes `boat.txt` in the folder, does what the script `codex.does` next to it says, if there is one, and ends
# its turn. If there is a `codex.says`, it says that instead and fails. `codex app-server` answers how full the plan is: what
# is in `codex.usage`, and without that file nobody is signed in.
me=${0%.sh}
session=00000000-0000-7000-8000-000000000001
if [ "$1" = app-server ]; then
    while read -r line; do
        case $line in
        *'"initialize"'*) echo '{"id":1,"result":{}}' ;;
        *rateLimits/read*)
            if [ -e "$me.usage" ]; then
                printf '{"id":2,"result":{"rateLimits":%s}}\n' "$(cat "$me.usage")"
            else
                echo '{"id":2,"error":{"code":-32600,"message":"codex account authentication required"}}'
            fi
            ;;
        esac
    done
    exit
fi
while [ $# -gt 0 ]; do
    case $1 in
    resume)
        session=$2
        shift
        ;;
    esac
    shift
done
conversation=${CODEX_HOME:-$HOME/.codex}/sessions
mkdir -p "$conversation"
text=$(sed 's/["\\]/\\&/g' | awk '{ printf "%s\\n", $0 }')
printf '{"type":"response_item","payload":{"role":"user","text":"%s"}}\n' "$text" >>"$conversation/$session.jsonl"

printf '{"type":"thread.started","thread_id":"%s"}\n{"type":"turn.started"}\n' "$session"
if [ -e "$me.says" ]; then
    cat "$me.says"
    exit 1
fi
echo floats >>boat.txt
printf '{"type":"item.completed","item":{"id":"item_0","type":"file_change","status":"completed",'
printf '"changes":[{"path":"%s/boat.txt","kind":"update"}]}}\n' "$(pwd)"
if [ -e "$me.does" ]; then
    sh "$me.does" >&2
fi
printf '{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"The boat floats."}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":5400,"cached_input_tokens":4100,"output_tokens":310}}\n'
