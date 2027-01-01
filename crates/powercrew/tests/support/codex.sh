# Stands in for Codex in one good round, `codex exec --json [resume ID] -`. It keeps the message in the file of the
# conversation, writes `boat.txt` in the folder, does what the script `codex.does` next to it says, if there is one, and ends
# its turn.
session=00000000-0000-7000-8000-000000000001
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
cat >>"$conversation/$session.jsonl"

printf '{"type":"thread.started","thread_id":"%s"}\n{"type":"turn.started"}\n' "$session"
echo floats >>boat.txt
printf '{"type":"item.completed","item":{"id":"item_0","type":"file_change","status":"completed",'
printf '"changes":[{"path":"%s/boat.txt","kind":"update"}]}}\n' "$(pwd)"
if [ -e "${0%.sh}.does" ]; then
    sh "${0%.sh}.does" >&2
fi
printf '{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"The boat floats."}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":5400,"cached_input_tokens":4100,"output_tokens":310}}\n'
