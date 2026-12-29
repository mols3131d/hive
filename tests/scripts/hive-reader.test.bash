#!/usr/bin/env bash
set -euo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/../../scripts/consumers/codex/reader.bash"

fixture=$(mktemp -d)
trap 'rm -r -- "$fixture"' EXIT
printf '%s\n' fixture-password > "$fixture/password"
cat > "$fixture/hive" <<'BASH'
#!/usr/bin/env bash
set -eu
[[ $HIVE_DOLT_USER == fixture-reader && $HIVE_DOLT_PASSWORD == fixture-password ]]
printf '%s\n' "$*"
BASH
chmod 700 "$fixture/hive"

expect_refusal() {
    local status=0
    hive_read "$@" >/dev/null 2>&1 || status=$?
    [[ $status == 2 ]]
}

expect_refusal task ready --area fixture-area
hive_bind_reader "$fixture/hive" "$fixture/workspace" fixture-id db 33307 fixture-reader "$fixture/password"
endpoint='--workspace-id fixture-id --database db --port 33307'
for action in show ready blocked; do
    [[ $(hive_read task "$action") == "--json task $action $endpoint" ]]
done
[[ $(hive_read context resolve --area fixture-area) == "--json context resolve --workspace $fixture/workspace $endpoint --area fixture-area" ]]
[[ $(hive_read operation show fixture-request) == "--json operation show --workspace $fixture/workspace $endpoint fixture-request" ]]
expect_refusal issue ready --area fixture-area
expect_refusal task claim fixture-task
expect_refusal task show fixture-task --port=33308
expect_refusal workspace status --workspace /other
expect_refusal context resolve --format text
hive_bind_reader invalid "$fixture/workspace" fixture-id db 33307 fixture-reader "$fixture/password" 2>/dev/null && exit 1
expect_refusal task ready --area fixture-area
