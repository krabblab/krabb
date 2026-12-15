# syntax=docker/dockerfile:1

# The Krabb core image: the CLI and daemon on Debian slim, with no plugins, run as a
# non-root user on a read-only root. krabb-distribution/container/context.sh prepares the
# build context, one folder per architecture holding verified binaries.
#
# The base is pinned by digest and packages come from the Debian snapshot that base was
# built from, so the same inputs build the same image.

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

ARG SNAPSHOT=20261123T000000Z
ARG TARGETARCH

# Shell tools must work inside, so the image keeps Debian's userland. curl and tar install
# plugins, and tini reaps the orphans shell commands leave behind, because the daemon does
# not. git is left out: it only builds plugins from source, which needs a toolchain the
# image does not carry, and it would add perl and about 75 MB.
RUN sed -i \
        -e "s|http://deb.debian.org/debian-security|http://snapshot.debian.org/archive/debian-security/${SNAPSHOT}|" \
        -e "s|http://deb.debian.org/debian|http://snapshot.debian.org/archive/debian/${SNAPSHOT}|" \
        /etc/apt/sources.list.d/debian.sources \
    && apt-get -o Acquire::Check-Valid-Until=false update \
    && apt-get install --yes --no-install-recommends \
        ca-certificates curl tini \
    && rm -rf /var/lib/apt/lists/* /var/log/* /var/cache/ldconfig/aux-cache \
    && useradd --uid 10001 --user-group --home-dir /data --no-create-home --shell /bin/bash krabb \
    && install -d -o krabb -g krabb -m 0700 /data

COPY --chmod=0755 ${TARGETARCH}/krabb ${TARGETARCH}/krabb-daemon /usr/local/lib/krabb/
COPY --chmod=0755 entrypoint.sh /usr/local/lib/krabb/launch
COPY --chmod=0755 health.sh /usr/local/bin/krabb-health

# A new image replaces Krabb here, so `krabb update` points at the image instead.
RUN ln -s /usr/local/lib/krabb/launch /usr/local/bin/krabb \
    && ln -s /usr/local/lib/krabb/launch /usr/local/bin/krabb-daemon \
    && printf '%s%s%s\n' '{"by": "The container image", ' \
        '"update": "docker compose pull && docker compose up -d", ' \
        '"restart": "docker compose restart"}' \
        > /usr/local/lib/krabb/krabb.managed

# Everything Krabb writes lives in the home volume. The OS keyring is absent here, so the
# credentials key is a file in the home too. Logs also go to the output, where container
# runtimes collect them.
ENV KRABB_HOME=/data \
    HOME=/data \
    KRABB_KEYRING=0 \
    KRABB_LOG_STDERR=1 \
    KRABB_WHATSAPP_LISTEN=0.0.0.0:8787 \
    KRABB_LINE_LISTEN=0.0.0.0:8791

USER 10001:10001
WORKDIR /data
VOLUME /data

HEALTHCHECK --interval=30s --timeout=10s --start-period=60s --retries=3 \
    CMD ["krabb-health"]

ENTRYPOINT ["tini", "--"]
CMD ["krabb-daemon"]
