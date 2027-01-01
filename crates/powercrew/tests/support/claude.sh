# Stands in for Claude Code in one good round. It keeps the message in the file of the conversation, writes `boat.txt` in
# the folder, does what the script `claude.does` next to it says, if there is one, and ends its turn. If there is a
# `claude.says`, it says that instead and fails. It also answers how full the plan is: what is in `claude.usage`, and without
# that file nobody is signed in.
me=${0%.sh}
session=00000000-0000-4000-8000-000000000001
case "$1 $*" in
"auth auth status") [ -e "$me.usage" ] && exit 0 || exit 1 ;;
*--no-session-persistence*)
    read -r _
    printf '{"type":"control_response","response":{"subtype":"success","request_id":"usage","response":'
    printf '{"rate_limits":%s}}}\n' "$(cat "$me.usage" 2>/dev/null || echo null)"
    exit
    ;;
esac
while [ $# -gt 0 ]; do
    case $1 in
    --session-id | --resume)
        session=$2
        shift
        ;;
    esac
    shift
done
conversation=${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects/$(pwd | tr -c 'A-Za-z0-9\n' '-')
mkdir -p "$conversation"
cat >>"$conversation/$session.jsonl"

if [ -e "$me.says" ]; then
    cat "$me.says"
    exit 1
fi
printf '{"type":"system","subtype":"init","session_id":"%s","apiKeySource":"none",' "$session"
printf '"mcp_servers":[{"name":"powercrew","status":"connected"}],"claude_code_version":"2.1.358"}\n'
echo floats >>boat.txt
printf '{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Edit",'
printf '"input":{"file_path":"%s/boat.txt"}}]},"session_id":"%s"}\n' "$(pwd)" "$session"
if [ -e "$me.does" ]; then
    sh "$me.does" >&2
fi
printf '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"The boat floats."}]},'
printf '"session_id":"%s"}\n' "$session"
printf '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":4102444800,'
printf '"rateLimitType":"five_hour","isUsingOverage":false,"unifiedWindows":{'
printf '"five_hour":{"utilization":0.41,"resetsAt":4102444800,"status":"allowed"},'
printf '"seven_day":{"utilization":0.22,"resetsAt":4102444800,"status":"allowed"}}}}\n'
printf '{"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed",'
printf '"result":"The boat floats.","session_id":"%s"}\n' "$session"
