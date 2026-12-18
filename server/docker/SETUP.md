# Setting up Develop server

Develop server runs on the file server that holds your photo library. It makes small copies of
your raws for Develop on your phone, and keeps the edits you make on the phone. Computers with
Develop that share the library help make the copies while you're not busy on them.

## What it needs

- Docker, with Compose.
- Your photo library, as a folder on the file server.
- A user (by number) that can **read** the library. The server never changes your photos.
- About 3 GB of memory to spare while it makes copies, and room for the copies (20 GB by
  default; change `--cache-limit-gb`).

## Before the first start

1. In the library, make a folder called `.develop`, and let that user **write** to it. The
   server keeps two things there: the key that lets your computers help, and the edits made on
   your phone. Nothing else in the library is ever written.
2. Next to `docker-compose.yml`, make a folder called `data`, writable by that user. The server
   keeps its copies, your paired phones and the remote-access sign-in there.
3. Put the `develop-server` program next to the `Dockerfile`.
4. Set these, in a `.env` file next to `docker-compose.yml` or in your shell:
   - `PHOTOS`: the library folder, for example `/volume1/Photos`
   - `DEVELOP_UID` and `DEVELOP_GID`: the user that can read the library

## Start

```
docker compose build
docker compose up -d
```

Then open `http://<file server address>:8740/` in a browser at home. That page shows how the
server is doing, has a Pause button, makes the code to pair your phone, and turns on remote
access.

## Limits in docker-compose.yml

- `cpuset: "1-3"` keeps processor core 0 free for everything else. Use `cpuset`, not `cpus`:
  some file servers' systems don't support `cpus`.
- `cpu_shares: 256` gives other services on the file server priority.
- `mem_limit: 3g`, with no swap limit (some systems don't support one).
- `--threads 3` matches the cores in `cpuset`.
- On top of these, the server makes copies itself only while the processor is otherwise idle
  (`--idle-below 25`, in percent).

## Network

The container uses the host's network so that computers at home can find it by themselves
(a broadcast on UDP port 8741). The server answers on TCP port 8740.

The setup page only answers on the home network. Phones need a pairing code from that page;
computers need the key in the library's `.develop` folder, which only computers that can read
the library can see.

## Remote access

The image includes Tailscale. "Connect for remote access" on the setup page signs the server in
to your Tailscale account; nothing else needs opening on your router. On your phone, install
Tailscale and sign in with the same account. Tailscale's sign-in state is kept in `data`.
