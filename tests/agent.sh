#!/bin/bash
# The program against a pretend `goose serve`: the connection, the secret, and
# that passwords are gone from what is sent. Needs python3 with websockets.
#   tests/agent.sh target/debug/ai-terminal
set -euo pipefail
bin=$(realpath "${1:-target/debug/ai-terminal}")
here=$(dirname "$(realpath "$0")")
dir=$(mktemp -d)
port=${PORT:-3299}
python3 "$here/fake_goose.py" --port "$port" --secret test --log "$dir/log" &
goose=$!
trap 'kill $goose 2>/dev/null; rm -rf "$dir"' EXIT
printf "[goose]\nport = %s\n" "$port" > "$dir/agent.toml"
export AI_AGENT_CONFIG="$dir/agent.toml"
for _ in $(seq 50); do (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null && break; sleep .1; done

AI_ACP_SECRET=test "$bin" --check "varför? password=hunter2" | grep . >/dev/null
grep -q REDACTED "$dir/log"
if grep -q hunter2 "$dir/log"; then echo "the password was sent" >&2; exit 1; fi
if AI_ACP_SECRET=wrong "$bin" --check 2>/dev/null; then echo "a wrong secret worked" >&2; exit 1; fi
echo "agent: ok"
