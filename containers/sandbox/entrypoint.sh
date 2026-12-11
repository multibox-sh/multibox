#!/bin/bash

# The sandbox's main process: it sets the sandbox up, then runs the agent
# (or a shell, without one) again and again, with a menu in between. It
# never exits on its own: if it did, the sandbox would go to Completed and
# couldn't be used again. The sandbox is stopped or deleted from the host.
# Arguments go to the agent (or the first shell).

set -euo pipefail

# The repository is cloned into, and .mbox-started kept in, the home
# directory.
cd "$HOME"

# Source the sandbox user’s Bash configuration at runtime.
# shellcheck source=/dev/null
. "$HOME/.bashrc"

# Ctrl-C and Ctrl-\ mustn't end this script. A handler rather than
# ignoring them: the agent inherits ignored signals, but not handlers.
trap 'echo >&2' INT QUIT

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

# How to run the agent, set below: its name, its command, and the
# arguments that continue its last conversation. No command means a shell.
AGENT_NAME=
AGENT=()
CONTINUE=()
# Whether Codex logs in itself before it starts.
CODEX_LOGIN=false

no_agent() {
    echo "$1; starting a shell" 1>&2
    AGENT_NAME=
    AGENT=()
}

# mbox only gives an agent an inference provider (of type $SBOX_INFERENCE)
# that it supports, so this shouldn't happen.
unsupported_inference() {
    no_agent "$SBOX_AGENT doesn't support inference provider type '$SBOX_INFERENCE'"
}

case "$SBOX_AGENT" in
    codex)
        AGENT_NAME=Codex
        # Without its background daemon: Codex would download it into ~/.codex
        # and run that copy, apart from the one installed in the image, and
        # what the daemon is for (remote control, background agents) isn't
        # useful in a sandbox (https://github.com/openai/codex/issues/41188).
        AGENT=(codex --no-daemon --dangerously-bypass-approvals-and-sandbox)
        CONTINUE=(resume --last)
        if [ -z "$SBOX_INFERENCE" ] ; then
            # No provider: Codex uses the user's ChatGPT login, kept in
            # ~/.codex (see start_agent).
            CODEX_LOGIN=true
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
            if [ -n "$AGENT_NAME" ] ; then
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
        fi
        ;;
    claude-code)
        AGENT_NAME="Claude Code"
        AGENT=(claude --permission-mode auto)
        CONTINUE=(--continue)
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
        ;;
    "")
        ;;
    *)
        no_agent "Unknown \$SBOX_AGENT value: $SBOX_AGENT"
        ;;
esac

# Run the agent, continuing its last conversation if $1 is "continue"
# rather than "new"; the other arguments go to the agent.
start_agent() {
    local args=()
    if [ "$1" = continue ] ; then
        args=("${CONTINUE[@]}")
    fi
    shift
    if $CODEX_LOGIN && ! codex login status >/dev/null 2>&1 ; then
        # Codex's usual login waits for the browser to come back to
        # localhost, which can't reach the sandbox, so log in with a device
        # code instead.
        if ! codex login --device-auth ; then
            echo "Codex couldn't log in" 1>&2
            return
        fi
    fi
    "${AGENT[@]}" "${args[@]}" "$@" || true
}

# Skip the rest of an escape sequence, after its ESC, such as a terminal's
# reply to a query. When someone attaches, OpenShell replays recent output,
# including the agent's queries, and the terminal answers them again: the
# replies' letters mustn't be taken as choices in the menu.
skip_escape() {
    local c
    read -r -s -n1 -t 0.1 c || return 0
    case "$c" in
        "[")
            # CSI: parameters, then a final byte
            while read -r -s -n1 -t 0.1 c ; do
                case "$c" in [@-~]) return ;; esac
            done
            ;;
        "]"|P|_|^|X)
            # OSC, DCS, APC, PM or SOS: a string, ended by ST (ESC \) or BEL
            while read -r -s -n1 -t 0.1 c ; do
                case "$c" in
                    $'\a') return ;;
                    $'\e') read -r -s -n1 -t 0.1 c ; return ;;
                esac
            done
            ;;
    esac
}

# Read a key into $KEY (empty for Enter), skipping escape sequences. The end
# of the input, which only happens without a terminal (mbox always gives the
# sandbox one), exits.
read_key() {
    local rc
    while true ; do
        rc=0
        KEY=
        read -r -s -n1 KEY || rc=$?
        if [ "$rc" = 1 ] ; then
            exit 0
        elif [ "$rc" != 0 ] ; then
            # Interrupted (Ctrl-C): not a choice.
            KEY=$'\x03'
            return
        elif [ "$KEY" = $'\e' ] ; then
            skip_escape
            continue
        fi
        # Not echoed as it was typed, so that escape sequences aren't either.
        echo "${KEY//[![:print:]]/}" 1>&2
        return
    done
}

# In an attachment (openshell sandbox connect), OpenShell takes Ctrl-D, as
# well as Ctrl-P Ctrl-Q, to detach: it never reaches a shell here.
KEEPS_RUNNING="The sandbox keeps running: detach with Ctrl-D, or stop it from the host."

if [ ${#AGENT[@]} = 0 ] ; then
    /bin/bash "$@" || true
    while true ; do
        echo 1>&2
        echo "The shell exited. $KEEPS_RUNNING" 1>&2
        echo "Press Enter to start a new shell (type exit to leave it)." 1>&2
        read_key
        if [ -z "$KEY" ] ; then
            /bin/bash || true
        fi
    done
fi

if $RESUMING ; then
    start_agent continue "$@"
else
    start_agent new "$@"
fi
while true ; do
    cat 1>&2 <<EOF

$AGENT_NAME exited. $KEEPS_RUNNING
  [c] Continue the conversation (Enter)
  [n] Start a new conversation
  [s] Start a shell (type exit to come back here)
EOF
    read_key
    case "$KEY" in
        ""|c)
            start_agent continue "$@"
            ;;
        n)
            start_agent new "$@"
            ;;
        s)
            /bin/bash || true
            ;;
    esac
done
