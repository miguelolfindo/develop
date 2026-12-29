# Develop server

The file-server side of [Develop](https://github.com/miguelolfindo/develop), a free raw photo
editor. It runs on the file server (NAS) that holds your photos and makes small copies of your
raws so Develop on your phone can show and edit them quickly. It keeps the edits made on the
phone, and computers at home with Develop help make the copies while you're not using them.
Photos sent from your phone or computer go into one upload folder you choose, or straight into
your library, filed by date if you like.

The server only reads your photos. It adds new ones only where you let it, and never changes,
overwrites or removes any.

## Run it

On a Synology, in **Container Manager**: **Registry**, search for `develop-server`, download
it, then **Image → Run**:

- **Network:** choose **Use the same network as Docker Host**, so computers at home find it.
- **Volume settings:** add each folder with photos (check **Read-only**, unless uploads are to go
  straight among them), mounted anywhere, for
  example `/photos`. Optionally add a folder for the server's own data at `/data`, and a
  folder for uploads (not read-only), for example `/uploads`.

Then open `http://<your file server's address>:8740/` to pair your phone.

Full steps, and a setup file for Docker Compose:
[SETUP.md](https://github.com/miguelolfindo/develop/blob/main/server/docker/SETUP.md).

License: GPL-3.0-or-later.
