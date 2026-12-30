#!/bin/bash
# Contact a private stand-in for goose serve. No real account or keys required.
set -euo pipefail
bin=$(realpath "${1:-build/ai-terminal-blood}")
here=$(dirname "$(realpath "$0")")
dir=$(mktemp -d)
python3 "$here/fake_goose.py" --port "${PORT:-0}" --ready "$dir/port" --secret test --log "$dir/log" &
goose=$!
trap 'kill "$goose" 2>/dev/null || true; wait "$goose" 2>/dev/null || true; rm -rf -- "$dir"' EXIT
export AI_AGENT_CONFIG="$dir/agent.toml" AI_ACP_SECRET=test
for _ in $(seq 100); do [[ -s "$dir/port" ]] && break; sleep .05; done
port=$(cat "$dir/port")
cat > "$AI_AGENT_CONFIG" <<EOF
[goose]
port = $port
[privacy]
redact_keys = ["pinkod"]
redact_patterns = ["EXTRA-[0-9]+"]
EOF

"$bin" --check "varför? password=hunter2 pinkod=6378 EXTRA-8765" | grep . >/dev/null
grep -q REDACTED "$dir/log"
if grep -Eq 'hunter2|6378|8765' "$dir/log"; then echo "private data was sent" >&2; exit 1; fi
if AI_ACP_SECRET=wrong "$bin" --check 2>/dev/null; then echo "a wrong secret worked" >&2; exit 1; fi
"$bin" --check "restart" >/dev/null
grep -q "'optionId': 'no'" "$dir/log"

printf "[goose]\nport=%s\n[privacy]\nredact_patterns=['[']\n" "$port" > "$AI_AGENT_CONFIG"
if "$bin" --check "must not arrive" 2>"$dir/error"; then exit 1; fi
grep -q 'Invalid privacy rule' "$dir/error"
! grep -q 'must not arrive' "$dir/log" || exit 1
printf '[goose]\nhost="example.invalid"\n' > "$AI_AGENT_CONFIG"
if "$bin" --check 2>"$dir/error"; then exit 1; fi
grep -q 'localhost' "$dir/error"
echo "ACP, local endpoint, secret, redaction policy, noninteractive denial: ok"
