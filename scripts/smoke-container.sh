#!/bin/sh
# shellcheck disable=SC2016 # Run quoted commands inside the image.
# Run the installed CLI against disposable private state with no external network.
set -eu
engine=${1:-docker}
image=${2:-localhost/soulsteads-agent-manager:smoke}
suffix=$(od -An -N 8 -tx1 /dev/urandom | tr -d " \n")
volume=$("$engine" volume create "soulsteads-smoke-$suffix")
trap '"$engine" volume rm "$volume" >/dev/null' EXIT
run() {
    "$engine" run --rm --network none --read-only --tmpfs /tmp --cap-drop ALL \
        --security-opt no-new-privileges --mount "type=volume,source=$volume,target=/data" "$@"
}
run --entrypoint sh "$image" -ec '
    test "$(id -u)" = 10001 && test -w /data && test -r /usr/share/doc/soulsteads-agent-manager/NOTICE
'
help=$(run "$image")
printf '%s\n' "$help" | grep -F 'Start a loopback-only management console' >/dev/null
run "$image" --version
run --entrypoint bash "$image" /usr/local/share/soulsteads-manager/install.sh \
  --binary /usr/local/bin/soulsteads-agent-manager --prepare --require-setup-code
run "$image" check-inventory /data/home/.soulsteads/manager --port 7810
run --entrypoint sh "$image" -ec '
    root=/data/home/.soulsteads/manager
    test -f "$root/owner-enrollment-required"
    test "$(stat -c %a "$root/key")" = 600
    soulsteads-agent-manager serve "$root" --port 7810 &
    listener=$!
    trap "kill $listener 2>/dev/null || true" EXIT
    page=$(curl --max-time 5 --retry 8 --retry-delay 1 --retry-connrefused -fsS http://127.0.0.1:7810/)
    printf "%s\n" "$page" | grep -F "<h1>Agent Manager</h1>" >/dev/null
    owner=$(curl --max-time 5 -fsS http://127.0.0.1:7810/api/owner)
    printf "%s\n" "$owner" | grep -F "\"mode\":\"enrollment\"" >/dev/null
    test "$(curl --max-time 5 -sS -o /dev/null -w "%{http_code}" http://127.0.0.1:7810/api/fleet)" = 401
'
