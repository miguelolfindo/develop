# Setting up Develop server

Develop server runs on the file server (NAS) that holds your photos. It makes small copies of
your raws so Develop on your phone can show and edit them quickly, and it keeps the edits you
make on the phone. Computers at home with Develop help make the copies while you're not using
them, which is much faster (keep Develop and the server at the same version).

Your photos are only ever **read**. The server writes only into its own data folder and into
the one place you choose for photos sent from your phone or computer: an upload folder or, if you
prefer, your library itself. There it only adds photos, and never changes, replaces or removes any.

Not sure whether you need it? The user guide has [examples of when it helps](../../docs/USER-GUIDE.md#when-develop-server-helps),
such as a week away with your photos at home.

No file server? Develop on your Windows computer or Mac can run the same server: in Develop, open
Settings, **Phones**. Nothing below is needed then. See the
[user guide](../../docs/USER-GUIDE.md#your-phone-without-a-file-server).

## Set up on a Synology

You need the **Container Manager** app, from Package Center.

1. **Download it.** Open Container Manager, go to **Registry**, search for `develop-server`,
   select it and press **Download** (choose the `latest` tag).
2. **Start it.** Go to **Image**, select `develop-server` and press **Run**.
   - **Container name:** `develop-server`. Check **Enable auto-restart**.
   - **Network:** choose **Use the same network as Docker Host** (or "host"). Computers at home
     need this to find the server.
   - **Volume settings:** add three kinds of folder now. Container Manager may not let you
     add folders to the container later, so it's easiest to set them all up here.
     - **Your photos:** press **Add Folder** and pick a shared folder that holds your photos.
       For **Mount path** type any name starting with `/`, for example `/photos`, and choose
       **Read-only**. Do the same for every other folder with photos (`/family`, `/scans` and
       so on). You can pick a whole shared folder and choose the photo folders inside it later.
     - **Uploads:** create a folder for photos sent from your phone or computer, for example
       `Uploads` inside your photos shared folder, and add it with a **Mount path** such as
       `/uploads`, **not** read-only. It's the only one of your folders the server writes to,
       and nothing in it is ever overwritten. Even if you don't plan to send photos yet,
       adding it now saves creating the container again later. (Would you rather have them
       filed straight among your photos? Leave this folder out, and add your photos folder
       **not** read-only instead: see [Uploads](#uploads).)
     - **The server's own data:** press **Add Folder** again, open the `docker` folder, press
       **Create folder** and call it `develop-server` (or any name you like), then pick it
       with **Mount path** `/data`, not read-only. Its settings, paired phones, phone edits
       and copies are kept there, so they're safe even if the container is ever created
       again. (If you skip this, Container Manager keeps them inside the container: they
       survive updates, but not deleting the container.)
   - Press **Next** and **Done**. It starts within a few seconds.
3. **Open its page.** On a computer or phone at home, open
   `http://<your file server's address>:8740/`, for example `http://192.168.1.20:8740/`.

The page shows how the copies are doing, the photos that arrived last and your folders with a
picture from each. It loads nothing from the internet. Anyone on your home network can open it,
as they can to pair a phone, and sees those pictures; folders you uncheck show none. Folders are
counted in the background when you open the page, at most once a day.

From that page you can:

- **Choose the photo folders** your phone shows. Until you do, it shows everything you gave the
  server. Once you have checked folders, phones see only those: a folder you add later stays off
  your phones until you check it. Only you change the checks; a computer that helps the server doesn't.
- **Pair your phone:** press "Make a code" and type the code into Develop on your phone.
- **Pause** making copies, if you need the file server for something else, or pause one computer
  so only that one stops helping. The photo it was on goes to another machine at once. Quick
  rating you ask for on a phone still runs on a paused computer.
- **Choose which copies are kept**, and the space for them (see below).
- **Choose the work the file server does itself** (see below).
- **Choose where uploads go:** photos sent from your phone or computer, into one folder or straight
  into your library (see below).
- **Turn on automatic keywords**, so searches find photos nobody gave keywords to (see "Automatic
  keywords").
- **Turn on Tailscale**, to use your photos away from home if you have no VPN (see "Remote access").

If something goes wrong with a photo, the server skips it and continues with the others; the page
lists the photos that couldn't be prepared, and why. A photo held by a computer that never finishes
goes to another, and if the server's own work hangs, it starts it over by itself. Only when that
didn't help does the page show **Restart preparing photos**. It skips the photo the server is stuck
on and keeps the others in line; your photos, edits, stars and paired phones aren't touched, and the
container isn't restarted. If it gets stuck again, check that the photo folders can still be opened.
A photo that was skipped is tried again when its file changes or the container is restarted.

There is nothing to set up on your computers. Develop finds the server by itself and starts
helping, as long as your photos are in Develop's library on that computer. You can pause it
there, at the top of the library panel.

## Updating

In Container Manager:

- If **Image** shows **Update available** next to `develop-server`, select it and press
  **Update**. The container starts again on the new version.
- Otherwise, go to **Registry**, find `develop-server` and press **Download** again
  (`latest`). Then go to **Container**, stop `develop-server`, and choose **Action → Reset**.
  It starts again on the new version with the same folders.

With a data folder (`/data`, see "Set up"), your settings, paired phones, chosen folders,
phone edits and copies stay either way: updating doesn't touch that folder. Without one, use
**Download** and **Reset**, which keeps the container and what's inside it.

## Adding or removing folders later

Some versions of Container Manager let you stop the container, choose **Edit** and change its
folders under **Volume settings**. If yours doesn't, create the container again:

1. Note its folders and mount paths (**Container**, select it, **Details**).
2. If you didn't give it a data folder (`/data`), open Develop on a computer at home first, so
   any edits made on your phone are taken into your library. Without a data folder, a new
   container starts fresh: phones need a new code, and the copies are made again.
3. Stop and delete the container, then run the image again as in "Set up" above, with the same
   folders plus the new one. With the same data folder, everything continues as before.

New photo folders show on the server's page to check.

## Uploads

Develop on your phone and on your computers can send photos to the server. Until you choose where
they go, uploads are off. On the server's page, under **Setup > Uploads**, choose one of these and
press **Save**:

- **Into one folder for uploads.** The server writes only there, so your other folders can all stay
  read-only.
- **Straight into your library.** New photos land among the others, in folders made by your own
  rule. With `{year}/{month}`, a photo taken in July 2026 goes into `2026/07`. The page shows where
  a photo taken today would go. The server has to be allowed to write to the photos folder you
  choose, so that folder must be added **without Read-only**.

**The rule** can use `{year}`, `{month}`, `{day}`, `{name}` (a name you give a batch of photos) and
your own words, with `/` between folders. Everyone shares one rule. In **Filing…**, in the Library
panel of Develop on a computer, you can change it, or give that computer a rule of its own, for
example `{year}/{month} Ana`. The page lists the devices that have one.

Whichever you choose, the server only adds photos and never changes, replaces or removes any:

- A photo that is already there is skipped. Filed into your library, that means anywhere in it, also
  under another name or in another folder. Folders you unchecked on the page aren't looked in. On
  the first day, while the server is still reading a large library for the first time, it may miss some.
- A different photo with the same name is saved as "name (2)". A raw and its JPEG get the same number.
- Photos with no date are not sent, or go into a folder you choose under **Filing…**.
- New files and folders belong to whoever owns the folder they are put in. If you use an older
  `docker-compose.yml`, add `CHOWN` to its `cap_add` line for that.

If the page says the server can't write to the folder you chose, it was added read-only. Add it
again without **Read-only**, or add a separate folder for uploads, as in "Adding or removing folders later". With Docker Compose, add a
line without `:ro`, for example `- /volume1/photo/Uploads:/uploads`, and run
`docker compose up -d` again.

## Automatic keywords

Develop can note what is in your photos, such as beach, dog or birthday, so searches find photos nobody
gave keywords to. The words are kept apart from your own keywords, in the server's data folder; your
photos and edit files aren't changed. They are off until you turn them on. The server's page asks once, the
first time you open it; you can change your answer at any time under **Setup > Automatic keywords**.
There you also choose how sure a word has to be, and can use your own list of words.

Your computers do the looking while Develop is open on them. When none has for ten minutes, the server does
it itself: one photo at a time, only while the machine isn't busy (or as you chose under **Work this machine
does**), with about 1 GB of memory while it looks and none afterward. If less than 1.2 GB is free, it leaves the
looking to your computers and the page says so.

## Remote access

**You already have a VPN into your home network**, such as the one in your router, UniFi Teleport,
WireGuard or your own Tailscale: with it on, Develop on your phone or computer reaches the
server at the same address as at home. There is nothing to set up on the server.

**You don't have one:** the easiest free way is Tailscale, a service for connecting your own
devices, because it comes with the server and nothing needs changing on your router. It is free
for personal use; for business use, see its own terms.

Tailscale is off, and nothing of it runs, until you turn it on. The server's page asks once, the
first time you open it; you can change your answer at any time under **Setup > Away from home**.

1. Press **Turn on Tailscale** on the server's page, open the link it shows, and sign in or make a
   free account. It doesn't get in the way of a Tailscale you already run on your file server.
2. Install the Tailscale app on your phone and sign in with the same account.
3. In Develop on your phone, connect to the address the server's page now shows. It works away
   from home, and at home too while Tailscale is on.

If Develop works at home but not over your VPN, the VPN may be giving your phone an address that
your file server uses for something else, such as a Docker network. Give one of the two another
range of addresses.

## What it works out for itself, and what you can change

- **Processor and memory:** it uses all but one of the file server's processor cores, fewer if
  memory is short (about half a GB per core), always at low priority, and it makes copies
  itself only while the file server isn't busy with anything else. To limit it further, set
  CPU and memory limits in Container Manager's **Resource limitation**; the server follows them.
- **Work this machine does:** on the server's page, choose whether it makes phone copies while it
  isn't busy (the default), whenever one is needed, or not at all. With the last, phones wait
  until a computer with Develop is on. It always makes the small thumbnails; Quick rating always
  runs on your computers.
- **Which copies are kept:** on the server's page, **Phone copies to keep** chooses:
  - **Recently used, up to a limit** (the default). The limit is a tenth of the free space,
    between 2 and 20 GB; change it with **Change** next to "Limit". The least recently used
    copies are removed when it fills, and made again when a phone asks.
  - **All of them**: nothing is removed. A copy takes under 1 MB whatever the camera (it is 2048
    pixels long), so 10,000 raws need about 7 GB.
  - **Only while in use**: copies are removed an hour after they were last used. This saves the
    most space, but phones wait for a new copy each time a raw is opened again: a few seconds on
    a fast processor, longer on a slow one.
- **Port:** the page is on port 8740. If something else on your file server uses it, set the
  container's **Command** to `--port 8750` (computers still find the server by themselves; open
  the page on the new port).
- **Safety:** started as the administrator (the usual way), the server gives up every right
  except reading and writing files and saying whose a new file is, so it can read your photo
  folders whatever their permissions. The server never writes to your photo folders, except to
  add photos in the place you choose for uploads. Folders you add **Read-only** it can't write to
  at all (see Uploads).
- The server's page only opens on your home network (and through a VPN into it).

## With Docker Compose (other file servers, or for the technically minded)

Any system with Docker works: save [`docker-compose.yml`](docker-compose.yml) in a folder of
its own, change the photo folder lines (`<folder on your file server>:<anywhere>:ro`, one per
folder), and run `docker compose up -d` in that folder. On a Synology you can paste it into a
Container Manager **Project** instead. The server's data goes in a Docker volume, so there is no
folder to create. To update, run `docker compose pull` and then `docker compose up -d`.

The file also adds the security settings only Compose can give (a read-only system and no
rights beyond reading and writing files and saying whose they are). Optional `cpuset` and `mem_limit` lines are there to uncomment
(older kernels, such as some Synology models', don't support `cpus`; use `cpuset`).

## Details

- The image is `ghcr.io/miguelolfindo/develop-server`, also on Docker Hub (`latest`, or a
  version such as `0.6.8`), built for x86-64 (without AVX2, so small file-server processors run
  it) by this repository's "Server image" workflow from `server/docker/Dockerfile`.
- Photo folders are found wherever they're mounted in the container (any mount outside the
  system's own folders and `/data`), or inside `/library`. They're shown by their folder name.
- Threads follow the cores and memory available inside the container. `--threads`,
  `--cache-limit-gb` and `--idle-below` (percent busy, default 25) can be added as the command;
  the space chosen on the page wins over `--cache-limit-gb`. `--no-self` starts the server leaving
  copies to your computers; a choice made on the page wins over it.
- Small thumbnails for the filmstrip are kept in the data folder (`small-thumbs`), made along with
  each photo's working copy or when a computer first asks for them. `--thumb-size` (longest side in
  pixels, default 200) and `--thumb-quality` (1 to 100, default 60) change them; they are then made
  again as they're needed.
- HEIC photos can't be opened by the server itself on Linux. Computers with Develop that have joined it send a
  picture of each, at most 1024 pixels across (around 200 KB), kept in the data folder (`from-computers`).
  Deleting that folder is safe: restart the server, and the computers make them again.
- Ports: 8740 (TCP, or `--port`) for the page, phones and computers; 8741 (UDP, or
  `--discovery-port`) for computers and phones finding the server. That's why the container uses
  the host's network. If you change the discovery port, start Develop on computers with
  `DEVELOP_DISCOVERY_PORT` set to it, or give them the server's address with `DEVELOP_SERVER`
  (for example `http://192.168.1.20:8740`); the phone can always take a typed address. The
  server's own Tailscale uses any free port.
- Computers prove they can read the library before they may help: the server finds their
  library folders by a few photos they name, then asks for a fingerprint of part of one.
