#!/bin/bash

set -xeuo pipefail

CLIENT=
PROJECT=
TASK=

usage() {
    echo "Usage: start-sandbox.sh (--bare|--claude|--codex) <project>/<task>" 1>&2
}

while [[ "$#" -gt 0 ]] ; do
    case "$1" in
        --bare)
            CLIENT=bare
            ;;
        --codex)
            CLIENT=codex
            ;;
        --claude)
            CLIENT=claude
            ;;
        -*)
            usage
            exit 1
            ;;
        */*)
            PROJECT=${1%%/*}
            TASK=${1#*/}
            ;;
    esac
    shift
done

if [[ -z $PROJECT ||  -z $TASK || -z $CLIENT ]] ; then
    usage
    exit 1
fi

case "$PROJECT" in
    linux-mcp-server)
        REPO="https://github.com/rhel-lightspeed/linux-mcp-server.git"
        ;;
    *)
        echo "Project $PROJECT is not supported" 1>&2
        exit 1
        ;;
esac

CONTAINER_FILES=(
    bashrc
    Containerfile
    entrypoint.sh
)

file_time=$(stat -t '%Y' -f '%m' "${CONTAINER_FILES[@]}" | sort -n | tail -1)
image_time=$(podman inspect --format '{{.Created.Unix}}' linux-mcp-server-openshell || echo 0)

if [[ $file_time -gt $image_time ]] ; then
    podman build -t "$PROJECT-openshell" .
fi

openshell sandbox create \
    --from "localhost/$PROJECT-openshell" \
    --provider "github-$PROJECT" \
    --provider enmaas \
    --env GIT_AUTHOR_NAME="$(git config user.name)" \
    --env GIT_AUTHOR_EMAIL="$(git config user.email)" \
    --env GIT_COMMITTER_NAME="$(git config user.name)" \
    --env GIT_COMMITTER_EMAIL="$(git config user.email)" \
    --env SBOX_CLIENT="$CLIENT" \
    --env SBOX_REPO="$REPO" \
    --env SBOX_TASK="$TASK" \
    --name "mcp-$TASK"
#    -- \
#    /usr/local/bin/entrypoint.sh

