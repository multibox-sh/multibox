ARG BASE_IMAGE=nvcr.io/nvidia/base/ubuntu:24.04
FROM ${BASE_IMAGE}

USER root

RUN apt-get update && \
    apt-get install -y --no-install-recommends \
            ca-certificates curl git less make tzdata && \
    rm -rf /var/lib/apt/lists/*

COPY policy.yaml /etc/openshell/policy.yaml

RUN mkdir -p -m 755 /etc/apt/keyrings \
	&& out=$(mktemp) && curl -o$out https://cli.github.com/packages/githubcli-archive-keyring.gpg \
	&& cat $out | tee /etc/apt/keyrings/githubcli-archive-keyring.gpg > /dev/null \
	&& chmod go+r /etc/apt/keyrings/githubcli-archive-keyring.gpg \
	&& mkdir -p -m 755 /etc/apt/sources.list.d \
	&& echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" | tee /etc/apt/sources.list.d/github-cli.list > /dev/null \
	&& apt update \
	&& apt install gh -y

RUN curl -LsSf https://astral.sh/uv/install.sh | UV_INSTALL_DIR=/usr/local/bin sh
RUN curl -fsSL https://chatgpt.com/codex/install.sh | CODEX_HOME=/usr/local/lib/codex CODEX_INSTALL_DIR=/usr/local/bin sh
RUN curl -fsSL https://tuicr.dev/install.sh | TUICR_INSTALL_YES=1 TUICR_INSTALL_DIR=/usr/local/bin sh

ADD entrypoint.sh /usr/local/bin/

RUN useradd -d /sandbox -m sandbox

USER sandbox
WORKDIR /sandbox

ADD bashrc /sandbox/.bashrc

# Claude Code explicitly doesn't support root installs, not worth working around
RUN . /sandbox/.bashrc && curl -fsSL https://claude.ai/install.sh | bash
