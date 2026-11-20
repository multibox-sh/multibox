#!/bin/bash

set -euo pipefail

# shellcheck disable=SC1091
. "$HOME/.bashrc"

RESUMING=false
REPO_SHORT=$(basename "$SBOX_REPO")
REPO_SHORT=${REPO_SHORT%.git}

if [[ -e "$REPO_SHORT" ]] ; then
    RESUMING=true
    cd "$REPO_SHORT"
else
    gh auth setup-git
    git clone "$SBOX_REPO"
    cd "$REPO_SHORT"

    if [ -n "$SBOX_TASK" ] ; then
        git checkout -b "$SBOX_TASK" origin/main
    fi
fi

case "$SBOX_CLIENT" in
    codex)
        if ! [ -f "$HOME/.codex/config.toml" ] ; then
            mkdir -p "$HOME/.codex"
            cat > "$HOME/.codex/config.toml" <<EOF
model_provider = "enmaas"

[model_providers.enmaas]
name = "EnMaaS"
base_url = "https://api.enmaas.devshift.net/v1"
env_key = "ENMAAS_KEY"
wire_api = "responses"
EOF
        fi
        if $RESUMING ; then
            ARGS=(resume --last)
        else
            ARGS=()
        fi
        exec codex --dangerously-bypass-approvals-and-sandbox "${ARGS[@]}" "$@"
        ;;
    claude)
        ANTHROPIC_BASE_URL="https://api.enmaas.devshift.net"
        ANTHROPIC_API_KEY="$ENMAAS_KEY"
        CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1
        export ANTHROPIC_API_KEY ANTHROPIC_BASE_URL CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY
        if $RESUMING ; then
            ARGS=(--continue)
        else
            ARGS=()
        fi
        claude --permission-mode auto "${ARGS[@]}" "$@"
        ;;
    ""|bare)
        exec /bin/bash "$@"
        ;;
    *)
        print "Unknown \$SBOX_CLIENT value: $SBOX_CLIENT" 1>&2
        exit 1
        ;;
esac
