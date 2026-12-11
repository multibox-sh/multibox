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

# Source the sandbox user’s Bash configuration at runtime.
# shellcheck source=/dev/null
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

# mbox only gives an agent an inference provider (of type $SBOX_INFERENCE)
# that it supports, so this shouldn't happen.
unsupported_inference() {
    echo "$SBOX_AGENT doesn't support inference provider type '$SBOX_INFERENCE'; starting a shell" 1>&2
    exec /bin/bash
}

case "$SBOX_AGENT" in
    codex)
        if [ -z "$SBOX_INFERENCE" ] ; then
            # No provider: Codex uses the user's ChatGPT login, kept in
            # ~/.codex. Its usual login waits for the browser to come back
            # to localhost, which can't reach the sandbox, so log in with a
            # device code instead.
            if ! codex login status >/dev/null 2>&1 ; then
                if ! codex login --device-auth ; then
                    echo "Codex couldn't log in; starting a shell (try again with 'codex login --device-auth')" 1>&2
                    exec /bin/bash
                fi
            fi
        elif ! [ -f "$HOME/.codex/config.toml" ] ; then
            # Codex takes the provider's endpoint and key variable from its
            # configuration. The key variable holds a placeholder: OpenShell
            # puts the real key into requests to the provider's endpoint.
            case "$SBOX_INFERENCE" in
                redhat-enmaas)
                    PROVIDER_NAME=EnMaaS
                    BASE_URL=https://api.enmaas.devshift.net/v1
                    KEY_VAR=ENMAAS_KEY
                    ;;
                openai-api-key)
                    PROVIDER_NAME=OpenAI
                    BASE_URL=https://api.openai.com/v1
                    KEY_VAR=OPENAI_API_KEY
                    ;;
                *)
                    unsupported_inference
                    ;;
            esac
            mkdir -p "$HOME/.codex"
            cat > "$HOME/.codex/config.toml" <<EOF
model_provider = "$SBOX_INFERENCE"

[model_providers.$SBOX_INFERENCE]
name = "$PROVIDER_NAME"
base_url = "$BASE_URL"
env_key = "$KEY_VAR"
wire_api = "responses"
EOF
        fi
        if $RESUMING ; then
            ARGS=(resume --last)
        else
            ARGS=()
        fi
        # Without its background daemon: Codex would download it into ~/.codex
        # and run that copy, apart from the one installed in the image, and
        # what the daemon is for (remote control, background agents) isn't
        # useful in a sandbox (https://github.com/openai/codex/issues/41188).
        exec codex --no-daemon --dangerously-bypass-approvals-and-sandbox "${ARGS[@]}" "$@"
        ;;
    claude-code)
        case "$SBOX_INFERENCE" in
            redhat-enmaas)
                # EnMaas's Anthropic API wants the key as x-api-key
                # (ANTHROPIC_API_KEY), and OpenShell only puts a provider
                # credential where the provider's profile says:
                # ENMAAS_ANTHROPIC_KEY is the x-api-key one (see
                # providers/redhat-enmaas.yaml).
                ANTHROPIC_BASE_URL="https://api.enmaas.devshift.net"
                ANTHROPIC_API_KEY="$ENMAAS_ANTHROPIC_KEY"
                CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1
                export ANTHROPIC_API_KEY ANTHROPIC_BASE_URL CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY
                ;;
            anthropic-api-key)
                # The provider sets ANTHROPIC_API_KEY, for the default endpoint.
                ;;
            "")
                # No provider: Claude Code asks the user to log in to their
                # Claude account the first time it starts, and keeps the
                # login in ~/.claude.
                ;;
            *)
                unsupported_inference
                ;;
        esac
        if $RESUMING ; then
            ARGS=(--continue)
        else
            ARGS=()
        fi
        claude --permission-mode auto "${ARGS[@]}" "$@"
        ;;
    "")
        exec /bin/bash "$@"
        ;;
    *)
        echo "Unknown \$SBOX_AGENT value: $SBOX_AGENT" 1>&2
        exit 1
        ;;
esac
