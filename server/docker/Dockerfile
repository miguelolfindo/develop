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
# For automatic keywords, when the server looks at photos itself (CLIP, MIT licence).
COPY models /opt/develop/models
RUN chmod 755 /opt/develop/develop-server && mkdir -p /library /data
# Photo folders can be mounted anywhere (a file server's container setup asks where); the server
# finds them. Its own data (copies, paired phones, phone edits) goes in /data: mount a folder
# there to keep it in a place you choose, else the container keeps it in a volume of its own.
VOLUME ["/data"]
# Runs at low priority (nice 10), so the file server's other work comes first. Started as root,
# it gives up every right but reading and writing files. The threads and the space for copies
# follow the machine.
EXPOSE 8740/tcp 8741/udp
ENTRYPOINT ["nice", "-n", "10", "/opt/develop/develop-server", "--library", "/library", "--data", "/data", "--find-mounts"]
