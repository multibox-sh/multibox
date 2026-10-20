ARG BASE_IMAGE=ghcr.io/nvidia/openshell-community/sandboxes/base:latest
FROM ${BASE_IMAGE}

USER root

RUN apt-get update && \
    apt-get install -y --no-install-recommends \
            less && \
    rm -rf /var/lib/apt/lists/*

COPY policy.yaml /etc/openshell/policy.yaml

RUN npm install -g @openai/codex
ADD codex.sh /usr/local/bin/

USER sandbox

# The base image has a global virtual environment, but we want
# our venv to be managed by uv at the project level.
ENV PATH="/usr/local/bin:/usr/bin:/bin" \
    VIRTUAL_ENV=
ADD bashrc /sandbox/.bashrc

ENTRYPOINT ["/bin/bash"]
