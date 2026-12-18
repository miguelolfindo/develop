# Setting up Develop server

Develop server runs on the file server (NAS) that holds your photo library. It makes small
copies of your raws so Develop on your phone can show and edit them quickly, and it keeps the
edits you make on the phone. Computers at home with Develop help make the copies while you're
not using them, which is much faster.

Your photos are only ever **read**. Nothing is written into your photo library.

## You need

- A file server that runs containers. On a Synology this is the **Container Manager** app,
  from Package Center.
- To know which shared folder your photos are in, for example `Photos`.

## Set up on a Synology

1. In **File Station**, open the `docker` shared folder (Container Manager made it) and create a
   folder in it called `develop-server`.
2. Open **Container Manager**, go to **Project** and press **Create**.
3. Fill in:
   - **Project name:** `develop-server`
   - **Path:** the `docker/develop-server` folder you just made
   - **Source:** "Create docker-compose.yml"
4. Paste this into the box:

   ```yaml
   services:
     develop-server:
       image: ghcr.io/miguelolfindo/develop-server:latest
       container_name: develop-server
       restart: unless-stopped
       network_mode: host
       cpuset: "1-3"
       cpu_shares: 256
       mem_limit: 3g
       read_only: true
       tmpfs: [/tmp]
       cap_drop: [ALL]
       cap_add: [DAC_OVERRIDE]
       security_opt: ["no-new-privileges:true"]
       command: ["--port", "8740", "--threads", "3", "--cache-limit-gb", "20"]
       volumes:
         - /volume1/Photos:/library:ro
         - ./data:/data
   ```

5. If your photos are not in the `Photos` shared folder on Volume 1, change
   `/volume1/Photos` to yours (for example `/volume1/Pictures`). Leave `:/library:ro` as it is:
   the `ro` keeps your photos read-only.
6. Press **Next** until you reach **Done**. Container Manager downloads Develop server and starts
   it. This takes a minute or two.
7. On a computer or phone at home, open `http://<your file server's address>:8740/`, for example
   `http://192.168.1.20:8740/`. That's the server's page.

From that page you can:

- **Pair your phone:** press "Make a code" and type the code into Develop on your phone.
- **Pause** making copies, if you need the file server for something else.
- **Turn on remote access**, to use your photos away from home (see below).

There is nothing to set up on your computers. Develop finds the server by itself and starts
helping, as long as your photo library is in Develop's library on that computer. You can pause
it there, at the top of the library panel.

## Updating

In Container Manager, go to **Project**, select `develop-server`, then **Action → Build**. It
downloads the newest Develop server and restarts it. Your paired phones, copies and phone edits
stay.

## Remote access

Press **Connect for remote access** on the server's page and sign in with Google, Microsoft or
Apple. This uses Tailscale, a free service for connecting your own devices; nothing needs
changing on your router. Then install the Tailscale app on your phone and sign in with the same
account. Develop on your phone then reaches your server from anywhere.

## Good to know

- The server keeps its copies, your paired phones and the edits from your phone in the `data`
  folder inside `docker/develop-server`. Copies use up to 20 GB; change `20` in the `command`
  line for more or less.
- It uses at most 3 processor cores and 3 GB of memory, at low priority, and it makes copies
  itself only when the file server isn't busy with anything else.
- `cpuset: "1-3"` is for a file server with 4 processor cores. With 2 cores, change it to `"1"`
  and `--threads` to `"1"`.
- The server's page only opens on your home network (and through your own Tailscale).

## Other file servers and computers

Any system with Docker works the same way: save the setup above as `docker-compose.yml` in a
folder of its own, change the photo folder, and run `docker compose up -d` in that folder. To
update, run `docker compose pull` and then `docker compose up -d`.

## For the technically minded (optional)

- The image is `ghcr.io/miguelolfindo/develop-server` (`latest`, or a version such as `0.5.5`),
  built for x86-64 by this repository's "Server image" workflow. `server/docker/Dockerfile` is
  what it's built from.
- The container runs as root so it can read the library whatever its folder permissions, with
  every other right taken away (`cap_drop: ALL`, plus only `DAC_OVERRIDE` for reading the
  library and writing `./data`), a read-only system and the library mounted read-only. To run
  as your own user instead, add `user: "<uid>:<gid>"` for a user that can read the library and
  write `./data`, and remove the `cap_add` line.
- `cpuset` and `cpu_shares` are used rather than `cpus`, and there's no swap limit, because
  some file servers' older kernels don't support those. `--threads` should match the cores in
  `cpuset`.
- Ports: 8740 (TCP) for the page, phones and computers; 8741 (UDP) for computers finding the
  server. That's why the container uses the host's network.
- Computers prove they can read the library before they may help: the server names a random
  photo in one of their library folders and asks for a fingerprint of part of it.
