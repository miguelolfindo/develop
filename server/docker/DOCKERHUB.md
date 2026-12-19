# Develop server

The file-server side of [Develop](https://github.com/miguelolfindo/develop), a free raw photo
editor. It runs on the file server (NAS) that holds your photos and makes small copies of your
raws so Develop on your phone can show and edit them quickly. It keeps the edits made on the
phone, and computers at home with Develop help make the copies while you're not using them.
Photos sent from your phone or computer go into one upload folder you choose, filed by date
if you like.

Your photos are only ever read, apart from that one upload folder, and nothing is ever
overwritten.

## Run it

On a Synology, in **Container Manager**: **Registry**, search for `develop-server`, download
it, then **Image → Run**:

- **Network:** choose **Use the same network as Docker Host**, so computers at home find it.
- **Volume settings:** add each folder with photos (tick **Read-only**), mounted anywhere, for
  example `/photos`. Optionally add a folder for the server's own data at `/data`, and a
  folder for uploads (not read-only), for example `/uploads`.

Then open `http://<your file server's address>:8740/` to pair your phone.

Full steps, and a setup file for Docker Compose:
[SETUP.md](https://github.com/miguelolfindo/develop/blob/develop-server/server/docker/SETUP.md).

Licence: GPL-3.0-or-later.
