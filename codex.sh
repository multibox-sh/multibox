#!/bin/bash

printenv OPENAI_API_KEY | codex login --with-api-key
exec codex --dangerously-bypass-approvals-and-sandbox "$@"

