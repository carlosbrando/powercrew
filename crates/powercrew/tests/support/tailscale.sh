# Stands in for Tailscale on the computer `mac.example.ts.net`. What it is connected to is in `tailscale.status` and its
# routes are in `tailscale.routes`, both next to it. A test can write them too.
here=${0%/*}
at() { printf '{"TCP":{"%s":{"HTTPS":true}},"Web":{"mac.example.ts.net:%s":{"Handlers":{"/":{"Proxy":"%s"}}}}}' "$1" "$1" "$2"; }
case "$*" in
"status --json --peers=false")
    if [ -f "$here/tailscale.status" ]; then
        cat "$here/tailscale.status"
    else
        echo '{"BackendState":"Running","Self":{"DNSName":"mac.example.ts.net."},"CertDomains":["mac.example.ts.net"]}'
    fi
    ;;
"serve status --json") cat "$here/tailscale.routes" 2>/dev/null || echo '{}' ;;
"serve --bg --https="*)
    door=${3#--https=}
    at "$door" "$4" >"$here/tailscale.routes"
    ;;
"serve --https="*" --set-path=/ off") rm "$here/tailscale.routes" ;;
*)
    echo "nobody taught this stand-in: $*" >&2
    exit 1
    ;;
esac
