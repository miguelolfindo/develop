# Develop user guide

Develop is a fast, free raw photo editor for Windows and macOS. Every adjustment runs on the
graphics card, so sliders respond instantly even on 61-megapixel files. This guide
covers everything the app does, in the order you would use it.

**Contents**

1. [Installing and updating](#1-installing-and-updating)
2. [The window](#2-the-window)
   - [A large display, or two](#a-large-display-or-two) · [When Develop server helps](#when-develop-server-helps) · [Your phone without a file server](#your-phone-without-a-file-server)
3. [Finding and organizing photos](#3-finding-and-organizing-photos)
   - [The photos in Choose](#the-photos-in-choose) · [Picked photos](#picked-photos) · [Search](#search) · [Camera details](#camera-details) · [Keywords](#keywords) · [Keywords everywhere](#keywords-everywhere)
     · [The library](#the-library) · [Sharing a library](#sharing-a-library) · [People](#people)
     · [Moving a folder](#moving-a-folder)
4. [Looking at a photo](#4-looking-at-a-photo)
5. [Editing](#5-editing)
   - [Presets](#presets) · [Versions](#versions) · [Auto](#auto) · [Profile and treatment](#profile-and-treatment)
     · [Crop and straighten](#crop-and-straighten) · [White balance](#white-balance)
     · [Tone](#tone) · [Presence](#presence) · [Tone curve](#tone-curve)
     · [Color mixer](#color-mixer) · [Black and white mix](#black-and-white-mix)
     · [Detail](#detail) · [Lens correction](#lens-correction) · [Transform](#transform)
     · [Masks](#masks)
     · [Heal](#heal) · [Remove](#remove)
6. [Undo, reset, copy and paste](#6-undo-reset-copy-and-paste)
7. [Exporting](#7-exporting)
8. [Converting to DNG](#8-converting-to-dng)
9. [Where your edits are kept](#9-where-your-edits-are-kept)
10. [AI assistants](#10-ai-assistants)
11. [Keyboard and mouse](#11-keyboard-and-mouse)
12. [Supported files and cameras](#12-supported-files-and-cameras)
13. [Command line](#13-command-line)
14. [Troubleshooting](#14-troubleshooting)
15. [Privacy](#15-privacy)

---

## 1. Installing and updating

### Windows

Download `develop_x.y.z_x64-setup.exe` from the [Releases](https://github.com/miguelolfindo/develop/releases) page and run it.
It asks who will use Develop:

- **Just me** installs it for your Windows account only (into `%LOCALAPPDATA%\Develop`). No administrator
  rights are needed.
- **Everyone on this computer** installs one copy for all accounts (into `Program Files\Develop`). An administrator has to
  approve it, now and for each update. Every account keeps its own settings, library and people; edits are kept
  beside the photos as always.

Installing a newer version over an older one keeps your settings and edits.

**You have Develop for yourself and want it for everyone?** Up to version 0.6.8 Develop could only be installed for one account.
Download the installer from the [Releases](https://github.com/miguelolfindo/develop/releases) page, run it and choose
**Everyone on this computer** (the update inside Develop keeps things as they are and doesn't ask). Your own copy is
replaced; your settings and edits stay. If other accounts on this computer have a copy of their own, uninstall it there, in
**Settings › Apps**, while signed in to that account; the installer can't reach it. To go back to a copy only for you, uninstall the shared one first.

### macOS

Apple silicon Macs with macOS 13.4 or later. Download `Develop_x.y.z_aarch64.dmg`, open it, and
drag Develop into Applications. Develop is not signed with an Apple developer certificate, so
macOS blocks the first launch: open **System Settings › Privacy & Security**, scroll to
**Security** and click **Open Anyway**, then open Develop again. The README's
[Installing on macOS](../README.md#installing-on-macos) section covers the "damaged" message and
other first-launch problems.

### Updates

When Develop starts it checks GitHub for a newer release (in the background, never blocking
you). If there is one, a dialog shows what is new, with three choices:

- **Download and install**: downloads the installer with a progress bar, then closes Develop
  and installs the update. On a Mac it puts the new version in place first, then closes Develop and
  opens the new one.
- **Later**: asks again next time.
- **Skip this version**: does not offer this version again (a later one will be offered).

An update is only offered once its installer for your system is ready to download.

When Develop is installed for everyone on a Windows computer, Windows asks for an administrator before the update
goes in, and Develop closes in the other accounts that have it open. If nobody approves, the version you have stays.

If an update can't be put in place on a Mac, the dialog says why, and the version you have stays as it
is. When macOS doesn't allow it, turn Develop on in **System Settings > Privacy & Security > App
Management** and try again. Or click **Download it yourself**, open the downloaded file and drag
Develop into Applications.

When the AI models on your computer are already the ones the new version uses, Develop downloads
a small update package (about 50 MB) instead of the full installer (about 240 MB). Otherwise it downloads the full installer, as before.

**Starting up:** while Develop reads your library, a box shows its name, version and a progress
bar saying what it is reading. The full window follows a few seconds later.

### Uninstalling

If Develop's icon is by the clock, first uncheck **Start this when I sign in to the computer** in Settings,
**Phones**, and choose **Quit until Develop is opened again** from the icon.

Windows: **Settings › Apps**, or run `uninstall.exe` in the folder Develop is in (`%LOCALAPPDATA%\Develop`, or `Program Files\Develop`
when it is there for everyone, which needs an administrator). macOS: drag
Develop from Applications to the Trash. Your photos and their `.dvlp` edit files stay where they
are; the settings folder (see [section 9](#9-where-your-edits-are-kept)) can be deleted by hand.

---

## 2. The window

Develop has three rooms. **Choose** is for finding and picking photos, **Edit** is for working on one, and
**Tag** is for saying who and what is in them. Switch with the buttons at the top left, or press **G** for Choose and Edit
and **T** for Tag. Double-click a photo in Choose to open it in Edit. Develop starts in Choose or Edit, whichever
you left (in Choose, when you left it in Tag).

**Choose**

```
┌ Choose | Edit | Tag ── search ────────────────────── work going on ─ settings ┐
├───────────────┬───────────────────────────────────────────────┬───────────────┤
│ Library       │  sort · filter · size · One photo · Details   │ Camera        │
│ Other folders │                 the photos                    │ Keywords      │
│               │  picked: stars · Quick rating… · Looks… · More · Export…      │
└───────────────┴───────────────────────────────────────────────┴───────────────┘
```

- **Left:** your [library](#the-library) and the
  [other folders](#other-folders) of this computer and your network. `[`, or the folder button above
  the photos, hides and shows it.
- **Middle:** the photos of the folder, or of a search (see [The photos in Choose](#the-photos-in-choose)).
- **Right:** the details of the photo: [Camera](#camera-details) and [Keywords](#keywords). `]` or
  **Details** hides and shows them. In a narrow window they stay hidden until you ask for them.
- **Bottom bar:** what you can do with the picked photos (see [Picked photos](#picked-photos)).

**Edit**

```
┌ Choose | Edit | Tag ── name · stars · camera ─── work going on ─ Export… ─ settings ┐
├──────────────────────────────────────────────────────┬──────────────────┬───────────┤
│                                                      │ histogram        │ Adjust    │
│                      the photo                       │                  │ Crop      │
│                                                      │ the open tool    │ Heal …    │
│ Fit · 100% · Before / after · Faces    Undo · Reset  │                  │ Versions  │
├───────────────────── filmstrip ──────────────────────┴──────────────────┴───────────┤
```

- **Top:** the photo's name, its place among the others, its stars (click one to rate), and a line with
  the camera, size and bit depth. Point at the line for more. Press **I** to hide or show it (also in
  Settings, **Show photo info**). **Export…** is at the right.
- **Tools**, at the far right, open one at a time: **Adjust** (all the sliders), **Crop**, **Heal**, **Remove**,
  **Masks**, **Looks** and **Versions**. A dot marks a tool that has changed this photo. **Done**, **Esc** or a
  second click goes back to Adjust.
- **Histogram:** always above the open tool. Click **Vectorscope** in it to see that instead, and
  **Histogram** to go back.
- **Under the photo:** **Fit**, **100%** and **200%**, **Before / after**, **Clipping**, **Faces**, **Undo**, **Redo**,
  **Reset**, and **Filmstrip**, which shows or hides the strip with the other photos.
- `]` hides the panel with the open tool, to give the photo more room; click any tool to bring it back.

**Tag**

```
┌ Choose | Edit | Tag ──────────────────────────────── work going on ─ settings ┐
├───────────────┬───────────────────────────────────────────────────────────────┤
│ People        │  sort · arrange · size        Tiles · List · One at a time    │
│ Unnamed faces │                          the faces                            │
│ Keywords      │  picked: one name for all · Set aside · Show in Choose · Undo │
└───────────────┴───────────────────────────────────────────────────────────────┘
```

- **Left:** the people you have named, the faces without a name, and the keywords, apart from each other.
- **Middle:** the faces, one person's page, or the photos with a keyword. See [People](#people) and
  [Keywords everywhere](#keywords-everywhere).
- **Bottom:** what can be done with those you picked, and **Undo** (Ctrl+Z) for what you did in this room.

**Work going on in the background**, such as finding faces, sharing the library, Quick rating or sending
photos, shows in one place at the top right. Click it to see how far each has got, and to pause finding faces.

**Sizes:** drag the edge of a panel to make it wider or narrower, and the top edge
of the filmstrip to make it taller (its thumbnails grow with it). Develop remembers the sizes and the
room for next time.

Sections collapse and expand by clicking their titles.
Develop remembers which are open for next time. In Adjust, one group is open at a time (**Light**, at first):
opening another closes it.
Double-clicking a slider's name puts it back to its default. The hint line "Double-click label to
reset • Drag canvas to pan" goes away by itself once you have done both a few times.

### A large display, or two

Click **Displays** at the top right (in a narrow window, its icon with two screens) and choose how the rooms show:

- **One room at a time:** Choose, Edit or Tag fills the window. This is how Develop starts.
- **Side by side:** your photos at the left and Edit at the right, in one window. Drag the line between them to
  give either more room.
- **Two windows:** Choose in a window of its own, and Edit in the other.

With both showing, **click a photo in Choose and it opens in Edit**. **Tag** takes the place of Choose, and Edit
stays. The photos beside Edit replace its filmstrip and **One photo**.

**What stars, Export and the other keys are for** depends on where you clicked last. In Choose they are for all the
photos you picked, in Edit only for the photo you're editing.

**Side by side needs a large display.** The window has to fill the display (maximized or full screen), and there
must be room for both: a display 1920 pixels wide is enough at 100% scaling, not at 125%. Larger buttons and text in
Settings need more room too. When it can't be used, the menu says why. If you chose it and then make the window
smaller, one room shows until the window fills the display again.

**Two windows:**

- The first time, the Choose window opens on your other display if you have one. Move either window where you
  like: both come back there the next time.
- **If you unplug a display,** Develop goes on in one window on the display that is left. Plug it in again and both
  windows go back to where they were. To have two windows on the one display meanwhile, click **Two windows** again.
- **Close the Choose window** to go back to one room at a time. Closing the window with Edit closes Develop.
- On Windows, minimizing Edit takes Choose along, and bringing it back brings back both. Choose can be minimized by
  itself.
- The keys for the tools, such as **R** for Crop, also work from Choose: Edit comes forward with the tool open.
  They do nothing in Tag.
- Questions and the Export window open in the window you're using.

### Settings

Click the gear at the right of the top bar, or press **Ctrl+,** (**Cmd+,** on a Mac).

![The Settings window](images/settings.png)

- **Speed: Preview while dragging a slider.** **Automatic** (the default) draws the photo at full
  size while you drag, and switches to a smaller, faster preview only when a change takes too long
  to show on your computer; it measures again for each photo. **Always full size** stays sharp,
  **Always faster** always uses the smaller preview. The photo is drawn sharp again as soon as you
  let go.
- **Display:** the size of buttons and text (on top of your display's own scaling; Ctrl + and
  Ctrl − change it too), **Show photo info**, and **Show tips again** to bring back the hint line.
- **Storage:** how much space the photo thumbnails and Quick rating measurements take, with
  **Clear** for each. They are made again when needed; your photos, edits and stars are not
  touched. **Open raws on the file server's working copy while the raw loads** (on by default; see
  [Opening photos](#opening-photos)).
- **Graphics:** which graphics system draws the photo, and where the AI tools (denoise, faces,
  search, Quick rating) run: **Automatic** times both on your computer and uses the faster one, or
  choose the graphics card or the processor. This one is used from the next time Develop starts.
- **Graphics: Background work uses** sets how many of the processor's threads making thumbnails
  and previews, reading capture dates and reading the library may use. **Automatic** (the
  default) measures, for each folder, how many pictures at once its drive keeps up with: a fast
  disk inside the computer takes many, a network drive fewer, up to twice the computer's threads.
  **A number I choose** sets it yourself, for instance to leave more for other programs. A change
  applies at once. Background work always runs below the window's priority, so editing stays
  smooth, and the work that suits the graphics card (drawing the photo, AI tools set to run on
  it) stays there.
- **Phones:** run Develop server on this computer, and what stays when you close Develop. See
  [Your phone without a file server](#your-phone-without-a-file-server).
- **About:** Develop's version and license, and everyone whose work is in it, with links.

### When Develop server helps

Your photos are at home, on a computer or a file server (NAS). You often aren't. Develop server is a small
program that stays on at home, takes in the photos you send from your other computers, and helps them open the ones
that are there. Nothing goes through someone else's cloud, and nothing already at home is changed or replaced.

**Your laptop fills up halfway through a long trip.** Three weeks away, and by the second one there is no room
for another card. Each evening you select the day's photos in Develop, choose **Send to the server…**, and leave it
running on the hotel's Wi-Fi. They arrive at home already filed, by year and month for example. Then you can make room
on the laptop and keep shooting. Before you delete anything:

- Look on the server's page, or in the folder at home, to see that the photos are there.
- **Only the photos are sent, not your edits.** If you have edited some, keep those photos and their `.dvlp` files on the laptop
  until you are home, or copy the `.dvlp` files yourself.
- Have a second copy of what matters, such as a backup of the drive at home. Once a photo is off the card and the laptop,
  the one at home is the only one.

**Your laptop is lost, stolen or dropped.** The photos you sent are at home. Only the ones since the last time
you sent are gone.

**You want your photos in your own hands.** With an online photo service, your pictures sit on
someone else's computers, and you can't see how well they are protected. Such a service holds the photos of
a great many people, which makes it a tempting target. With Develop server your photos stay on your own drives.
Home systems get attacked too, so look after yours: keep the computer or file server up to date, use good
passwords, and reach it from outside through a VPN or Tailscale, never by opening it to the internet on your router.

**You want to edit last month's photos from a hotel room.** Your library is on a file server, and your laptop opens its
folders over the VPN. A large raw would take a long time to arrive. With the server, it opens on its small copy, under
1 MB, and you can start editing while the full one is still on its way. The edit is saved beside the photo at home, so it is there
on your desktop computer when you get back.

**Several people at home take photos.** Everyone sends theirs from their own computer, and they land in one library, filed by
the same rule. A photo that is there already is skipped.

**Before any trip:**

- Set up a way into your home network: a VPN, or Tailscale, which comes with the server.
- On the server's page, choose where photos should go, under **Uploads**.
- Connect the laptop while you are at home: **Connect…** in the Library panel, with a code from the server's page. With
  Tailscale, also type the address the page shows for it.
- Leave the computer or file server at home on. If it is your desktop computer, check **Keep this computer awake while the server is on**.
- Send one photo with the laptop on your phone's hotspot instead of the home Wi-Fi, while you can still fix it.

**Which one do you need?**

- *A file server that is always on:* run it there. See the [setup notes](../server/docker/SETUP.md).
- *No file server:* your own computer can run it, as described next, and take in photos from your laptop. It has to stay on and awake.
- *One computer, and you only edit there:* you don't need the server. Everything else in this guide works without it.

### Your phone without a file server

Develop on a phone reaches your library through Develop server. The best place for it is a file server
(NAS), which is always on. If you have none, this computer can do it: in Settings, **Phones**, check
**Run Develop server on this computer**. It is off until you do.

- Your phones then see the folders in your [library](#the-library), while this computer is on and awake.
  Press **Pair a phone** to make the code you type on the phone. **Server page** opens everything else
  you can choose, such as which folders phones may see and where photos sent from a phone go. That page
  opens only on this computer.
- The first time, Windows or your Mac may ask whether it may use your network. Allow it, on Windows for
  private networks: phones can't connect otherwise.
- If there is a Develop server on your network already, Develop says so first and you choose. Two servers
  each keep their own copies and their own paired phones, so you rarely need both.
- **Keep this computer awake while the server is on** stops it from going to sleep by itself. It is off, as
  it uses more power. Closing a laptop's lid still puts it to sleep.
- The small copies phones edit are kept in the `server` folder of the
  [settings folder](#9-where-your-edits-are-kept). The server's page shows how much space they take and
  lets you change the limit.
- Away from home, any VPN into your home network works. If you have none, the easiest free way is
  Tailscale: install it on this computer and on the phone, with the same account. The server's page shows
  the address to type.

**When Develop is closed.** While the server is on, Develop's icon stays in the taskbar by the clock, or in
the menu bar on a Mac. Click it to open Develop, open the server's page, turn the server off or quit
everything. (On Windows the icon may be behind the small arrow by the clock.) Under Settings, **Phones**, you choose what
closing the window does:

- **Closes it, and keeps only what your phones need** (the default) frees the memory and the graphics card
  for other programs. Phones can still ask for a Quick rating.
- **Hides it, and keeps all of Develop open** brings it back at once, but it goes on using as much memory
  as before.

**Keep helping my file server** is for those who do have a Develop server on a file server: with it on, this
computer goes on making phone copies and doing the Quick ratings phones ask for after you close Develop.
**Start this when I sign in to the computer** starts only the icon and what your phones need, not
Develop's window. Both are off until you turn them on.

---

## 3. Finding and organizing photos

### Opening photos

- In **Choose**, click a folder to show its photos, then double-click a photo to open it in **Edit**.
- **Ctrl+O** (Cmd+O on a Mac) opens a file with the system's file dialog.
- Drag a photo file onto the window. Both go to Edit.
- When Develop starts it comes back to the folder and photo you had open last time.

**Opening at once from Develop server.** When the photo's folder is on a file server that runs
Develop server, and this computer has joined it (it does so by itself when Develop finds the
server), a camera raw opens right away on the small working copy the server keeps for the
phones, with its edit, while the raw is read. The photo's details say *Opened on its working copy*.
When the raw has been read it takes the copy's place without a flicker; anything you changed in the
meantime stays. Until then the picture is the copy's size, so it looks softer zoomed in, and an
export you ask for starts once the raw is in (exports are always made from the raw). Sharpening, noise
reduction, Texture, Clarity and Dehaze look about as strong on the copy as they will on the raw. A photo with
no working copy yet simply opens from the raw as before. Turn this off in
[Settings](#settings) > Storage.

**Thumbnails from Develop server.** In such a folder the filmstrip and Choose first show small, soft
thumbnails from the server, many at a time, instead of an empty card. This computer's own sharper
thumbnail takes the place of each one as soon as it is ready. This needs Develop server 0.6.3 or
later; with an older one the cards fill in as before.

**Searching with Develop server.** The server keeps its own list of what each photo can be found by:
names, keywords, stars, dates, camera and lens. Your computer asks it every 20 seconds what changed,
so photos and edits that came from a phone or another computer are found soon after. It also tells
the server where you changed something, and the date, camera and lens of photos it has read already.
Searches always use the list on your computer, so they work just as well when the server is off; it
catches up when the server is back. This needs Develop server 0.6.6 or later.

**Away from home.** With a VPN into your home network, such as the one in your router, Develop reaches the
server at the same address as at home. If you have none, the easiest free way is Tailscale, which comes
with the server and is off until you turn it on, on the server's page. The server's
[setup notes](../server/docker/SETUP.md#remote-access) have the steps.

**Helping Develop server.** Computers that have joined the server help it make
the small copies phones use. The server's own page, at its address in a browser at home, shows them;
**Pause** there stops one computer from helping. They also make small pictures of HEIC photos when the
server can't open those itself, as on most file servers: leave Develop open on a computer for a while after
new ones arrive, and phones get their thumbnails from the server. Until then a phone can make its own, which
takes longer and downloads each photo. From 0.6.8 on, a computer finishes each copy itself and works on two
photos at once when it has enough power, which is much faster; both Develop and the server need 0.6.8 for that. What else the page does is in the server's
[setup notes](../server/docker/SETUP.md).

### Sending photos to the server

Photos that are only on this computer can be copied to Develop server, into the place chosen on the
server's page under **Uploads** (until one is chosen there, uploads are off). It can be one folder for
uploads, or your library itself.

- Select the photos, right-click one and choose **Send to the server…** Develop shows where the first
  one will go. Your photos here stay as they are, and nothing on the server is replaced: a photo that is
  already there is skipped, and a different one with the same name gets a number. Photos in a folder that
  is on the server already are left out.
- **Filing…**, under **Uploads to the server** in the Library panel, sets the folders they go in:
  `{year}`, `{month}`, `{day}`, `{name}` (a name you give each batch) and your own words, with `/`
  between folders. **Everyone** changes it for all phones and computers; **Only this computer** gives this one
  a rule of its own. Photos with no date are not sent, or go into a folder you choose.
- The Library panel shows how the sending goes. If it says *not connected*, click **Connect…** and type
  the code from the server's page.

How to set it up on a file server is in the server's [setup notes](../server/docker/SETUP.md#uploads).

### Other folders

At the end of the list at the left of Choose, **OTHER FOLDERS** has your drives, your home folder (and **Volumes** on a Mac) and **Network**. Click the arrow
next to a folder to open it, click its name to show its photos. **Read again** (the circular
arrow) reads the drives, network and folders again.

Right-click a folder and choose **Add to Library** to have it searched with the others and its
faces recognized (see [The library](#the-library)); a folder already in the library offers
**Remove from Library**. **Move to…** moves the folder somewhere else safely (see
[Moving a folder](#moving-a-folder)).

Big folders on a network drive open at once: the photos show first in the order of their file
times, and settle into capture-date order a moment later, as the dates are read in the
background. Develop remembers the dates, so the folder opens in order next time.

**Network** lists the computers and NAS boxes on your network and the folders they share. To
add one that is not listed, type its address in the box at the top of Network (`\\computer\share`
on Windows, `smb://computer/share` on a Mac) and confirm. Windows asks for a user name and
password if the computer needs them; on a Mac, use **Connect…**, which signs in through Finder
and your Keychain. Right-click an added computer and choose **Remove from Network** to remove it.
Computers you added, and those found last time, show at once; on Windows the others are added as
they are found ("Still looking for others…").

### Filmstrip

Each card shows the photo, its file type (amber for camera raw files, teal for DNG and pictures),
its star rating, a sliders mark when it has been edited, and a stacked-frames mark with a number
when it has saved versions. The stars and marks show as soon as the folder's edits
are read, before the picture: a card still waiting for its picture shows a soft, slow pulse, and
one whose picture can't be made says *no preview*.

With [Develop server](#your-phone-without-a-file-server), small icons beside the file type say where the photo is: a **screen** for this
computer, two **stacked boxes** for the server, both when it is in both places. A **phone** means that its
latest edit was made on a phone. Point at the card to read it in words.

- **Click** a card to open that photo. **Ctrl-click** (Cmd-click) adds or removes photos from the
  selection; **Shift-click** selects everything from the open photo to the one clicked.
- **Select all** (or **Ctrl+A**, Cmd+A on a Mac) selects every photo shown, also in Choose. When you
  then filter, search or change stars, the photos that no longer show are no longer selected.
- **Left and right arrow keys** move to the previous or next photo.
- Photos added to the folder, removed or renamed outside Develop (in File Explorer or Finder, or by
  another program) show up or go away by themselves, a moment after the files stop changing.
- The mouse wheel scrolls the strip sideways.
- Drag the top edge of the filmstrip to make it taller or shorter; the thumbnails follow.

**Versions in the filmstrip.** A photo with saved [versions](#versions) is shown together with
them in one tinted frame: the photo's own card first, then a smaller card per version, marked
**V1**, **V2**… with the version's name underneath. Each version card shows a thumbnail of that
version (drawn once the photo has been opened; until then the photo's own thumbnail, dimmed).
Click a version card to open the photo at that version, and click the photo's own card to go back to
its main edit. Right-click a version card for what the main edit's menu offers, for that version:
**Open this version**, **Export this version…** (exports the photo with that version's settings; the
file name includes the version's name), **Copy settings** and **Paste settings** (pasting keeps the
version's own crop and rotation), **Show in File Explorer** (**Show in Finder** on a Mac) and
**Delete this version**.

### The photos in Choose

The rows run from edge to edge: the slider above the photos sets about how big
the thumbnails are, and each row stretches them a little to fill the width (a last row that is not
full keeps the same size). In a narrow window the slider makes way for the other buttons.

- **Click** a photo to pick it: its details show at the right. **Double-click** it to open it in Edit.
- **Check mark:** point at a photo and click the box in its corner to pick it together with others.
  **Ctrl-click** (Cmd-click), **Shift-click** and **Select all** (Ctrl+A, Cmd+A) work too.
- **Sort** by Capture Date, File Name or File Type, ascending or descending (the arrow button).
- **Filter** to show only rated photos, a minimum number of stars, or five stars only.
- **Refresh** (the circular arrow) reads the folder again.
- **One photo** (or **Space**) shows the open photo large, with the others in a strip under it; the arrow
  keys go through them, and **1** to **5** rate them. **One photo** or **Space** again goes back.
- The line above the photos shows the folder, which photo of how many is open, and how many are picked.

A photo's saved versions show as the number in its corner; their own cards appear in the filmstrip.

### Picked photos

The bar under the photos in Choose works on all the picked ones at once:

- **Stars:** click one to rate; click the same one again to take the rating off.
- **Quick rating…** (see [Quick rating](#quick-rating))
- **Looks…:** an [Auto](#auto) look worked out for each photo, or one of your [presets](#presets), or
  **Paste settings**, the same for all.
- **Send to the server…**, with Develop server.
- **More:** copy and paste settings, convert to DNG, remove Quick rating stars, show the file, delete. In a
  narrow window it also holds what has no room in the bar.
- **Export…**
- **×** beside the number goes back to only the open photo.

### Search

Type in the box at the top of Choose. Every word must appear in a photo's keywords (its own or
[automatic](#automatic-keywords) ones), the names of the people in it, or its file name. Accents need not be typed: *jose* also finds José.

- **This folder** searches the photos of the open folder.
- Click it to switch to **Library**: every [library](#the-library) folder at once. Photos whose
  words match come first; after them come photos whose **content** fits what you typed, so you can
  describe what you are looking for: "people eating noodles", "surfboard on the sand", "red car at
  night". The header says how many matched each way, for example *Library: "dinner" (4 by keyword,
  20 by content)*.
- **×** clears the search.
- **Suggestions:** as you type, the names of people and the keywords in your library that fit
  come up under the box (or above it, when the box is low on the screen), people first, each with
  how many photos have it. Use the arrow keys and **Enter** (or **Tab**), or click one, to pick it;
  **Esc** closes the list. A picked name goes into the box in quotes, for example
  `"Talia Cruz"`, and finds only that exact name: typed as plain words, *talia cruz* also
  finds every other Talia and every other Cruz.

The search runs in the background: on a big library it can take a few seconds, and the window
continues meanwhile. Searching by content works in English, on library photos Develop has
already read.

### Camera details

At the right of Choose, under the photo's name, **CAMERA** shows how the photo was taken,
as the camera recorded it: when it was taken, the camera, lens, focal length, shutter speed,
aperture and ISO, exposure compensation, the size in pixels (for the open photo), the file size,
and the artist, copyright and location when the camera recorded them. **Copy location** copies
the coordinates, to paste into a map. Hover a long value to see it whole.

It shows the open photo, or the photo picked on a person's page; with
several picked, pick one to see its details. JPEGs show what their EXIF holds, which may not
include shutter speed and ISO.

### Keywords

Keywords are words to find photos by. They are at the right of Choose, under **KEYWORDS**, for
the open photo (or the picked photos; the name at the top of the panel says which).

- Type a word and press **Enter** to add it; separate several with commas.
- Click **×** on a keyword to remove it.
- With several photos selected, words you add go onto all of them, and each keyword shows how
  many have it, for example *dinner (2 of 3)*.
- **Suggested (click to add):** Develop looks at the photo and offers words for what is in it
  (dog, beach, restaurant, car, flower…). Click one to add it; nothing is added unless you click.
  The suggestions come from a built-in list of about 80 common photo subjects; to use your own
  words, put them in `keyword-vocabulary.txt` in the [settings folder](#9-where-your-edits-are-kept),
  one per line.
- **People:** the named people in the photo. Click a name to open [their page](#a-persons-page). **×** takes someone
  off the photo (a wrong match).

Keywords are kept in the photo's `.dvlp` file, so they travel with it. The file also remembers when each
was added or taken off, so one you take off isn't brought back by a phone that still had it. If the same
keyword is added in one place and taken off in another, the newest change counts. For this, Develop,
Develop server and the phone app must all be up to date.

#### Keywords everywhere

In the **Tag** room, under **Keywords** at the left, are all the words in your library with how many photos have them:

- **Your words** fill the window in columns, those on the most photos first; click **Most** for A to Z. Type in the
  search bar above them, and only the words with those letters are left; **×** brings the others back. Click a
  word to see its photos below; drag the line between them to make room for either, and **‹ All words** (or Esc) goes back.
  **Rename…** changes the word on every photo that has it; if you already use the new word, the two become one.
  **Ctrl-click** several and **Join into one word…** to make them one. **Remove everywhere…** takes a word off all photos.
- **Found automatically:** the [automatic keywords](#automatic-keywords). **Make it mine** puts the word on those
  photos as your own keyword. **Take off everywhere…** takes a wrong one off all of them for good; this can't be undone.
- **Photos without any:** photos you gave no keyword to.

Click a photo to pick it (Ctrl or Shift for several) and change its keywords under Details at the right. Double-click
one to open it in Edit.

A change to many photos goes on in the background, and the bar at the bottom says how it went. When a folder can't be
reached, such as a drive that is off, the photos in it keep the old word, and **Try again** does the rest once the
folder is back. **Undo** puts the words back, except on photos whose keywords were changed since.

#### Automatic keywords

With Develop server you can have keywords found for your whole library: words for what is in each photo,
such as *beach*, *dog* or *birthday*, so a search finds photos nobody gave keywords to. They are off until
you turn them on. The server's page asks the first time you open it, and you can change your answer there
under **Setup > Automatic keywords**. Update both Develop and Develop server to use them.

They are kept apart from your own keywords, on the server, and your photos and their `.dvlp` files aren't
changed. In **KEYWORDS** they are listed under **Automatic**:

- **Click a word** to make it the photo's own keyword.
- **Click ×** beside it if it is wrong. It is taken off that photo and doesn't come back by itself, though it
  may still be offered under **Suggested**. Taking an own keyword off a photo keeps it from coming back as
  an automatic one too.
- With several photos selected, both work on all of them that have the word.

**How sure the words are.** Each word is either *very likely* or *likely*; hover it to see which. A likely
one also has a **?** after it. At first you get only the very likely ones. In a test on 180 varied photos
more than nine in ten of those were right, and about half of the photos got one. With **More words** on the
server's page you get the likely ones too: about eight in ten of all words were right, and about three in
four photos got some. How well it does depends on your photos.

**Your own words.** Under **Words to look for** on the server's page you can put your own list in place of
the built-in one, a word or short phrase a line, in English. All photos are then looked at again.

**Which machine does the work.** Your computers do it while Develop is open on them, with what they learned
about your photos for searching by description, so it takes them little extra time. When none has done any
for ten minutes, the server looks at the photos itself, one at a time and only while it isn't busy, or not at
all if you told it to leave the work to your computers. Everything happens on your own machines.

### The library

The library is the set of folders you want searched together and whose faces Develop recognizes.
It is under **LIBRARY**, at the top left of Choose.

- **+ Add** picks a folder (its subfolders are included). Or right-click a folder under **OTHER FOLDERS** and
  choose **Add to Library**. Clicking a folder there only shows it; it doesn't add it.
- With a folder per year inside `Photos`, add `Photos` itself to have every year in the library,
  new ones too. It takes the place of any of its folders you had added one by one; their people
  and names stay.
- Hidden folders, recycle bins and a file server's own folders (`#recycle`, `@eaDir`) are left out.
- Click a library folder to show its photos; one with only folders in it shows those, to click on. Right-click
  its name to **Remove from Library**.
- The circular arrow reads the library again.

Develop reads each library photo once, in the background: it finds the faces and looks at what is
in the photo, from the photo's embedded preview (about two photos a second). The previews and
details of the next photos are read ahead on the processor's spare threads, only as fast as finding
faces uses them, so a first reading of a big library goes quicker (see **Background work uses** in
[Settings](#settings)). While it does,
**Finding faces and reading content** shows a progress bar and the time left under Library, and the
top bar shows "Finding faces 37 of 410" whatever tab is open. It checks the library again when it
starts and every ten minutes, and only new or changed photos are read again. A photo moved to
another folder keeps its faces and names. A folder Develop cannot reach (a network drive that is
asleep, a disk that is unplugged) keeps its photos in the library; photos that are gone are kept
for 30 days in case they come back. A photo Develop can't make a picture of (some very old raw
files, for example) is looked at once and then left alone, rather than tried again on every
check. A TIFF that could not be read is tried once more each time Develop starts.

**A library on a network drive** (a NAS or another computer's shared folder) works, but every
photo is read over the network. Over a wired connection that is fine; **over Wi-Fi a large
library is not recommended**: it works, but reading it, finding faces and opening photos are
much slower. Use a cable when you can, at least for the first reading of a big library.

**Pause** (next to the progress, and in the top bar) stops finding faces for now: what is done is
kept, and it stays paused, also after closing Develop, until you click **Resume**. On a big
library finding faces can take many hours, so pause it when you want the computer for something
else. It also pauses by itself while a folder is being moved.

**Closing while it reads:** Develop asks first. **Keep running** continues; **Quit now** keeps
everything read so far (it is also saved every 20 seconds as it goes), and the rest is read the
next time Develop opens.

### Sharing a library

One library can be used on several computers, for example a PC and a Mac sharing photos on a
file server. One computer shares it; the others add the same folder to their library.

**Share it.** If your library is several folders inside one (a `Photos` folder with a folder per
year), share them together: right-click any of them under **LIBRARY**, choose **Share this
library…**, then **Share all N**. (**Only 2019** shares just that one.) Or right-click `Photos`
under **OTHER FOLDERS** and choose **Share its library folders…**. Sharing a big library can take a while.
It happens in the background: you can keep editing photos, and the top bar shows **Sharing library**
with how far it has got (click **Details** for more). The people, keywords and camera details come back when it is done, and
sharing slows down while you drag a slider, load or export. If you close Develop, sharing continues
the next time you open it, from where it got to.

**Add it on the other computer.** Connect to the share first (on a Mac, in Finder: **Go > Connect
to Server**, `smb://computer/share`), then add `Photos` with **+ Add**. Every shared folder in it
comes along, each as a library folder of its own, with its people, names, keywords and search,
without reading the photos again. Adding just one of the folders works too. Folders in `Photos`
that are not in the first computer's library are not added.

- **Folders added later** are shared too: add `2027` from `Photos` to the library on one computer,
  and it appears on the others within a few minutes.
- If the other computer had added `Photos` before it was shared, it changes over to the shared
  folders by itself within a few minutes. Anything it was reading stops.
- **Remove from Library** takes a folder out on this computer only, and it stays out until you add
  `Photos` again.
- Develop keeps each shared folder's face and search data in a hidden `.develop` folder inside it.
  Your photos and their `.dvlp` files don't change. The computers need to be allowed to change
  files there, not only read them.
- Before sharing, Develop makes a backup of its library data: `library-before-sharing-<date>` in
  the [settings folder](#9-where-your-edits-are-kept).
- Changes made on one computer show on the other within seconds. New photos are read by one
  computer only, whichever gets there first.
- When both computers change things at once, both changes are kept. If two computers rename the
  same person at about the same time, the later name wins; a name given on another computer shows
  which computer gave it, for example "named on MacBook-Air".
- Each computer also keeps its own copy of the names, for when the folder can't be reached.
- **Stop sharing…** offers **Stop on this computer** (the others continue; come back later with
  **Use the shared library again**) or **Stop for everyone** (each `.develop` folder is renamed
  `.develop-stopped-<date>` and kept as a backup). Folders shared together stop together. Either
  way, this computer keeps a full copy and continues as a library of its own.

Every computer sharing a library needs the same version of Develop. Versions 0.5.0 to 0.5.4 can
lose faces when two computers change the same folder at once, and don't bring in all the folders
of `Photos`: update them all first.

### Moving a folder

Right-click a folder under **OTHER FOLDERS** and choose **Move to…**, then pick where it should go. A
summary shows the photos and files, their size, the free space there, and any files with the
same names already at the destination. Click **Move** to go ahead.

- On the same drive or network share, files are renamed, which is instant.
- To another drive, every file is copied, read back and checked before anything is removed. The
  originals are removed only once all of them are safely copied. If the move stops part-way,
  nothing is lost: run it again and it continues, skipping what is already there.
- The progress shows "Checking what is already there" first, then the copying. **Cancel** stops
  it at any time.
- **Keep both:** if files with the same names but different photos are already there, check it to
  give the moved files a number (`DSC01234-2.ARW`), with their `.dvlp`, JPEG and `.xmp`. Nothing
  at the destination is ever replaced.
- Edits are saved first. The library follows the folder: faces, names and search stay as they
  are, and if the folder moves out of the library its new place is added.

### People

Faces found in library photos are grouped into people, for you to name in the **Tag** room (press **T**). The
people you have named and the faces without a name are kept apart, at the left:

- **People, Everyone named:** only the people you have named. **Find a person** filters by name. Click
  someone to open [their page](#a-persons-page).
- **People, To check:** faces that may be someone else's, in the sets of all the people you have named. Click it and
  Develop goes through everyone, those in the most photos first; **Stop** keeps what was found so far. Click
  someone to go through the doubtful ones on their page.
- **Unnamed faces, To go through:** the faces without a name yet, the same person's together. Faces in a
  single photo only are left out. When you name a group, it goes to People.
- **Unnamed faces, Set aside:** strangers and others you don't want to name (see below).

**Seeing them your way**

- **Tiles** shows faces side by side; the slider makes them larger or smaller. **List** shows them one under
  the other, with several faces of each, how many photos and days, when they were first and last seen, and whom they
  are often seen with; click a heading to sort by it. In a narrow window some of these are left out. For unnamed faces
  there is also **One at a time**: one group, large, with several of its faces.
- Point at a face to see it larger, with more of the same person.
- **Sort** by most days, most photos, seen most recently or longest ago, most years between first and last, most like
  someone you named, or largest in the picture. **Most days** brings up family and friends rather than strangers from
  one event. People can also be sorted by fewest photos and by name.
- **Arrange by** puts unnamed faces under headings: by the **folder** their photos are in, the **year** they were last
  seen, or the named people they are **often seen with**. **Look-alikes** puts groups together that may be the same
  person: click a face that doesn't belong to take it out, then type one name for the rest. **Not the same** puts a
  set away. These are suggestions and can be wrong.
- **Show only** leaves out the rest: seen on so many days, in so many photos, in some years, in a folder, with
  someone, or filling so much of the picture. The numbers are yours to choose; **×** takes one off. It says how many
  are left out.
- Develop remembers the view, the size, the sorting and the numbers.

Days and years go by the date a photo was taken. A photo without a date counts as a photo, not as a day.

**Giving names**

- Type a name under a face and press **Enter**; the next one is ready to type. Names you already use that fit
  come up underneath: **Tab** or click to use one. A name somebody has already puts the photos with that person.
  (With small tiles there is no room for the box: make them larger, or pick the face and use the bar below.)
- **Several at once:** click the check mark on each (or **Ctrl-click**, **Shift-click** for a run, **Ctrl+A** for
  all), then type one name in the bar at the bottom.
- **Looks like**, in List and One at a time, asks about someone you have named who looks alike. **Yes** puts the
  photos with them; **No** means it isn't suggested for this group again.
- In **One at a time**, **Skip** (or the down arrow) goes on without a name, and **Back** (or the up arrow) goes back.
- Those you name stay where they are, marked in teal, so nothing moves while you work. **Put away the N named** clears them.
- Double-click a face to see all the photos before you decide.
- **Undo** at the bottom right (or **Ctrl+Z**) takes back the last thing you did in Tag, and then the one before.

**Setting strangers aside**

- Pick groups and click **Set aside**, and they wait under **Set aside**, out of the way. Nothing is deleted. **Bring
  back** puts them back.
- Arranged by folder, **Set aside everyone seen only here…** does it for everyone who is in no other folder: the
  guests of one event, for example. Develop asks first.
- Someone who keeps turning up in new photos comes back by themselves, once most of their faces are new.

**Also**

- **Show in Choose**, or a right-click and **Show their photos in Choose**, shows the photos in Choose, to rate,
  edit or export them.
- **Undo**, at the left after using [Find more](#a-persons-page), puts the faces last added back where they were.
- A name whose last photo you take out goes away by itself. If a name with 0 photos is left from
  an earlier version, right-click it and choose **Remove (name)**.

Develop puts a new photo with someone you named only when the face is clearly theirs; other faces
go in unnamed groups of faces that closely resemble each other. Faces are looked for in the photos
of your library's folders. Outside them, only a photo you show **Faces** on is looked at.

#### A person's page

Opening someone fills the middle of Tag with that person:

- A large close-up of their face, and **Name**: type their name and press **Enter**. Names you
  already use that fit what you typed come up underneath: **Tab** or click to use one. Naming two
  groups the same joins them into one person.
- **Could this be one of them?** lists named people who look alike; click a name to put these
  photos with theirs.
- Every photo they are in, with the face outlined in amber. Hover the **magnifying glass** in a
  photo's corner for a close-up of the face in it, useful when a face is small.
- **Cards: Photo / Face:** show each card as the whole photo, or as the face up close (easier to
  tell who it is).
- **Show:** **All** the photos, **Least alike first**, **Least like** the person (only the faces
  well below the rest in likeness), or **To check** (named people only; see below). The last
  three bring wrong faces to the top: other people, things that aren't faces, tiny faces, or the
  person as a small child. Nothing is taken out unless you take it out.
- **To check (N):** Develop compares each of the person's faces with their photos from other
  days and with everyone else you have named, and lists the doubtful ones, most doubtful first:
  faces that look about as much like someone else (a brother or sister, a cousin), or not much
  like this person at all. Each card says who else it looks like ("Anna Reed?"), or "unlike".
  Take the wrong ones out, then click **✓ The rest are Talia** to say the faces left are right
  (with some picked, **✓ These N are Talia** confirms just those). Confirmed faces don't come up
  to check again. The check runs in the background when the page opens ("Checking faces…").
- **×** in a photo's corner (on hover) takes it out of the set. Develop remembers that the face is
  not this person: Possible matches leaves it out, and Find more shows it only when you ask.
- **Picking several:** click a photo to pick it, **Ctrl-click** (Cmd-click) to add or remove one,
  **Shift-click** to pick a run, **Select all** (or **Ctrl+A**) to pick every photo shown. With
  several picked, **Take N out of this set** (or the Delete key) removes them. While photos are
  picked, the Keywords section works on them (with many picked, it first reads their keywords in
  the background: "Reading the keywords of N folders…").
- **Find more of Talia** (named people only) looks through the faces not named yet for clear
  matches to this person, in the background (on a library of 190,000 photos, about 15 seconds).
  Pick some photos first, and it reads **Find more like the N picked**: it looks for faces like
  those only, handy for one age of a child. What it finds is shown, least sure first, each with
  how alike it is; nothing is added yet. Click **×** on a face that isn't them, or pick several
  and click **Not Talia: drop N** (or Delete): dropped faces are remembered as not them and
  don't come up as new ones again. **Add N to Talia** adds the rest; **Cancel** adds nothing.
  - **Show N taken out before** appears when faces you once took out look like this person after
    all. Open it to check them and add the right ones.
  - If some of the person's photos are in a folder that isn't in your library, it says so: add
    that folder under **LIBRARY** to search the rest of it.
  **Undo**, at the left, takes back the last faces added.
- **Moving photos to someone else:** drag a photo (or the picked photos) to the left: the
  list there turns into the people you have named, those who look alike first, and goes back when you let go. A small
  copy follows the pointer and says where it will go ("Move to Talia"); the person under the pointer is outlined in teal.
- **Possible matches:** below a thin line, faces that look somewhat like this person but were not
  sure enough to join them, most alike first, outlined in teal. Click the **check mark** on the right
  ones, or pick several and drag them up above the line (or use **Add N possible matches**).
  Some may be people who only look alike: you decide.
- Double-click a photo to open it in Edit; the filmstrip then shows this person's photos, and
  **‹ Talia's photos** at the top takes you back to their page, where you were.
- **Show in Choose** shows this person's photos in Choose.
- **‹ People** or **‹ Unnamed faces** (or Esc) goes back to where you came from.
- Close-ups come from the picture stored inside each photo. Very old raw files (Canon CRW and
  CR2 from the 2000s) only hold a tiny one, so their faces look blurry.

People's names are written into their photos' `.dvlp` files (like keywords), so a search finds
them and they travel with the photos. The face fingerprints that recognize people stay in
Develop's settings folder and are never written into your photos or sent anywhere.

### Ratings

Press **1** to **5** to give the selected photos (or the open photo) that many stars, **0** to
remove the rating, or use **Rating** in the right-click menu. Ratings are kept in each photo's
`.dvlp` file.

### Quick rating

Quick rating adds a star to photos that pass checks you choose, on top of the stars they already
have. Pick photos in Choose and click **Quick rating…** in the bar under them, or right-click
a folder under **OTHER FOLDERS** and choose **Quick rating for its photos…**. Choose the checks:

- **Focus**: sharp on the eyes when there is a face, otherwise sharp somewhere in the frame. Bigger
  pictures and higher ISO are allowed a little more softness.
- **Exposure**: not too bright or too dark to bring back. Silhouettes against a bright sky pass.
- **Best of the burst**: of near-identical shots taken within a few seconds, only the sharpest.
- **Nobody cut off**: no face cut by the edge of the frame.
- **Eyes open**: nobody caught mid-blink or with eyes shut. On a face turned to one side, the
  eye facing the camera decides. Strict also holds back big laughs that squeeze the eyes almost
  shut. Faces too small to judge don't count.

![The Quick rating window, with Focus and Exposure checked](images/quick-rating.png)

Choose **How strict**: Relaxed, Normal or Strict. Develop looks at the photos in the background and
shows how many stars it would add before anything changes. To keep working meanwhile, click **Keep
working** (or anywhere outside the window): it moves to the top bar as "Quick rating 8 of 30", and
says when it is done; click it to bring the window back. Click **Add the stars** to add them.

![Quick rating in the top bar, finished](images/quick-rating-top-bar.png)

- A photo gets one star for each of the chosen checks it passes: sharp and well exposed is +2. It never
  goes above 5 stars. The window shows how many photos get +1, +2 and so on before anything changes.
- A check with nothing to judge counts as passed: a photo with nobody in it passes **Eyes open**
  and **Nobody cut off**, and a photo with no near-identical shots taken seconds before or after
  counts as the best of its burst. Choose only the checks that matter for those photos.
- Each check counts once per photo: running Focus again on the same photos adds nothing. Choosing a
  new check later can add one more star.
- Stars from Quick rating show in teal on the cards. Right after adding them, **Undo** takes them
  back. Later, **Remove Quick rating stars** in the right-click menu takes off only those stars.
- Changing a photo's rating yourself makes all its stars your own.

**A quick start on a new folder:** **Select all**, add a **Quick rating**, **Filter** to the higher
ratings, **Select all** again and click an [Auto](#auto) look. Then finish the best ones by hand.

With Develop server, the phone can ask for a Quick rating too: a computer running Develop that has
joined the server does the work and the stars show on the phone. Develop must be open there, or stay
[when it is closed](#your-phone-without-a-file-server).

### Right-click menu

Right-click a photo in Choose or in the filmstrip, or the photo in Edit:

- **Edit** (in Choose): opens it in Edit
- **Copy settings** and **Paste settings** (to N photos)
- **Export…** (or **Export N photos…** when several are picked)
- **Rating**
- **More:** **Quick rating…**, **Send to the server…** (see [Sending photos to the server](#sending-photos-to-the-server)),
  **Convert to DNG…**, **Convert to DNG, embedding the original…** and, when Quick rating added stars,
  **Remove Quick rating stars**
- **Show in File Explorer** (Windows) or **Show in Finder** (Mac): opens the photo's folder with
  the photo selected. Also on a person's page.
- **Delete…** (or **Delete N photos…**, or the **Delete** key): after asking, moves the photos to
  the Recycle Bin (Windows) or the Trash (Mac), never away for good. Each photo's edits go with it,
  and so does an .xmp file beside it that belongs to it alone (one shared with a JPEG of the same
  name stays). Put them back from the Recycle Bin or Trash to undo. If the open photo is deleted,
  the next one opens. On a folder of another computer that has no Recycle Bin, Windows asks first,
  since there the files would be gone for good.

When several photos are selected and you right-click one of them, the menu applies to all of them.

---

## 4. Looking at a photo

- **Zoom:** scroll the mouse wheel (or pinch on a trackpad) to zoom around the pointer.
  Double-click to switch between fit and 100%. **Fit**, **100%** and **200%** are
  under the photo, with how large it shows now.
- **Pan:** drag the photo.
- **Rotate:** the two rotate buttons in [Crop](#crop-and-straighten) turn the photo a quarter turn left or
  right. Photos open upright as the camera recorded them.
- **Before / after** (**A/B** in a narrow window): shows the photo before your edit on the left and after on the right, with a
  divider you drag. In [Versions](#versions), **A/B** shows a saved version as the
  "before" instead.
- **Clipping:** marks blown highlights in red (every channel at maximum) or amber (some
  channels), and crushed blacks in blue.
- **Faces** (or **F**): outlines the faces found in the photo, with each person's name under
  their face ("Who is this?" for someone not named yet). Click a face (or its name) to name it:
  type the name and press **Enter**. Names you already use come up as you type; click one, or
  press **Tab** for the first. **Esc** closes the box.
  - Only the face you click is named. If it is grouped with others, **See the N others like it**
    opens the group, where you can check the faces and name them all together.
  - A face that already has a name is being corrected: only that face moves to the new name.
    **Not (name)** takes the name off it; it is never put back with that person.
  - A photo that is not in your library is looked at for faces when you first show them (it
    takes a moment).
- **Histogram:** red, green and blue, white where all three overlap.
- **Vectorscope** (click its name in the histogram): colors by hue (angle) and strength (distance from the center); the amber line
  is skin tone.

---

## 5. Editing

Every edit is non-destructive: the original file is never changed. Edits are saved
automatically, a moment after you stop moving a slider, in a small `.dvlp` file beside the photo
(see [section 9](#9-where-your-edits-are-kept)).

The tools are at the right of Edit; **Adjust** holds the sliders, in the order most photos are worked on.
Slider scales:
Exposure in stops (-5 to +5), most other sliders -100 to +100 with 0 meaning no
change.

### Presets

Save the current look and reuse it on other photos. Presets are under **Looks** (or press **L**).

- **Save:** type a name and click **Save**. Check **Include white balance** if the preset should
  set temperature and tint too (useful for photos shot in the same light). Saving under an
  existing name replaces that preset.
- **Apply:** click a preset's name. It applies to the open photo, or to every picked photo. In Choose,
  presets are in the **Looks…** menu under the photos.
- **Delete:** the **×** next to a preset.

A preset carries the profile, tone, presence, tone curve, color mixer or black and white mix,
and detail settings. Crop, rotation, lens correction, perspective (Transform), masks, retouching
and AI denoise stay as they are on each photo. Presets with white balance are marked **WB** in the list.

### Versions

Keep several versions of one photo's edit and switch between them: open **Versions** (or press **V**).
While a version is being edited, a line above every tool says which one.

- **Save:** type a name (or leave it empty for "Version 1", "Version 2"…) and click **+ New**. A
  version keeps the whole edit, including crop, masks and retouching.
- **Switch:** click a version's name. **Undo** takes you back to the edit you had.
- **A/B:** shows that version as the "before", against your current edit.
- **Update:** replaces the version with the current edit.
- **×:** deletes the version.

Each version has its own AI Denoise setting. When a version's differs from what you see, the photo opens again,
which takes a moment.

Versions are kept in the photo's `.dvlp` file, so they travel with it, and appear in the
[filmstrip](#filmstrip), where right-clicking a version's card exports it or copies and pastes its
settings. When the same photo was given stars in two places, the last change counts. A version edited
on a phone through Develop server and the same version changed on the computer are merged: for each version, the newer change wins. Stars taken off on a phone come off on the
computer too, and a photo you edited here after that opens on the phone with your newer edit. Versions made by an AI assistant are labeled `AI · ...` and
`Before AI · ...` (see [section 10](#10-ai-assistants)).

### Auto

One click for a good start, under **Looks** (or press **L**). Develop works on the photo in steps, and checks how the picture looks after
each one:

1. **Middle tones:** Exposure brings the bulk of the photo toward the middle of the histogram, with
   Highlights and Shadows for what falls outside. Night photos and sunsets go only part of the way, so
   they keep their mood, and bright photos stay bright.
2. **Whites, then blacks:** out to the right and left ends of the histogram.
3. **White balance:** a gentle correction when there is enough gray, or skin, to go by. If you have set the
   white balance yourself, it is left alone.
4. **Color and detail:** Vibrance, Saturation, Texture, Clarity, and Dehaze for a hazy photo. Gentler
   when there are faces.
5. **Noise:** on a noisy raw photo it switches on [AI Denoise](#detail); on a noisy JPEG or other picture
   it raises **Luminance** noise reduction.

The looks:

- **Neutral:** evens everything out, without a style of its own.
- **Portrait:** softer and a little brighter, with gentler color and detail. It suits any photo you want
  soft.
- **Punchy:** more contrast, deeper blacks, stronger color and crisper detail.
- **De-log:** for flat log pictures (video frames, photos taken with a log picture profile), which
  keep their tones squeezed into the middle on purpose. It brings back real blacks, bright parts that
  stop short of pure white, contrast and color, and settles the middle tones a little below middle
  gray, as graded log footage usually is. When the sliders reach their limits before the picture has
  an ordinary spread, it adds a gentle [tone curve](#tone-curve) as well; **Strength** moves the
  curve with the rest of the look, and taking the look off takes the curve off. With faces, it keeps
  skin from going too bright. On an ordinary (not log) photo it looks heavy; use Neutral there.
- **Strength** appears once a look is on: 100 is the whole look, 0 none of it. Double-click its name
  to go back to 100.

A look replaces the Tone sliders, Vibrance and Saturation, and adds to the other sliders above. Crop,
profile, curves and masks stay as they are (De-log's own curve aside). You can move any slider afterward, and Strength keeps
what you changed. Click the same look again to take it off: the Tone sliders, Vibrance and Saturation go
to 0, and the rest back to what they were. **Undo** brings back what you had. Auto goes by the whole
picture, so a person against a bright window, or a scene lit in a single color, may need a hand with
Exposure.

When Auto switches on AI Denoise, the photo is opened again, which takes some seconds. Strength does not
change AI Denoise; taking the look off switches it off again. If you prefer the grain, switch **AI Denoise**
off under Detail.

**Several photos at once:** pick them in Choose, open **Looks…** under the photos, then click a look. Develop
opens each photo in turn, works out the look for that photo, and saves it; then the photo you had open
comes back. **Cancel** stops after the current photo. When some of the photos are already edited, Develop asks
first: skip them (already chosen), or replace their edits. Stars and keywords alone don't count as edits, a
saved version does. Replacing puts the look in place of the Tone, Vibrance and Saturation edits those photos
had; to go back, open a photo and use **Undo** (until you close Develop). Noisy
raw photos get AI Denoise, which runs when you next open or export each one.

After you open another photo, the sliders stay where they were but the look is no longer marked and
Strength is hidden.

### Profile and treatment

- **Treatment:** **Color** or **Black & White**. Black & White turns the photo monochrome,
  replaces the Color Mixer with the [B&W Mix](#black-and-white-mix), and switches off Vibrance
  and Saturation.
- **Profile:** how the camera's colors and base tone are rendered:
  - **Develop:** Develop's own color, and what new raw photos open with. Contrast is natural,
    and bright colors of every kind fade gradually into white. It is made from measurements of 17 cameras
    (Canon EOS 100D, 200D, 1D X Mark II, 5D, 5D Mark II, III and IV, 5DS, M and R5; Hasselblad
    L1D-20c; Nikon D810 and D850; Sony a6400, a7 III, a7R III and a9). The Sony a7R V uses the
    a7R III's, and every other camera a general correction.
  - **Installed camera profiles** (`.dcp` files), listed by their own names, when there are any for
    your camera on the computer.
  - **Standard (built-in):** Develop's earlier color.
  - **Linear:** no base curve: flat and dark, exactly what the sensor recorded.

  Each photo remembers its own profile. Photos edited before 0.5.5 keep the one they had, so they look
  as you left them. DNG files written by phones and drones open with an installed camera profile when there is one, or
  Standard, because the general correction was not made for them. To give many photos another profile,
  save it in a [preset](#presets) and apply that to all of them.

  For JPEG, PNG, TIFF and HEIC pictures the profile is fixed ("Picture (sRGB)").
- **Shadow Fade** (with the Develop profile): how much color very dark tones lose. At 100 the darkest
  parts are nearly gray, which hides color noise when you lift shadows; at 0 they keep all their color.
  It goes by how dark the tone was recorded, so raising Exposure does not change it.

### Crop and straighten

Click **Crop** at the right (or press **R**):

- Drag the frame or its edges and corners to crop.
- Drag outside the frame to rotate (straighten); the **Angle** shows the result, up to ±45°. The
  crop shrinks to stay inside the turned photo and grows back when you turn back.
- Press **Enter**, double-click, or click **Done** (or press **R** again) to finish.
- **Reset** clears the crop and the angle.
- **Ratio:** Free, Original, 1:1, 5:4, 4:3, 3:2, 7:5, 16:10, 16:9, 2:1, or one of your own.
  **Swap** turns the ratio between landscape and portrait. Under **New ratio**, enter a width and
  height and a name and click **Save** to keep it in the list; **Delete** removes the selected
  saved ratio.

The viewer shows the cropped size in pixels and the angle while you crop.

### White balance

- **Temp:** on camera raws, and any file that states its white balance, the color temperature
  in kelvin (2000-12000 K). JPEG, HEIC, PNG and other finished pictures don't say what light they
  were taken in, so there **Temp** runs from -100 (cooler) to +100 (warmer), with 0 the picture as
  it is, and no kelvin is shown; edits made before 0.6.2 keep their look. Double-click its name for
  the as-shot value.
- **Pick** (or **W**): the white balance eyedropper. Click something in the photo that should be
  neutral gray or white, and temperature and tint are set to make it so. Esc cancels. Develop
  says so if the spot is too dark or too bright to judge.
- **As Shot:** the camera's own white balance.
- **5500 K:** daylight (only where the photo has kelvin).
- **Auto:** Develop finds the white balance itself. When enough of the picture is gray or white,
  it makes those parts neutral: gray is the most reliable guide. When there is almost nothing
  gray, as under firelight, candles and tungsten, it goes by people's skin instead: it finds the
  faces, judges their skin as if the faces were correctly exposed, and cools the picture until the
  skin's color is natural rather than orange, stopping before skin turns pink. That is what makes
  those photos come out right, where the camera leaves everything orange. With neither gray nor
  faces it changes nothing. Faces lit by strongly colored light (a blue or purple stage or LED
  light) are left alone too, with a note saying so: no white balance can make that skin natural.
  Only temperature (and tint, from gray areas) is changed, never exposure; a note under the button
  says what it went by, and **Undo** goes back.
- **Skin:** goes by the people only, whatever the rest of the picture shows, for when you care
  more about how the people look than about the walls (a face in shade beside a sunlit white
  wall, say). Temperature sets how strongly colored the skin is (cooling it when the light is
  orange, never warming pale skin), and tint turns its hue to natural (a little green when skin
  looks pink, a little magenta when it looks green-yellow). It needs a face; without one, or under
  strongly colored light, it changes nothing and says why. Exposure is never changed, and
  **Undo** goes back.
- **Tint:** -150 (green) to +150 (magenta), relative to the as-shot white balance.

### Tone

- **Exposure:** overall brightness, in stops.
- **Contrast**
- **Highlights:** brings bright areas down (or up) while keeping their texture.
- **Shadows:** opens dark areas (or deepens them).
- **Whites** and **Blacks:** set the brightest and darkest points. Lowering Blacks darkens the deepest
  tones and leaves shadows you opened with Shadows open.

Highlights, Shadows and Whites adapt to each photo's own brightness. Where a bright light such as the
sun runs past what the camera could record, Develop works out the missing color from what is left, so
it fades to white without a ring.

### Presence

- **Texture:** fine detail and surface texture (negative values soften, for example skin).
- **Clarity:** local contrast in the midtones.
- **Dehaze:** removes (or adds) haze.
- **Vibrance:** strengthens muted colors more than strong ones, and protects skin tones.
- **Saturation:** strengthens or weakens every color equally (-100 is gray).

### Tone curve

- **The graph:** click the curve to add a point, drag points to shape it, double-click a point to
  remove it (the end points stay). The readout below shows the point's input and output on
  a 0-255 scale.
- **Highlights, Lights, Darks, Shadows:** push regions of the tone range up or down.
  They overlap (Darks reaches across most of the range, for example).
- **Reset:** a straight curve and every region at 0.

The curve is applied so colors keep their hue (a sunset stays orange when its highlights come
down).

### Color mixer

Hue, saturation and luminance (brightness) for eight colors: red, orange, yellow, green, aqua,
blue, purple and magenta. Choose **Hue**, **Saturation** or **Luminance** at the top; **Reset**
puts that tab's sliders back to 0.

- **Hue** moves a color toward its neighbor (red toward orange or magenta, for example).
- **Saturation** -100 turns a color gray at its own brightness; +100 roughly doubles it.
- **Luminance** brightens or darkens a color without changing its hue.

It works on the colors as you see them on screen, and leaves grays alone. Orange covers skin,
sand and warm light; blue covers most skies; green and yellow cover foliage.

### Black and white mix

Shown instead of the Color Mixer when the treatment is **Black & White**: one slider per color
sets how bright that color turns out in gray. For example, lower **Blue** for a darker sky,
raise **Orange** for brighter skin or sand, raise **Green** and **Yellow** for lighter foliage.
**Reset** puts every color back to 0.

### Detail

- **AI Denoise:** cleans sensor noise with the RawNIND model. It works on raw files (including
  Fujifilm X-Trans) and on phone DNGs; switching it on or off opens the photo again, which takes
  a moment (progress shows in the panel). On Windows it runs on the graphics card through
  DirectML; on a Mac, on the processor (Bayer raws) or the graphics card (other files). It changes the
  noise, not the color.
  - **Amount** (100 by default, shown while AI Denoise is on): lower keeps some of the grain. The photo
    opens again when you let go of the slider.
  - The switch stays as you set it. *Applied once the full photo has loaded* means that you are looking at the server's
    smaller copy while the raw loads. *Not applied: it could not run on this photo* means that the picture is
    without it, also when you export; point at the line for the reason.
- **Sharpening:** amount (0-150; 40 by default for raw files).
- **Radius:** the size of the detail sharpened (0.5-3 pixels).
- **Detail:** how much fine detail is sharpened (0-100).
- **Masking:** leaves smooth areas such as sky and skin unsharpened (0-100).

Sharpening is shown as it will look at the current zoom, so fit view looks like a resized export.

**Noise Reduction** works on every photo, JPEG, PNG, TIFF and HEIC included, live as you drag. Develop
measures the noise in each photo when it opens, so the same number does a similar job on a clean photo
and on a noisy one:

- **Luminance** (0-100): smooths grain in brightness, in even steps. Single bright or dark specks are
  removed first.
  - **Detail** (50 by default): higher keeps more fine detail; lower smooths more.
  - **Contrast** (0 by default): gives back texture that is bigger than the grain.
- **Color** (0-100): removes color blotches, keeping colors from bleeding across edges. 25 is enough
  for most photos.
  - **Detail** (50 by default): higher keeps small colored details.
  - **Smoothness** (50 by default): higher evens out wider blotches.

Detail, Contrast and Smoothness are grayed out until their slider above is above 0. A trace of
fine grain is kept, so smooth areas don't look plastic. For raw files, **AI Denoise** above is
usually cleaner still; the two can be used together. Noise reduction is kept in presets and
versions.

### Lens correction

- **Enable Profile Corrections** with a **Source**:
  - **Auto:** a Lensfun profile for the lens when there is one, otherwise the camera's embedded
    corrections if the file has them (Sony).
  - **Lensfun:** a lens profile from the Lensfun database, which comes with Develop. The lens is
    matched automatically; pick another with **Make**, **Model** and **Profile**.
  - **Camera embedded corrections:** the correction data in the raw file.
- **Profile Distortion** and **Profile Vignetting:** how much of the profile's correction is
  applied (100% by default, up to 200%).
- **Constrain Crop:** enlarges just enough that corrections never show empty borders.
- **Distortion:** manual barrel or pincushion correction.
- **Defringe:** **Purple Amount** and **Purple Hue**, **Green Amount** and **Green Hue** remove
  colored fringes on high-contrast edges.
- **Red / Cyan** and **Blue / Yellow:** correct color fringes toward the corners (lateral
  chromatic aberration).
- **Vignette:** **Amount** darkens or lightens the corners, **Midpoint** sets how far in it reaches.

For Nikon Z, Panasonic, Olympus / OM System and Fujifilm cameras, distortion correction is
applied automatically even with profile corrections off.
To add lenses, open the Lensfun folder from the panel, drop Lensfun `.xml` files in, and reload.

### Transform

Straightens converging lines: buildings that lean in because the camera was pointed up, a wall
photographed at an angle, a horizon that tilts.

- **Upright** finds the long straight lines in the photo and sets the sliders below for you:
  - **Level:** only turns the photo, so level lines lie level.
  - **Vertical:** turns it and corrects **Vertical**, so upright lines (buildings, poles, door
    frames) stand straight.
  - **Full:** also corrects **Horizontal**, so level lines straighten too.
  - **Auto:** a balanced version of Full that holds back where a strong correction would distort
    the photo.
- **Guided:** draw the lines yourself. Click **Guided**, then drag along two to four things that
  should be upright or level (the edge of a building, a door frame, the horizon). Each line you
  draw turns the photo to match: two upright lines set **Vertical**, two level lines set
  **Horizontal**, and any line sets the angle. Right-click a line to remove it; **Clear Guides**
  removes them all; **Done** (or **Esc**) when finished. The lines are not kept with the photo.
- The sliders, which you can also move yourself or after Upright:
  - **Vertical:** tilts the photo forward or back. Move it left when buildings lean in at the
    top.
  - **Horizontal:** turns the photo left or right, for a wall seen at an angle.
  - **Rotate:** the same angle as in [Crop and straighten](#crop-and-straighten).
  - **Aspect:** stretches the photo wider (right) or taller (left), when a strong correction
    makes things look squashed.
  - **Scale:** makes the corrected photo bigger or smaller.
  - **X Offset** and **Y Offset:** move it.
- The crop always stays inside the corrected photo, so no empty corners show (it gets smaller as
  the correction gets stronger). **Crop & Straighten** shows the whole corrected photo.
- **Grid** draws lines over the photo, to judge what is straight. **Reset** puts every slider
  back, the angle too.

The correction uses the focal length the photo records, so it bends lines as a differently
pointed camera would have.

### Masks

Masks are sliders that change only part of the photo: you paint or draw where they apply. Darken a bright
sky, lift a face in shadow, warm the sand, add clarity to a rock, all without touching the rest.

- Click **Masks** (or press **K**) and paint on the photo with the **Brush**. The first stroke starts **Mask 1**.
  Click again (or press **Esc**) when you are done.
- While you paint, the mask's own sliders are in the panel. **Done** goes back to **Adjust**, the sliders for
  the whole photo.
- **Gradient:** click it, then drag across the photo, from where the change should be strongest to
  where it should end. Good for a sky or a foreground. **Shift** keeps it straight.
- **Round:** click it, then drag from the middle of the area outwards. Good for a face. **Shift**
  makes a circle. **Outside** turns it around, so that everything but the area changes, for example
  to darken the edges of the photo.
- A gradient or round area becomes a new mask of its own. To combine it with the selected mask,
  choose **Add to this mask** or **Erase from this mask** before you drag: add a round area to a
  gradient, or take a mountain out of a sky. The line above the photo says where it will go. With
  8 masks already, it is added to the selected one.
- Drag an area to move it, or its dots to change it: a gradient's ends; a round area's sides, and
  the open dot outside it to turn it. Hold **Shift** to keep a round area's proportions. The
  selected mask's areas are listed under its name: click one to show its dots, **×** (or the
  **Delete** key) removes it.
- **Dodge** and **Burn** are ready-made masks for making parts lighter or darker: Exposure one stop
  up or down, and a soft brush that paints in a fifth at a time. Paint over a place again to make it
  stronger. The brush goes back to how you had it when you select another mask.
- **+ New** starts another mask, with its own sliders. A photo can have up to 8 masks. Click a
  mask's name in the list to select it: painting and the sliders below act on the selected mask.
- Each mask has **Temp**, **Tint**, **Exposure**, **Contrast**, **Highlights**, **Shadows**,
  **Whites**, **Blacks**, **Texture**, **Clarity**, **Dehaze** and **Saturation**. They add to
  the photo's own sliders where the mask is painted: Exposure −1 in a mask makes that part one
  stop darker than the rest. Where two masks overlap, both apply. **Reset** puts the selected
  mask's sliders back to 0.
- **Brush:** **Add** paints into the mask, **Erase** takes parts out; hold **Alt** to paint
  with the other one. **Size**, **Feather** (soft edge) and **Flow** (how much one stroke paints
  in; paint over a place again to build it up). **[** and **]** make the brush smaller or bigger,
  **Shift+[** and **Shift+]** change the feather.
- **Auto Mask** keeps the brush to areas that look like the one under its center (the small
  cross), so it stops at edges: paint along a skyline with the cross in the sky and the trees or
  roofs below are left out. Keep the center on what you want: where it passes over something
  else, that is painted in instead.
- **Show Overlay** (or **O**) shows the selected mask in red while the brush is on. For Dodge and Burn
  it is off until you turn it on, so you see the tones you are changing.
- The checkbox beside a mask switches it off and on, to compare; the **×** deletes it. You can rename
  the selected mask under the list.
- **Space**+drag (or the middle mouse button) pans while the brush is on.

Develop 0.6.7 or earlier, and a phone app from before there were gradients, show a photo without its gradient
and round areas, but keep them when they save it.

Masks are kept with the photo's other edits, in versions, and in Undo; they are copied with
**Copy settings**. Presets leave them alone.

### Heal

Remove dust spots, blemishes and small distractions. Click **Heal** (or press **Q**):

- **Click** a spot to remove it with a circle, or **drag** to paint over a longer one (a wire, a
  branch, a scratch). Develop picks a nearby area to copy from.
- **Mode:** **Heal** blends the copied area into its surroundings; **Clone** copies it exactly.
- Drag either outline to move it (the target or its source). The two are joined by a line when
  selected.
- **Size**, **Feather** and **Opacity** apply to the selected spot, or to new spots when none is
  selected.
- **[** and **]** make the brush (and the selected spot) smaller or bigger; **Shift+[** and
  **Shift+]** change the feather.
- **Delete** (or Backspace) removes the selected spot; **Clear** removes all.
- **H** hides the outlines; **Space**+drag (or the middle mouse button) pans; **Esc** deselects,
  then leaves the tool.

Spots are layered in order: each copies from, and a Heal blends into, the photo as the spots before it
left it. So you can heal from an area you already healed, or clone out an awkward edge first and heal
over it. Healing is worked out across
the whole painted shape, so wide patches blend smoothly. A photo can have up to 64 spots, fewer when
many are long painted ones; the panel says when there is no room for more.

### Remove

Take a whole thing out of a photo: a pole, a sign, somebody in the background. Heal copies from a place nearby;
Remove fills the place with what could be behind it.

1. Click **Remove** at the right (or press **E**) and paint over all of it, with as many strokes as it takes. **Size** sets
   the brush. Where you painted too far, choose **Erase** (or hold **Alt**) and paint there.
2. Press **Remove** (or **Enter**). Develop fills the place, usually within seconds.
3. Not happy with it? Each thing you removed is in the list. **Try another** fills the place in
   another way, from pieces of this photo and without AI; press it again for the first one.
   **Put back** shows what was there again.

It works best when the whole thing is painted over, and against a simple background such as sky, sand, water or a
plain wall. In front of people, writing or a busy pattern the result can look wrong: always check it at
100%. What is filled in is made up, not what was really there.

Everything happens on your computer; the photo isn't sent anywhere, and its file is never changed. Copying settings to
other photos leaves removals out.

Develop 0.6.8 or earlier shows the photo with everything still in it, and keeps your removals when it saves the photo.

---

## 6. Undo, reset, copy and paste

- **Undo** and **Redo**: **Ctrl+Z**, and **Ctrl+Shift+Z** or **Ctrl+Y** (Cmd on a Mac), or the
  buttons under the photo. Each photo has its own history while Develop is open; one
  slider drag is one step. In Choose, the keys work only while the open photo can be seen.
- **Reset** (under the photo): the whole edit back to Develop's defaults: every slider, the profile, white balance (as
  shot), crop and angle, perspective (Transform), tone curve, color mixer, black and white,
  sharpening, lens correction, masks, retouching and what you removed with Remove. Undo brings it back. Versions and the rating are kept.
- **Copy and paste settings:** **Ctrl+C** copies the open photo's settings (also from the
  right-click menu); **Ctrl+V** pastes them onto the open photo, or onto every selected photo.
  Pasting onto photos that are not open keeps each photo's own crop, rotation and perspective. Copying also
  puts a line of text on the system clipboard, which is what makes Ctrl+V reliable on Windows.

---

## 7. Exporting

Click **Export…** at the top right of Edit or under the photos in Choose, press **Ctrl+E**, or right-click photos and
choose **Export…**. Set the options below, then click the orange **Export…** button at the bottom
of the dialog and choose where to save. With several photos selected, each is exported with its
own settings into a folder you choose, with a progress bar. When it is finished, Develop says so;
**Show in folder** opens that folder, with the exported photo selected.

**If some photos couldn't be exported,** that window lists them, each with the reason; point at one for the details. It stays until
you close it. **Try these again** exports only those, to the same folder.

**Your photos are safe.** An export never writes over the photo it is made from. If you choose that name and folder, Develop
says so and makes nothing. A JPEG, PNG or TIFF you exported before is replaced only once the new one is complete, so
a full disk doesn't spoil it.

**Closing Develop during an export** finishes the export first: a line says *Develop closes when this is done*.
If something went wrong, Develop stays open and shows what. Close it a second time to stop at once.

**On a person's page**, in Tag, pick photos (click, Ctrl-click, Shift-click or **Select
all**) and press **Ctrl+E** to export those. Or right-click one of them
and choose **Export N photos…**, which goes straight to choosing the folder and uses your last
export settings.

**Preset:** keep the export settings below under a name (**Save**), pick one, or **Delete** it.

**Format**

| Format | Options |
|---|---|
| JPEG | **Quality** 1-100 |
| PNG | **Bit depth** 8 or 16 bits |
| TIFF | **Bit depth** 8 or 16 bits |
| DNG (original raw) | The original raw data, not a rendered picture: see [section 8](#8-converting-to-dng). **Embed the original raw file** stores the raw file inside the DNG too. |

**Color space:** sRGB.

**Size:** Original size, or resize by Long edge, Short edge, Width, Height (pixels),
Megapixels, or Percentage. **Don't enlarge** never makes a picture bigger than the original.
**Resolution** (pixels per inch) is a print-size hint written into the file; it does not change
the pixels.

**Metadata**

- **All:** camera, lens, exposure, capture date, artist and copyright. **Remove location** leaves
  the GPS position out.
- **Copyright only:** artist and copyright.
- **None:** no metadata at all.
- **Artist** and **Copyright:** text written into the file (filled in from the camera when it
  recorded them).

TIFF files carry the camera, date, artist and copyright only.

---

## 8. Converting to DNG

DNG is an open raw format. Converting saves the original raw data, losslessly compressed,
for editing in other apps or for archiving.

- Right-click raw photos and choose **Convert to DNG…** (or **…embedding the original…** to store
  the original raw file inside the DNG as well, about twice the size), or choose **DNG (original
  raw)** as the format in the Export dialog.
- Develop writes the DNG itself. It keeps the camera and lens details (all of the original's
  EXIF), the camera's baseline exposure, and, for cameras whose lenses are designed to be
  corrected in software (Nikon Z, Panasonic, Olympus / OM System, Fujifilm), that correction in a standard form
  other DNG readers apply too.
- Develop's edits come along in a `.dvlp` file beside each DNG, so Develop reopens it as you left
  it. Other apps open the DNG unedited.
- The originals are never changed or deleted.

This product includes DNG technology under license by Adobe.

---

## 9. Where your edits are kept

**Beside each photo:** `DSC01234.ARW.dvlp`, a small text file with the photo's edit, rating,
saved versions, keywords and the names of the people in it. Only photos with any of these get one. Keep it with the photo when you copy or move
it, and the edit comes along. If a folder cannot be written to (a memory card, a read-only disk),
the edit is kept in the settings folder instead.

**Changes made by another program show at once.** While a folder is open, Develop is told when
another program changes one of its `.dvlp` files: an AI assistant editing through Develop's MCP
server, or a second copy of Develop. New ratings and versions appear in the filmstrip, and if the
changed photo is the one you have open, its sliders and picture update and a note says *Edited by
another program*; **Undo** brings back what you had. The newest change wins, so neither program
saves an old copy over the other's. (Develop does not check the folder on a timer for this; the
system tells it. On a shared folder on another computer it checks every few seconds instead.)
Other photos' thumbnails show the camera's preview until you open them again.

**An edit file Develop can't read is never lost.** A `.dvlp` file can be damaged, or come from a newer
version of Develop. The photo then opens without its edit. If you edit it anyway, Develop first gives the old file
another name beside the photo (`DSC01234.ARW.dvlp.unreadable`), saves your edit in a new one, and tells you so over the
photo. Through Develop server, a phone is told that the edit file can't be read, and an edit it already saved for
that photo waits on the computer until the file can be read again.

**When a drive is out of reach for a moment,** Develop keeps the edits it knows and tries the folder again every few
seconds. If you give stars or keywords to a photo whose edit file couldn't be read, they are added to what is in the
file. Edits from a phone wait until the photo's folder is back.

**What Remove filled in** is a small file of its own for each place. For a photo in your
[library](#the-library) they are in a hidden folder, `.develop-fills`, at the top of the library folder, so your other
computers and Develop server find them too; for other photos they are in the settings folder. Move or back up that hidden
folder along with the photos. If one is missing, Develop fills the place again, and the result can differ a
little. Files in the hidden folder that no edit has used for 30 days are deleted.

**The `.dvlp` file's form.** Develop (since 0.6.2) also reads a newer form of the file (version 2: settings
by name, where an edit came from, a short history, and imported values kept for later; see
[dvlp-v2.md](dvlp-v2.md)). It still writes the form that earlier Develop versions and the phone apps
read, and will start writing the new one once the phone apps read it too.

**The settings folder:** `%APPDATA%\Develop` on Windows, `~/Library/Application Support/Develop`
on a Mac.

| File | Holds |
|---|---|
| `develop-presets.tsv` | Your develop presets |
| `export-settings.tsv` | Last export settings and export presets |
| `crop-presets.tsv` | Your saved crop ratios |
| `session.tsv` | The folder and photo to reopen |
| `network.tsv` | Computers and shares added to Network |
| `shared-groups.txt` | Folders whose shared libraries this computer follows |
| `library-before-sharing-<date>/` | Backup of the library data, made before sharing |
| `library-before-sorting-<date>/` | Backup of the faces and people, made before 0.5.5 sorted the unnamed groups |
| `groups-sorted.txt` | Notes that the unnamed groups have been sorted, so it is done only once |
| `photo-settings.tsv` | Edits for photos in folders that cannot be written to |
| `update-skip.txt` | A version you chose to skip |
| `layout.tsv` | Panel sizes, the room, which panels show, what you chose under Displays and where the windows were, and the thumbnail size in Choose |
| `sections.tsv` | Which sections you closed (the others are open) |
| `library.txt` | The library's folders |
| `library.db` | What Develop knows about each library photo, for searching (up to 0.6.5: `library-index.tsv`) |
| `library/` | The faces found in library photos (where they are, and a fingerprint of each), the people they are grouped into, and what each photo shows (for searching by description and keyword suggestions): one file per photo folder and per named person |
| `faces.tsv`, `people.tsv`, `clip.tsv` | The library as Develop 0.4 kept it, left as it was so an older Develop still works |
| `dates/` | Capture dates of folders' photos, so folders open in order at once |
| `faces-paused` | There while finding faces is paused |
| `moves.log` | A record of folders moved with Move to… |
| `freeze.log` | Notes made when the window stops responding for a few seconds: what Develop was doing (see Troubleshooting) |
| `keyword-vocabulary.txt` | Your own list of words for keyword suggestions, if you make one |
| `thumbs/` | Thumbnails of edited photos and of versions, and small pictures of faces |
| `server/` | When Develop server runs on this computer: its own settings, paired phones, their edits, the small copies, and its notes in `server.log` |
| `background/` | How Develop's window and its icon by the clock tell each other what is open |
| `lensfun/` | Your extra Lensfun lens profiles |
| `mcp-http.txt` | The address and token of the HTTP MCP server, when used |

A [shared library](#sharing-a-library) keeps its face and search data in a hidden `.develop`
folder inside the shared folder instead of `library/`.

Earlier versions of Develop kept their settings under `SonyRawProcessor`; they are copied over
the first time a newer version starts.

---

## 10. AI assistants

Develop includes an MCP server, so an AI assistant (Claude, Gemini, ChatGPT-based tools, local
models in LM Studio, Cursor, VS Code Copilot, Codex, Continue and others) can help with your
photos: list a folder, read and change edits, measure a photo with numbers (histogram, clipping,
color cast) or look at a preview, apply presets, rate, save and restore versions, export, and
convert to DNG.

Develop protects your work while an assistant edits:

- Your current edit is kept first as a version named `Before AI · <time>`.
- Each request's changes to a photo go into one version named after the app and what changed,
  for example `AI · Claude: exposure, highlights · 17 Nov 14:32 UTC`. Alternatives the assistant
  makes on request (a black and white take, say) get their own version.
- Versions you made can never be changed or removed by an assistant.

An assistant can also search your library (by keyword, person, file name or description), add
keywords, suggest keywords from what is in a photo, and list the people you have named.

Setup for each AI app, every tool and setting, good practice and privacy notes are in
**[MCP.md](MCP.md)** (including `check_photos`, which lets an assistant measure a whole folder at once; focus checks that measure the full-size photo and show the assistant its sharpest area at 100%; `cull_photos`, which runs Quick rating; and a skin-tone reading, so an assistant can judge white balance from people's faces in firelight or tungsten, where nothing in the picture is gray), and a ready-made guide to give your assistant is in
**[develop-skill](develop-skill/SKILL.md)**.

---

## 11. Keyboard and mouse

Ctrl means Cmd on a Mac. Keys work when no text box has the keyboard. In
[two windows](#a-large-display-or-two), the keys for the tools also work from Choose, and do nothing in Tag.

| Key | Action |
|---|---|
| G | Choose / Edit (from Tag: Choose). With both showing, the keys go to the other one |
| T | Tag: who and what is in the photos |
| Ctrl+O | Open a file |
| ← / → | Previous / next photo in the filmstrip |
| 1-5, 0 | Rate the selected photos (0 removes the rating) |
| Ctrl+A | Select every photo shown (in Tag, every unnamed face) |
| Ctrl+C / Ctrl+V | Copy / paste settings |
| Ctrl+Z | Undo (in Tag: the last thing done there) |
| Ctrl+Shift+Z or Ctrl+Y | Redo |
| Ctrl+E | Export |
| Space | In Choose: one photo, large / all of them (not with Edit beside it) |
| R | Crop and straighten on / off |
| Enter | Finish cropping |
| W | White balance eyedropper (Esc cancels) |
| F | Show / hide the faces on the photo, to name them |
| Q | Heal (spot removal) on / off |
| E | Remove on / off |
| K | Masks on / off |
| L | Looks on / off |
| V | Versions on / off |
| I | Show / hide the photo info in the top bar |
| Ctrl+, | Settings |
| O | With the mask brush: show / hide the red overlay |
| Alt (held) | With the mask brush: paint with the other mode (erase while adding) |
| [ / ] | In Choose and Tag: show / hide the list / the details. In Edit, ]: show / hide the panel. In Heal, Remove or with the mask brush, brush smaller / bigger |
| Enter | In Remove: fill what is painted |
| Shift+[ / Shift+] | In Heal or with the mask brush: feather harder / softer |
| Delete, Backspace | In Heal: remove the selected spot. In Remove: take back the last stroke. In Masks: remove the selected gradient or round area |
| H | In Heal: hide / show the outlines |
| Space+drag | In Heal or with the mask brush: pan |
| Esc | In Heal: deselect, then leave the tool; with the mask brush or Guided: leave it; in Looks and Versions: back to Adjust; in Tag: pick none, or back from a person's page |
| Delete | Move the selected photos (or the open one) to the Recycle Bin / Trash, after asking; on a person's page: take the picked photos out of the set |

| Mouse | Action |
|---|---|
| Scroll / pinch | Zoom around the pointer |
| Drag | Pan (in Heal: paint, or move an outline; with the mask brush: paint; in Guided: draw a line) |
| Double-click the photo | Fit / 100% (in crop mode: finish) |
| Middle-button drag | Pan (also in Heal and with the mask brush) |
| Double-click a slider's name | Back to its default |
| Right-click a photo | Export, Convert to DNG, Copy / Paste settings, Quick rating, Rating, Delete, Show in File Explorer / Finder |
| Right-click a folder | Add to / Remove from Library, Move to… |
| Ctrl-click / Shift-click in Choose, the filmstrip or Tag | Add to the selection / select a range |
| Double-click a photo in Choose or on a person's page | Open it in Edit |
| Click a photo in Choose, with Edit showing too | Open it in Edit |
| Drag the line between the photos and Edit (Side by side) | Give either more room |
| Drag photos from a person's page onto someone at the left | Move them to that person |
| Drag panel edges, the filmstrip's top edge | Resize them |

---

## 12. Supported files and cameras

**Raw files:** every format the rawler decoder reads, around 825 camera models: ARW, CR2, CR3,
CRW, CRM, NEF, NRW, RW2, RWL, RAF (including X-Trans), ORF, ORI, PEF, SRW, IIQ, 3FR, FFF, DCR,
DCS, KDC, MEF, MOS, MRW, ERF, X3F, ARI, QTK, RAW and DNG (including phone DNGs).

**Pictures:** JPEG, PNG, TIFF and HEIC, edited in linear light so the same sliders work on them. How big
a picture can be depends on the computer's free memory; one too big for it says so instead of opening.

**Tested most:** Sony, Nikon, Canon, Panasonic and Fujifilm.

**Supported, tested less:** every other camera the decoder reads (Olympus / OM System,
Pentax, Leica, Samsung, Hasselblad, Phase One, Sigma, Kodak, Minolta, Epson, phones). They open
and edit normally, with Develop's general color correction (phone and drone DNGs: the camera's own color
data); the same slider value may look a little different.

---

## 13. Command line

For scripting and automation. On Windows the program is
`%LOCALAPPDATA%\Develop\develop.exe` (`Program Files\Develop\develop.exe` when it is there for everyone); on a Mac,
`/Applications/Develop.app/Contents/MacOS/develop`.

| Command | Does |
|---|---|
| `develop <photo>` | Open Develop on a photo |
| `develop <photo> --export <out.jpg> [options]` | Export one photo and quit, without opening a window (format from the file extension: `.jpg`, `.png`, `.tif`) |
| `develop <first> [options] --batch-export <folder> <more photos…>` | Export several photos into a folder and quit |
| `develop --to-dng <folder> [--embed] <raw files…>` | Convert raw files to DNG in a folder |
| `develop --mcp` | MCP server on standard input / output (see [MCP.md](MCP.md)) |
| `develop --mcp-http <port> [--mcp-token <token>]` | MCP server over HTTP on this computer |

Export options: `--export-long <pixels>`, `--export-percent <percent>`, `--export-quality <1-100>`,
`--export-bits 16`, `--export-metadata <0 none, 1 copyright, 2 all>`, and `--with-settings 1` to
use the photo's saved edit (without it a command-line export uses Develop's defaults).
Other `--name value` options set sliders for testing.

---

## 14. Troubleshooting

- **A photo opens dark, flat or with odd colors.** Check the **Profile**: Linear is flat and dark
  on purpose; pick Develop, Standard or an installed profile.
- **New photos look different from before 0.5.5.** They open with the Develop profile. For the earlier look,
  choose the profile you had, or Standard, under **Profile**. For more contrast, try **Auto > Punchy**.
- **Colors look different from another raw editor.** Expected: every raw editor renders color its
  own way. Try another **Profile**.
- **AI Denoise is grayed out.** It works on camera raw files and phone DNGs, not on JPEG, PNG,
  TIFF or HEIC. If it says the model files were not found, reinstall Develop.
- **Side by side is gray under Displays.** Make the window fill the display. If it still is, the display is too
  narrow for both: see [A large display, or two](#a-large-display-or-two).
- **Ctrl+V does nothing.** Copy the settings with Ctrl+C in Develop first (that also puts text on
  the clipboard Ctrl+V needs), or use the right-click menu.
- **Edits did not follow a copied photo.** Copy its `.dvlp` file along with it.
- **Develop stopped responding.** Whenever the window stops responding for more than a few
  seconds, Develop writes down what it was doing in `freeze.log` in the settings folder (times
  in UTC), and notes when it responds again. If it happens, send that file along with what you
  were doing: it shows the step it was stuck on.
- **Photos on the phone keep waiting for their copy.** Open Develop server's page: it says what it is
  doing, lists photos that couldn't be prepared, and offers **Restart preparing photos** if it is
  stuck and couldn't get going again by itself. See the server's
  [setup notes](../server/docker/SETUP.md).
- **A network computer is missing.** Add it by address in Network; on Windows, make sure network
  discovery is on; on a Mac, use Connect….
- **The phone can't find the server on this computer.** Check that the computer is awake, that phone and
  computer are on the same network, and that your firewall lets **Develop server** use it. On Windows:
  Windows Security, Firewall & network protection, **Allow an app through firewall**. The network must be
  set to private there.
- **Changes made by an AI assistant do not show.** They normally appear within a second. On some
  network shares Develop is not told about changes and checks every few seconds instead; wait a
  moment, or open the folder again.
- **Tag shows nobody, or library search finds nothing.** Add folders to the library
  (in Choose, **+ Add**) and wait for **Finding faces** to finish.
- **No suggested keywords, or search finds nothing by description.** The image understanding
  model files were not found; reinstall Develop.
- **The same person is split into two groups.** Give both the same name, or drag the photos onto
  the right person at the left; check **Possible matches** too. Once someone is named, **Find more** on their
  page finds the clear matches for you to check and add.
- **Wrong faces in someone's set.** On their page, choose **Show: To check** (or **Least alike
  first**) and take out the ones that aren't them.
- **Finding faces or search is slow on a network drive.** Every photo is read over the network;
  over Wi-Fi a large library is much slower than over a cable. Connect with a cable if you can.
- **Finding faces makes the computer busy.** Click **Pause**; it stays paused until you resume it.
- **A move stopped part-way.** Run **Move to…** again with the same destination: it checks what
  is already there and continues. Nothing was removed that wasn't safely copied.
- **A shared library doesn't show the other computer's people.** Check that one computer has
  shared it (it says "shared" beside the folder under **LIBRARY**), that both have the same version
  of Develop, and that both can reach the folder. On a Mac, connect to the share in Finder before
  opening Develop.
- **Graphics problems.** The top bar shows which graphics system Develop uses; updating the
  graphics driver usually helps. If the AI tools cause trouble, choose **The processor** under
  Settings, Graphics.
- **Retouching is missing right after starting.** Where the top bar shows **DX12 Active**, Develop
  starts with what most photos need and gets the retouching ready in the background, which can take
  half a minute or more. Until then the photo says **Preparing retouching…** and shows without it; an
  export waits for it.
- **Dragging a slider feels slow.** In Settings, Speed, choose **Always faster**.
- **macOS says the app is damaged or will not open.** See the README's
  [Installing on macOS](../README.md#installing-on-macos).

---

## 15. Privacy

Develop has no account, no cloud and no telemetry. It works on the files on your computer and
network. It connects to the internet only to check GitHub for updates when it starts. Its own AI
(noise reduction, face recognition, and reading what is in photos for keywords and search) runs
entirely on your computer; face fingerprints stay in the settings folder and are never written
into your photos or sent anywhere. An AI assistant connected through MCP sees only
what you point it at; a cloud assistant receives the photo previews it asks for, as anything you
paste into its chat would (see [MCP.md](MCP.md#privacy-and-safety)).
