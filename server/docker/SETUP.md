# Setting up Develop server

Develop server runs on the file server (NAS) that holds your photos. It makes small copies of
your raws so Develop on your phone can show and edit them quickly, and it keeps the edits you
make on the phone. Computers at home with Develop help make the copies while you're not using
them, which is much faster.

Your photos are only ever **read**. Nothing is written into your photo folders.

## You need

- A file server that runs containers. On a Synology this is the **Container Manager** app,
  from Package Center.
- To know where your photos are. On a Synology, open **File Station**, right-click the shared
  folder that holds them and choose **Properties**: **Location** shows its path, for example
  `/volume1/photo`.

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
       read_only: true
       tmpfs: [/tmp]
       cap_drop: [ALL]
       cap_add: [DAC_OVERRIDE]
       security_opt: ["no-new-privileges:true"]
       volumes:
         - /volume1/photo:/library/photo:ro
         - ./data:/data
   ```

5. Change the `/volume1/photo:/library/photo:ro` line to your photo folder: the part before the
   first colon is the folder's **Location**, and the name after `/library/` is how it's shown
   (any name). Keep `:ro` at the end: it keeps your photos read-only.

   **Photos in more than one place?** Add a line for each, for example:

   ```yaml
         - /volume1/photo:/library/photo:ro
         - /volume2/Family/Scans:/library/Scans:ro
   ```

   You can also give a whole shared folder and pick the photo folders inside it later.
6. Press **Next** until you reach **Done**. Container Manager downloads Develop server and starts
   it. This takes a minute or two.
7. On a computer or phone at home, open `http://<your file server's address>:8740/`, for example
   `http://192.168.1.20:8740/`. That's the server's page.

From that page you can:

- **Choose the photo folders** your phone shows. If you use Develop on a computer at home, you
  don't need to: when Develop finds the server, it tells it which folders are in its library,
  and they're ticked by themselves, even if the computer reaches them by another name or drive
  letter. Without a computer, tick the folders that hold photos.
- **Pair your phone:** press "Make a code" and type the code into Develop on your phone.
- **Pause** making copies, if you need the file server for something else.
- **Change the space for copies** (see below).
- **Turn on remote access**, to use your photos away from home (see below).

There is nothing to set up on your computers. Develop finds the server by itself and starts
helping, as long as your photos are in Develop's library on that computer. You can pause it
there, at the top of the library panel.

## Updating

In Container Manager, go to **Project**, select `develop-server`, then **Action → Build**. It
downloads the newest Develop server and restarts it. Your paired phones, chosen folders, copies
and phone edits stay.

## Remote access

Press **Connect for remote access** on the server's page and sign in with Google, Microsoft or
Apple. This uses Tailscale, a free service for connecting your own devices; nothing needs
changing on your router. Then install the Tailscale app on your phone and sign in with the same
account. Develop on your phone then reaches your server from anywhere.

## What it works out for itself, and what you can change

- **Processor and memory:** it uses all but one of the file server's processor cores, fewer if
  memory is short (about half a GB per core), always at low priority, and it makes copies itself only
  while the file server isn't busy with anything else. To use fewer cores, add
  `command: ["--threads", "2"]` under `security_opt`.
- **Space for copies:** a tenth of the free space, between 2 and 20 GB, kept in the `data`
  folder inside `docker/develop-server`. Change it on the server's page with **Change** next to
  "Copies kept". The oldest copies are removed when it fills.
- **Port:** the page is on port 8740. If something else on your file server uses it, add
  `command: ["--port", "8750"]` (computers still find the server by themselves; open the page on
  the new port).
- The server's page only opens on your home network (and through your own Tailscale).

## Other file servers and computers

Any system with Docker works the same way: save the setup above as `docker-compose.yml` in a
folder of its own, change the photo folder lines, and run `docker compose up -d` in that folder.
To update, run `docker compose pull` and then `docker compose up -d`.

## For the technically minded (optional)

- The image is `ghcr.io/miguelolfindo/develop-server` (`latest`, or a version such as `0.5.5`),
  built for x86-64 (without AVX2, so small file-server processors run it) by this repository's
  "Server image" workflow from `server/docker/Dockerfile`.
- The container runs as root so it can read the photo folders whatever their permissions, with
  every other right taken away (`cap_drop: ALL`, plus only `DAC_OVERRIDE`), a read-only system
  and the photo folders mounted read-only. To run as your own user instead, add
  `user: "<uid>:<gid>"` for a user that can read the photos and write `./data`, and remove the
  `cap_add` line.
- Threads follow `nproc` and memory inside the container, so `cpuset`, `cpus` and `mem_limit`
  are honoured if you add them (on older kernels, such as some Synology models', `cpus` isn't
  supported: use `cpuset`). `--threads`, `--cache-limit-gb` and `--idle-below` (percent busy,
  default 25) set the rest; the space chosen on the page wins over `--cache-limit-gb`.
- Ports: 8740 (TCP, or `--port`) for the page, phones and computers; 8741 (UDP) for computers
  finding the server. That's why the container uses the host's network.
- Computers prove they can read the library before they may help: the server finds their
  library folders by a few photos they name, then asks for a fingerprint of part of one.
