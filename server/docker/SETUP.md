# Setting up Develop server

Develop server runs on the file server (NAS) that holds your photo library. It makes small
copies of your raws so Develop on your phone can show and edit them quickly, and it keeps the
edits you make on the phone. Computers at home with Develop help make the copies while you're
not using them, which is much faster.

Your photos are only ever **read**. Nothing is written into your photo library.

## You need

- A file server that can run Docker containers.
- The folder your photos are in, for example `/volume1/Photos`.

## Set up

1. Copy this folder (`Dockerfile`, `docker-compose.yml` and the `develop-server` program) to
   your file server, for example into a `develop-server` folder where you keep your Docker
   containers.
2. In `docker-compose.yml`, check the line that ends in `:/library:ro`. The part before it
   should be your photo folder. If yours is `/volume1/Photos`, leave it.
3. Start it, in that folder:

   ```
   docker compose up -d --build
   ```

   The first time takes a few minutes.

4. On a computer or phone at home, open `http://<your file server's address>:8740/`.

That page shows how the server is doing. From there you can:

- **Pair your phone:** press "Make a code" and type the code into Develop on your phone.
- **Pause** making copies, if you need the file server for something else.
- **Turn on remote access**, to use your photos away from home (see below).

There is nothing to set up on your computers. Develop finds the server by itself and starts
helping, as long as your photo library is in Develop's library on that computer. You can pause
it there, at the top of the library panel.

## Remote access

Press **Connect for remote access** on the server's page and sign in with Google, Microsoft or
Apple. This uses Tailscale, a free service for connecting your own devices; nothing needs
changing on your router. Then install the Tailscale app on your phone and sign in with the same
account. Develop on your phone then reaches your server from anywhere.

## Good to know

- The server keeps its copies, your paired phones and the edits from your phone in the `data`
  folder next to `docker-compose.yml`. Copies use up to 20 GB; change `--cache-limit-gb` in
  `docker-compose.yml` for more or less.
- It uses at most 3 processor cores and 3 GB of memory, at low priority, and it makes copies
  itself only when the file server isn't busy with anything else.
- The server's page only opens on your home network (and through your own Tailscale).

## For the technically minded (optional)

- The container runs as root so it can read the library whatever its folder permissions, with
  every other right taken away (`cap_drop: ALL`, plus only `DAC_READ_SEARCH` for reading), a
  read-only system, and the library mounted read-only. To run as your own user instead, set
  `user:` in `docker-compose.yml` to a user that can read the library and write `./data`, and
  remove the `cap_add` line.
- `cpuset` is used rather than `cpus`, which some file servers' systems don't support; there is
  no swap limit for the same reason. `--threads` should match the cores in `cpuset`.
- Ports: 8740 (TCP) for the page, phones and computers; 8741 (UDP) for computers finding the
  server. The container uses the host's network for that.
- Computers prove they can read the library before they may help: the server names a random
  photo in one of their library folders and asks for a fingerprint of part of it.
