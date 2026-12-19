# Setting up Develop server

Develop server runs on the file server (NAS) that holds your photos. It makes small copies of
your raws so Develop on your phone can show and edit them quickly, and it keeps the edits you
make on the phone. Computers at home with Develop help make the copies while you're not using
them, which is much faster.

Your photos are only ever **read**. Nothing is written into your photo folders.

## Set up on a Synology

You need the **Container Manager** app, from Package Center.

1. **Download it.** Open Container Manager, go to **Registry**, search for `develop-server`,
   select it and press **Download** (choose the `latest` tag).
2. **Start it.** Go to **Image**, select `develop-server` and press **Run**.
   - **Container name:** `develop-server`. Tick **Enable auto-restart**.
   - **Network:** choose **Use the same network as Docker Host** (or "host"). Computers at home
     need this to find the server.
   - **Volume settings:** press **Add Folder** and pick a shared folder that holds your photos.
     For **Mount path** type any name starting with `/`, for example `/photos`, and choose
     **Read-only**. Do the same for every other folder with photos (`/family`, `/scans` and so
     on). You can pick a whole shared folder and choose the photo folders inside it later.
   - **Optional, the server's own data:** press **Add Folder** again, open the `docker` folder,
     press **Create folder** and call it `develop-server`, then pick it with **Mount path**
     `/data` (not read-only). Its copies, paired phones and phone edits are then kept there.
     If you skip this, Container Manager keeps them for you.
   - Press **Next** and **Done**. It starts within a few seconds.
3. **Open its page.** On a computer or phone at home, open
   `http://<your file server's address>:8740/`, for example `http://192.168.1.20:8740/`.

From that page you can:

- **Choose the photo folders** your phone shows. If you use Develop on a computer at home, you
  don't need to: when Develop finds the server, it tells it which folders are in its library,
  and they're ticked by themselves, even if the computer reaches them by another name or drive
  letter. Without a computer, tick the folders that hold photos.
- **Pair your phone:** press "Make a code" and type the code into Develop on your phone.
- **Pause** making copies, if you need the file server for something else.
- **Change the space for copies** (see below).
- **Choose the upload folder**, where photos sent from your phone or computer go (see below).
- **Turn on remote access**, to use your photos away from home (see below).

There is nothing to set up on your computers. Develop finds the server by itself and starts
helping, as long as your photos are in Develop's library on that computer. You can pause it
there, at the top of the library panel.

## Updating

In Container Manager, go to **Registry**, find `develop-server` and press **Download** again
(`latest`). Then go to **Container**, stop `develop-server`, and choose **Action → Reset** to
start it again on the new version, with the same settings. Your paired phones, chosen folders,
copies and phone edits stay.

## Adding or removing photo folders later

Stop the container in **Container**, choose **Edit**, change the folders under **Volume
settings**, and start it again. New folders show on the server's page to tick.

## Uploads

Develop on your phone and on your computers can send photos to the server. They all go into one
folder you choose, filed into folders by date if you like (for example by year and month); you
set the filing in Develop. Nothing is ever overwritten: a photo already there is skipped, and a
different photo with the same name is saved as "name (2)".

The server only reads your photo folders, so give it one folder it may write to:

1. Create a folder for uploads in a shared folder, for example `Uploads` inside your photos.
2. Stop the container in **Container**, choose **Edit**, and under **Volume settings** press
   **Add Folder**, pick that folder, give it a **Mount path** such as `/uploads`, and leave
   **Read-only** off. Start it again.
3. On the server's page, choose it under **Uploads** and press **Save**.

If you'd rather file uploads into a folder you already gave the server read-only, change that
folder's line to not read-only instead. The server then writes only into the folder you choose
on its page, never anywhere else. With Docker Compose, add a line without `:ro`, for example
`- /volume1/photo/Uploads:/uploads`.

## Remote access

Press **Connect for remote access** on the server's page and sign in with Google, Microsoft or
Apple. This uses Tailscale, a free service for connecting your own devices; nothing needs
changing on your router, and it doesn't get in the way of a Tailscale you already run on your
file server. Then install the Tailscale app on your phone and sign in with the same account.
Develop on your phone then reaches your server from anywhere.

## What it works out for itself, and what you can change

- **Processor and memory:** it uses all but one of the file server's processor cores, fewer if
  memory is short (about half a GB per core), always at low priority, and it makes copies
  itself only while the file server isn't busy with anything else. To limit it further, set
  CPU and memory limits in Container Manager's **Resource limitation**; the server follows them.
- **Space for copies:** a tenth of the free space, between 2 and 20 GB. Change it on the
  server's page with **Change** next to "Copies kept". The oldest copies are removed when it
  fills.
- **Port:** the page is on port 8740. If something else on your file server uses it, set the
  container's **Command** to `--port 8750` (computers still find the server by themselves; open
  the page on the new port).
- **Safety:** started as the administrator (the usual way), the server gives up every right
  except reading and writing files, so it can read your photo folders whatever their
  permissions. Your photo folders are mounted read-only, and the server never writes to them,
  except the one upload folder you choose (see Uploads).
- The server's page only opens on your home network (and through your own Tailscale).

## With Docker Compose (other file servers, or for the technically minded)

Any system with Docker works: save [`docker-compose.yml`](docker-compose.yml) in a folder of
its own, change the photo folder lines (`<folder on your file server>:<anywhere>:ro`, one per
folder), and run `docker compose up -d` in that folder. On a Synology you can paste it into a
Container Manager **Project** instead. The server's data goes in a Docker volume, so there is no
folder to create. To update, run `docker compose pull` and then `docker compose up -d`.

The file also adds the security settings only Compose can give (a read-only system and no
rights beyond reading files). Optional `cpuset` and `mem_limit` lines are there to uncomment
(older kernels, such as some Synology models', don't support `cpus`; use `cpuset`).

## Details

- The image is `ghcr.io/miguelolfindo/develop-server`, also on Docker Hub (`latest`, or a
  version such as `0.5.5`), built for x86-64 (without AVX2, so small file-server processors run
  it) by this repository's "Server image" workflow from `server/docker/Dockerfile`.
- Photo folders are found wherever they're mounted in the container (any mount outside the
  system's own folders and `/data`), or inside `/library`. They're shown by their folder name.
- Threads follow the cores and memory available inside the container. `--threads`,
  `--cache-limit-gb` and `--idle-below` (percent busy, default 25) can be added as the command;
  the space chosen on the page wins over `--cache-limit-gb`.
- Ports: 8740 (TCP, or `--port`) for the page, phones and computers; 8741 (UDP, or
  `--discovery-port`) for computers and phones finding the server. That's why the container uses
  the host's network. If you change the discovery port, start Develop on computers with
  `DEVELOP_DISCOVERY_PORT` set to it, or give them the server's address with `DEVELOP_SERVER`
  (for example `http://192.168.1.20:8740`); the phone can always take a typed address. The
  server's own Tailscale uses any free port.
- Computers prove they can read the library before they may help: the server finds their
  library folders by a few photos they name, then asks for a fingerprint of part of one.
