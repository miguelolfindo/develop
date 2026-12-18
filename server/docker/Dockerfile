# Develop server: makes working copies of a photo library's raws for Develop on the phone.
# The develop-server program is built beforehand and copied in (by the "Server image" workflow;
# see .github/workflows/server-image.yml). Tailscale comes from its own Debian package source, for the
# optional remote access.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && curl -fsSL https://pkgs.tailscale.com/stable/debian/bookworm.noarmor.gpg -o /usr/share/keyrings/tailscale-archive-keyring.gpg \
 && curl -fsSL https://pkgs.tailscale.com/stable/debian/bookworm.tailscale-keyring.list -o /etc/apt/sources.list.d/tailscale.list \
 && apt-get update \
 && apt-get install -y --no-install-recommends tailscale \
 && apt-get purge -y curl && apt-get autoremove -y \
 && rm -rf /var/lib/apt/lists/*
COPY develop-server /opt/develop/develop-server
RUN chmod 755 /opt/develop/develop-server
# docker-compose.yml sets who it runs as and takes every right away except reading the library.
EXPOSE 8740/tcp 8741/udp
ENTRYPOINT ["/opt/develop/develop-server", "--library", "/library", "--data", "/data"]
