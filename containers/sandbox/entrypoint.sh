#!/bin/bash

set -euo pipefail

# The repository is cloned into, and .mbox-started kept in, the home
# directory, wherever this is run from.
cd "$HOME"

# --no-resume starts a new agent session even if there was one before, e.g.
# when the old one can't be continued. Other arguments go to the agent.
RESUME=true
if [ "${1:-}" = --no-resume ] ; then
    RESUME=false
    shift
fi

# shellcheck disable=SC1091
. "$HOME/.bashrc"

RESUMING=false
if [ -z "${SBOX_REPO:-}" ] ; then
    # A sandbox without a repository (mbox sandbox create --no-repo)
    if [ -e .mbox-started ] ; then
        RESUMING=true
    fi
    touch .mbox-started
else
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
            # The repository's default branch
            git checkout -b "$SBOX_TASK" origin/HEAD
        fi
    fi
fi
if ! $RESUME ; then
    RESUMING=false
fi

# Wait until the inference server is reachable before starting the agent.
# This was added after claude failed to talk to the server at startup a few times;
# it has never actually needed to wait since, so it may not be fixing
# anything. (Any HTTP response counts as reachable.)
wait_for_inference() {
    local url="https://api.enmaas.devshift.net/v1/models"
    local i
    for i in $(seq 1 10) ; do
        if curl --silent --max-time 5 --output /dev/null \
                --header "Authorization: Bearer $ENMAAS_KEY" "$url" ; then
            return 0
        fi
        echo "Waiting for $url to become available ($i/10)" 1>&2
        sleep 1
    done
    return 1
}

case "$SBOX_CLIENT" in
    claude|codex)
        if ! wait_for_inference ; then
            echo "Can't reach the inference server; starting a shell for debugging" 1>&2
            /bin/bash
            exit 1
        fi
        ;;
esac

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
        # EnMaas's Anthropic API wants the key as x-api-key (ANTHROPIC_API_KEY),
        # and OpenShell only puts a provider credential where the provider's
        # profile says: ENMAAS_ANTHROPIC_KEY is the x-api-key one (see
        # providers/enmaas.yaml).
        if [ -z "${ENMAAS_ANTHROPIC_KEY:-}" ] ; then
            echo "The enmaas provider has no ENMAAS_ANTHROPIC_KEY; on the host, update it with:" 1>&2
            echo "  openshell profile update --file providers/enmaas.yaml enmaas" 1>&2
            echo "  ENMAAS_ANTHROPIC_KEY=\$ENMAAS_KEY openshell provider update enmaas --credential ENMAAS_ANTHROPIC_KEY" 1>&2
            echo "and recreate this sandbox. Starting a shell instead." 1>&2
            exec /bin/bash
        fi
        ANTHROPIC_BASE_URL="https://api.enmaas.devshift.net"
        ANTHROPIC_API_KEY="$ENMAAS_ANTHROPIC_KEY"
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
        echo "Unknown \$SBOX_CLIENT value: $SBOX_CLIENT" 1>&2
        exit 1
        ;;
esac
