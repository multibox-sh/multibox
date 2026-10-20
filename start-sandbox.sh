#!/bin/bash
openshell sandbox create \
    --from localhost/linux-mcp-server-openshell \
    --provider github-linux-mcp-server \
    --provider codex-api \
    --env GIT_AUTHOR_NAME="$(git config user.name)" \
    --env GIT_AUTHOR_EMAIL="$(git config user.email)" \
    --env GIT_COMMITTER_NAME="$(git config user.name)" \
    --env GIT_COMMITTER_EMAIL="$(git config user.email)" \
    "$@"
