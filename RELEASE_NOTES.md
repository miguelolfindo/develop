## Develop 0.7.1

Use Develop on two displays, or see your photos beside the one you're editing on a large display. This version also
fixes several ways an edit or an export could be lost, so please update.


### New
- **Displays,** a button at the top right of Edit, with three ways to work:
  - **One room at a time,** as before.
  - **Side by side:** your photos at the left and Edit at the right, in one window. For a large display: the window
    has to fill it, and the choice is gray when there isn't enough room.
  - **Two windows:** Choose or Tag in a window of its own, on your second display. Click a photo there and it opens in
    Edit on the other one. Both windows come back where you left them. If you unplug a display, Develop goes on in one window
    until the display is back.


### Fixed
- **A version's settings could replace the photo's main edit.** It could happen when you were editing a saved version and then
  opened another photo, or switched AI Denoise. **If you use versions, check the main edit of those photos.**
  This version stops it from happening, but can't bring back a main edit that was replaced.
- **Exporting several photos could export only the open one.** This happened with raw photos that Develop server had made small copies of.
- **Photos that couldn't be exported are listed, with the reason,** in a window that stays until you close it.
  Before, it could be gone before you read it. **Try these again** exports only those.
- **AI Denoise stays as you set it.** It could switch itself off when you left a photo before it was ready, or when it couldn't
  run. Develop now says when it couldn't run on a photo.
- **Each version keeps its own AI Denoise setting.**
- **An edit file that couldn't be read for a moment,** on a busy network drive for example, could be replaced the next time you gave that photo
  stars or a keyword, and its edit was lost. Develop now keeps what is in the file, and reads it again by itself.
- **Edits from your phone wait** while the photo's drive is off or out of reach. Before, they were dropped on that computer.
- **An export never writes over the photo itself,** also when the names differ only in capital letters.
- **A full disk is reported** when you export, and an export that fails no longer leaves half a file, or spoils one you made before.
- **Closing Develop during an export** finishes the export first, then closes.
- **Shorter pauses** when many edits in the open folder change at once outside Develop.


### Good to know
- **The display layouts haven't been tried on a Mac yet.** If something looks wrong there, choose **One room at a time**.
- **The window after an export doesn't say when AI Denoise couldn't run on a photo.** You see that in Edit, under
  **Detail**.
- **Update Develop on every computer.** Develop server 0.7.1 has nothing new: if yours is 0.7.0, updating it can
  wait. If it is older, update it for what 0.7.0 brought.


### Installing
- **Windows:** run `develop_0.7.1_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files. If Develop's icon is by the clock, see
  "Uninstall" in the user guide before removing Develop.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.7.1_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.7.1/server/docker/SETUP.md).


## Develop 0.7.0

Develop now has three rooms: Choose for finding and picking photos, Edit for working on one, and Tag for the
people and keywords in them. You can also remove things from a photo. Update both Develop and Develop server.


### New
- **Three rooms.** **Choose** shows your folders and photos, **Edit** one photo with its tools, and **Tag** the
  people and keywords. Switch at the top left, or press **G** for Choose and Edit and **T** for Tag. Double-click a photo to edit it.
- **Tag: people and faces.** The people you named are kept apart from the faces without a name. See faces as tiles,
  as a list or one at a time, and sort them or arrange them by folder, year, look-alikes or whom they are often seen
  with. Name several at once, or answer "Anna? Yes / No".
- **Set strangers aside,** one by one or everyone seen only at one event. Nothing is deleted, and you can bring them back.
- **Check everyone.** Develop looks through all the people you named for faces that may be someone else's.
- **Keywords on all photos at once.** Rename a keyword, join several into one, or remove one everywhere. You can also see
  the photos without any, and make a keyword Develop found your own.
- **Undo in Tag** (Ctrl+Z, Cmd+Z on a Mac) takes back names, strangers set aside, and changes to your own keywords.
- **Remove,** in Edit: paint over a pole, a sign or somebody in the background, and Develop fills the place. It happens
  on your computer; the photo isn't sent anywhere and its file is never changed. **Put back** shows what was there again.
- **One installation for everyone on a Windows computer.** The installer asks who will use Develop: just you, or every
  account.


### Changed
- **The tools are in one column** at the right of Edit, one open at a time, with the histogram always in view above it.
- **What you can do with the picked photos** is in a bar under them in Choose: stars, Quick rating, Looks, Export and more.
- **People have moved** from the list at the left to **Tag**. Long lists of faces no longer push your folders out of reach.
- **In Choose, keys work only on photos you can see,** and undo only while the open photo is in sight.
- **American spelling** everywhere, and buttons that are on are easier to read.


### Fixed
- **Develop no longer freezes when you name someone** in a very large library.
- **No more long freeze with a shared library** when its list of changes starts again. In a very large library it could last up to an hour.
- **Photos on a drive that is off** keep their dates and keywords in the library until the drive is back.
- **A shared library folder stays shared when you move it,** and no empty folder is left behind.
- **In small windows,** Export and the sliders stay in reach.
- **Quick rating's window stays open** after a quick tap on a touchpad. It could go straight to the top bar.


### Good to know
- **Update Develop on every computer, and Develop server.** An older one keeps working, without the new parts.
- **Develop 0.6.8 or earlier shows a photo with the things you removed still in it.** It keeps your removals when it saves the photo.
- **What Remove fills in is made up,** not what was really there. Check it at 100%, above all in front of people, writing or a busy pattern.
- **Remove keeps its files in a hidden folder,** `.develop-fills`, at the top of your library folder. Move and back it up with your photos.
- **To change to one installation for everyone,** run the installer from the releases page; the update inside Develop
  keeps things as they are. An administrator has to approve it, and each update after that.


### Installing
- **Windows:** run `develop_0.7.0_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files. If Develop's icon is by the clock, see
  "Uninstall" in the user guide before removing Develop.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.7.0_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.7.0/server/docker/SETUP.md).


## Develop 0.6.8

Lighten and darken parts of a photo with the new Dodge and Burn, change a sky with a gradient, and have photos
from your phone filed straight into your library. Small copies for phones are made much faster. Update both
Develop and Develop server.


### New
- **Dodge and Burn,** in Masks: ready-made masks for making parts of a photo lighter or darker. The soft brush
  builds up gently: paint over a place again to make it stronger.
- **Gradient and round areas** in Masks: drag across a sky, or around a face, instead of painting it. You can
  move, turn and reshape an area later, add areas together, or take one out of another (a mountain out of a sky).
- **Uploads straight into your library.** Develop server can file the photos you send it among your other
  photos, in folders made by your own rule, such as year and month. A photo your library already has is
  skipped, and a raw and its JPEG keep the same number. A computer or phone can have a rule of its own. The
  server only adds photos: it never changes, replaces or removes any. It keeps working as before until you
  choose this on the server's page.
- **Select all** (Ctrl+A, Cmd+A on a Mac) selects every photo shown.


### Changed
- **Phone copies are made much faster.** Computers running Develop now finish the small copies themselves, two at a
  time when they have the power, and the server no longer waits because of its own work. In a test with
  everything on one fast computer, each photo took about a third of a second. Over a network it takes longer, and
  how much you gain depends on your computer. This needs both Develop and Develop server 0.6.8.
- **An Auto look on several photos asks first** when some are already edited: skip those, or replace their edits.
- **"Retouch" is now called "Heal".** It works as before, and still opens with **Q**.
- **Small icons on the photo cards** show whether a photo is on this computer, on the server or both, and whether
  its latest edit came from a phone. The words they replace could cover each other.
- **Photos that a filter, a search or new stars hide are no longer selected**, so nothing happens to
  photos you can't see.
- **Ready for the next phone apps:** healing, masks, Dodge and Burn, the same Auto looks as here, and edits that
  travel with a photo you send. The phone apps are not released yet.


### Fixed
- **Updating on a Mac really installs the new version.** Before, Develop could close, open the old version
  again and offer the same update. If the update can't be put in place, Develop now says why.
- **The preview stays sharp while you move a slider.** On **Automatic**, Develop took the time you held the
  mouse still for slow drawing, and went to the softer preview on fast computers too.
- **Painting a long heal spot no longer freezes Develop** when the photo has no room for more. The panel now
  says so.
- **A mask stroke you give up halfway no longer stays in the picture.**
- **Delete with a heal spot selected** removes only the spot, and no longer asks about deleting the photo too.


### Good to know
- **Update Develop on every computer, and Develop server.** An older one keeps working, without the new parts.
- **Develop 0.6.7 or earlier shows a photo without its gradient and round areas.** It keeps them when it saves
  the photo.
- **To file uploads into your library**, the server must be allowed to write to your photos folder. See
  "Uploads" in the [setup notes](https://github.com/miguelolfindo/develop/blob/v0.6.8/server/docker/SETUP.md#uploads).
- **On a Mac, this update is still put in place by the version you have now.** If 0.6.8 is offered again afterwards,
  download it from the releases page and drag Develop into Applications.


### Installing
- **Windows:** run `develop_0.6.8_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files. If Develop's icon is by the clock, see
  "Uninstall" in the user guide before removing Develop.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.8_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.6.8/server/docker/SETUP.md).


## Develop 0.6.7

Develop can find keywords for your photos by itself, and Develop server can now run on your own computer if
you have no file server. Update both Develop and Develop server.


### New
- **Automatic keywords.** Develop server and your computers can note what is in your photos, such as *beach*,
  *dog* or *birthday*, so a search finds photos nobody gave keywords to. They are off until you turn them on;
  the server's page asks the first time you open it. They stay apart from your own keywords: click one to make
  it yours, or × to take it off for good. Your photos and edit files aren't changed, and no photo leaves
  your own machines. Not every word will be right, so you choose whether to see only the surest ones.
- **Your phone without a file server.** Turn on Develop server on your Windows computer or Mac in Settings,
  **Phones**. It is off until you do. Close Develop and a small icon stays by the clock, so phones still
  reach your photos while the computer is awake.
- **Keep helping your file server after you close Develop**, if you turn it on in Settings, **Phones**: this
  computer goes on making phone copies and doing the Quick ratings phones ask for.
- **An About page** in Settings, with the version, the licence and everyone whose work is in Develop.


### Changed
- **Only you choose which folders phones see.** Until you tick folders on the server's page, phones see
  everything you gave the server. Before, computers running Develop ticked their own library folders there,
  which hid the others. The folders ticked now stay ticked, but a folder you add to your library later has to
  be ticked before phones show it, unless it is inside a ticked one.
- **HEIC photos get thumbnails from Develop server.** Most file servers can't open HEIC, so computers with
  Develop now make small pictures of them for the server. Leave Develop open for a while after updating.
- **Ready for the next phone apps:** they can add keywords and take them off, and find your server again when
  its address in your home network changed. The phone apps are not released yet.


### Fixed
- **A folder you hid from phones stays hidden.** If you unticked a whole folder that was in a computer's
  library, that computer ticked it again within minutes. Please check the ticked folders on the server's page
  after updating.
- **A keyword you take off stays off.** A phone that still had it could bring it back. Develop now notes when
  a keyword was added or taken off, and the newest change counts.
- **A Quick rating asked for on a phone is done also while Develop is minimised**, and one that was interrupted
  carries on sooner.
- **A computer whose library has only JPEG or HEIC photos can help Develop server too.** Before, it needed at
  least one raw.


### Good to know
- **Update Develop on every computer, and Develop server.** An older one keeps working, without the new parts.
- Develop server's download is larger, as it now brings what it needs to look at photos. Looking takes about
  1 GB of memory, only while it looks and only if you turned automatic keywords on.
- Develop server on your own computer is new. We tried it on Windows; the Mac version has had less testing.
- Your photos and edits look the same as in 0.6.6.


### Installing
- **Windows:** run `develop_0.6.7_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files. If Develop's icon is by the clock, see
  "Uninstall" in the user guide before removing Develop.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.7_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.6.7/server/docker/SETUP.md).


## Develop 0.6.6

Searching finds more, and your computer and Develop server share what they know about your photos, so
photos and edits from another device are found soon after they arrive. Update both.


### Fixed
- **Develop closes when it is minimised.** Closing a minimised Develop, from the taskbar for example, did
  nothing until you brought its window back.
- **Develop closes when you ask, also just after new photos were found.** If it was finishing reading new
  photos at that moment, the window could stay open. It now closes as soon as it is done.
- **Searching finds names with or without accents.** Typing *jose* finds José. A name you pick from the
  suggestions still finds only that exact name.
- **A search of the library finds photos you just added** by their file name, keywords and date. Their
  faces and content are read after that, as before.
- **HEIC photos go by when they were taken** in the library and in Develop server's list. Before, they
  went by the date of the file. One already in your computer's list keeps the old date until the photo
  changes.
- **A phone can no longer save an edit into a folder you hid from phones.** It couldn't see or open those
  photos before either.
- **The library's list is saved more safely**, so a crash at that moment no longer means reading all your
  photos again.


### Changed
- **Your computer and Develop server share what they know about your photos.** When your library is on a
  file server with Develop server, new photos and edits from your phone or another computer are found in
  a search within about half a minute, without Develop looking through every folder first. What your
  computer has already read is passed on, so the server need not read it again. Nothing to set up. It
  needs version 0.6.6 of both.
- **The newest stars count.** Develop now notes when you gave a photo its stars. If you rate the same
  photo on two devices, the last change wins, also when one of them was offline or its clock is wrong.
  Stars from Quick rating never take the place of yours.
- **The library's list is a small database now** and only what changed is saved. Your present list is
  taken over the first time. If you go back to an older Develop, it reads the library again.
- **Away from home, any VPN into your home network works with Develop server**, such as the one in your
  router, UniFi Teleport or WireGuard. The server's page, the setup guide and Develop now say so;
  Tailscale is there for those who have none.
- **Tailscale is off in Develop server until you turn it on.** The server's page asks once, explaining what
  it is and how to use it, and then shows the address to type on your phone. Before, it ran in the
  background for everyone, signed out. If you had signed in, it stays on.
- **Ready for search in the next phone apps:** one list of the phone's own photos and your server's, with
  a photo that is in both shown once, and edits that wait on the phone until your server can be reached.
  The phone apps are not released yet.


### Good to know
- **Update Develop server to 0.6.6** too. An older server keeps working with this version, without the
  shared list, the hidden-folder fix and the Tailscale question.
- After the update, the server reads your photos' details once for its list. It does this in the
  background, and your computer passes on what it has read already.
- Your photos and edits look the same as in 0.6.5.


### Installing
- **Windows:** run `develop_0.6.6_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.6_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.6.6/server/docker/SETUP.md).


## Develop 0.6.5

Develop server gets past photos that used to stop it, and very wide panoramas open. Version 0.6.4 came
out only for Develop server, so on your computer this version also brings everything listed under 0.6.4
below.


### Changed
- **Quicker sliders in the next phone apps.** The part of Develop they draw with now follows a slider
  with half the waiting. The phone apps are not released yet.
- **Less work for the graphics card.** Drawing a photo while you edit takes less of the graphics card's
  time, most of all with noise reduction or retouching.
- **Heal from an area you already healed.** Each spot now builds on the photo as the spots before it left
  it, however many there are. Before, a spot that copied from a healed area brought back what you had
  removed there. Automatic sources are chosen on the retouched photo too.
- **Retouching follows your hand.** While you drag or paint a heal spot, it is matched to its
  surroundings at once; before, the match was a rough guess until you stopped.


### Fixed
- **One bad photo no longer stops phone copies.** A raw that couldn't be opened could stop Develop
  server, and the computers helping it, from preparing any other photo until they were restarted. That
  photo is now skipped and the rest carry on.
- **Develop server gets itself going again.** A photo held by a computer that never finishes goes to
  another, and the server starts its own work over if it hangs. If that doesn't help, its page offers
  **Restart preparing photos**. The page also lists the photos that couldn't be prepared, and why.
- **Very wide panoramas open.** A stitched panorama saved as a three-colour DNG, more than about 16,000
  pixels wide, couldn't be opened.
- **Right colours in more DNGs.** Some three-colour DNGs, such as stitched panoramas, store their colours
  along a curve. Develop now follows it; before, they looked pale and pink.
- **Develop starts on Windows PCs without Vulkan.** Where the graphics card's driver offers only DirectX 12
  (the top bar shows **DX12 Active**), starting could take many minutes and look frozen. It now takes
  seconds. If the first photo you open has retouching, the photo shows at once and the retouching about
  half a minute later, or longer on an older PC.


### Good to know
- **Update Develop server to 0.6.5** too: the first two fixes are mostly in the server. An older server
  keeps working with this version, without them.
- Photos where one spot copies from, or lies over, another can look different now, as each spot sees the
  ones before it. Look over your heavily retouched photos before exporting them again.
- Apart from those and the DNGs above, your photos and edits look the same as in 0.6.3.


### Installing
- **Windows:** run `develop_0.6.5_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.5_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.6.5/server/docker/SETUP.md).


## Develop 0.6.4

Your edits are safer, above all those made on a phone through Develop server, and photos that open on
the server's small copy look closer to the finished photo.


### Changed
- **The small copy looks more like the finished photo.** A raw that opens at once from Develop server is
  first drawn from a small copy. Sharpening, Noise Reduction, Texture, Clarity and Dehaze now have
  about the same strength on that copy as on the full photo. Exports are made from the raw, as before,
  and don't change.
- **Ready for the next phone apps.** Develop's own drawing can now run on a phone, so a photo can look
  the same there as on the computer. The phone apps are not released yet.


### Fixed
- **An edit file Develop can't read is never lost.** A `.dvlp` file can be damaged, or come from a newer
  Develop. If you edit such a photo, Develop now keeps the old file under another name beside the photo
  (ending in `.unreadable`), saves your edit in a new file, and tells you. Before, the old file was
  replaced.
- **A phone's edit waits when it can't be added.** If the photo's edit file can't be read, the edit made
  on the phone is kept on the computer and tried again, instead of replacing the file.
- **Stars taken off on a phone stay off,** also when the photo was edited there at the same time.
- **Phones open the newest edit.** A photo you edited on the computer after a phone's edit had come in
  could open on the phone with the phone's older edit.
- **A crop on a turned JPEG, PNG or TIFF lands in the right place** when the photo goes between a phone
  and the computer. Raws and HEICs were already right.


### Good to know
- **Update Develop server to 0.6.4** too: the last two fixes are in the server. An older server keeps
  working with this version, without them.
- Your photos and edits look the same as in 0.6.3.


### Installing
- **Windows:** run `develop_0.6.4_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.4_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.6.4/server/docker/SETUP.md).


## Develop 0.6.3

Cleaner noise reduction that follows each photo, sliders that work together better, no yellow ring
around the sun, big TIFFs that open, and a new page for Develop server.


### New
- **Develop server has a new page.** It opens with how things stand and the space the phone copies
  use, then the photos that arrived last and your folders as pictures with how many photos each
  holds. Phones, computers and setup follow below. It works on a phone too.
- **Choose how much work the server does itself:** phone copies while it isn't busy (as before),
  whenever one is needed, or none, leaving them to your computers.
- **Pause one computer.** On the server's page you can stop a single computer from making phone
  copies while the others carry on. The photo it was working on goes to another machine at once.
- **Thumbnails fill in sooner from Develop server.** In a folder on a file server that runs Develop
  server, the filmstrip and grid first show small, soft thumbnails from the server, many at a time,
  until this computer's own sharper ones are ready.
- **AI Denoise has an Amount.** Turn it down from 100 to keep some of the grain. The photo opens again
  when you let go of the slider.


### Changed
- **Noise Reduction follows each photo's own noise.** Develop measures the noise in each photo, so
  the same number does a similar job on a clean photo and on a very noisy one. **Luminance** now works
  in even steps up to 100, also in deep shadows, and cleans grain with **Color** at 0. **Color** clears
  much more colour noise, and 25 is enough for most photos. The result looks the same at any zoom.
- **Sliders work together better.** Negative **Blacks** no longer closes shadows you opened with
  **Shadows**. **Contrast** comes after **Saturation** and **Vibrance**, so using them together no
  longer pushes colours as hard. Strong negative **Highlights** keep bright tones in order on dark
  photos.


### Fixed
- **No yellow ring around the sun.** Where a bright, warm light ran past what the camera could record,
  bringing Highlights down could draw a yellow band around it. The colour now runs on smoothly.
- **AI Denoise no longer makes photos warmer.**
- **Big TIFFs open.** Full-size 16-bit TIFFs saved by other programs were refused. TIFFs the library
  could not read before are tried again when Develop starts.
- **Folders on phones and on the server's page are in number order** ("Trip 9" before "Trip 10").


### Good to know
- **Photos you have already edited can look a little different** if they use Noise Reduction or AI
  Denoise, negative Blacks, strong negative Highlights, several of the tone and colour sliders
  together, or have a blown bright light in them. Your settings are not changed.
- **Update Develop server to 0.6.3** for its new page and the quicker thumbnails. Everything else works
  with 0.6.2 too, and the phone apps work with it as before.
- **Anyone on your home network can open the server's page,** as before, and now sees a picture from
  each folder your phones can see, and the photos that arrived last.


### Installing
- **Windows:** run `develop_0.6.3_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.3_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** see "Updating" in the
  [setup notes](https://github.com/miguelolfindo/develop/blob/v0.6.3/server/docker/SETUP.md).


## Develop 0.6.2

Photos open at once from a Develop server, background work spread over all of the computer's
processor threads, a De-log look for flat log pictures, versions you can work with from the
filmstrip, and white balance that shows kelvin only when the file says what it was.


### New
- **De-log, a fourth Auto look.** For flat log pictures, such as video frames and photos taken
  with a log profile: it brings back real blacks, bright parts that stop short of white, contrast
  and colour, with the middle tones a little below middle grey as graded log footage usually is.
  Where the sliders run out before the picture has an ordinary spread, it adds a gentle tone curve
  as well, and **Strength** moves the curve with the rest of the look. With faces, skin is kept
  from going too bright.
- **Raws open at once on a Develop server's working copy.** When the photo's folder is on a file
  server that runs Develop server, and this computer has joined it, a raw opens straight away on the
  small copy the server already keeps for the phones, with its edit, and the full raw takes its place
  quietly when it has been read. Your edits carry over. Exports always use the raw: one asked for
  while the copy is showing starts once the raw is in. You can turn this off in **Settings >
  Storage**.
- **Versions in the filmstrip.** Right-click a version's card for **Open this version**, **Export
  this version…**, **Copy settings**, **Paste settings**, **Show in Explorer** (Finder on a Mac) and **Delete this version**. Clicking the
  photo's own card while a version is open goes back to the main edit.
- **Settings > Graphics: Background work uses.** **Automatic**, or a number of processor threads you
  choose. A change applies at once; no restart.


### Changed
- **Background work uses this computer's threads, measured as it goes.** Thumbnails, previews,
  capture dates and reading the library used to run four or eight at a time on every computer. Now
  Develop measures how many pictures at once each folder's drive keeps up with (a fast local disk
  takes more than a network drive) and grows or shrinks to that, up to twice the computer's threads.
  It runs below the window's priority, so editing stays smooth, and work suited to the graphics card
  stays there.
- **White balance on JPEG, HEIC and other finished pictures is warmer or cooler, not kelvin.**
  These files don't say what light they were taken in, so **Temp** now runs from -100 (cooler) to
  +100 (warmer) around the picture as it is, and no made-up kelvin is shown. Camera raws, and any
  file that states its white balance, keep kelvin as before. Edits made before keep their look.
- **The library's first reading is quicker.** Develop reads new photos' previews and details ahead
  on spare threads, as fast as finding faces uses them.


### Fixed
- **An edit made on the phone to a version** no longer replaces a newer change to that version made
  on the computer: for each version, the newer change wins, and the phone gets the merged edit.
  (Needs Develop server 0.6.2.)
- **Double-clicking a photo in the grid opens it.** Clicking a thumbnail near the top or bottom of the
  grid used to scroll it to the middle, so the second click landed on another photo. A thumbnail you
  click now stays where it is (one partly cut off moves just enough to show it whole).
- **Stars and marks show before the thumbnails.** In a big folder, especially on a network drive,
  a photo's stars, versions and edited mark now appear straight away instead of after the folder's
  edits had all been read. A card still waiting for its picture shows a soft, slow pulse; one whose
  picture can't be made says **no preview**.
- **The grey around the photo stays grey while you drag a slider.** It used to turn black until you
  let go.
- **A section in the right panel stays under the pointer** when you open or close it, instead of
  jumping off screen.


### Good to know
- **Update Develop server to 0.6.2** for the version fix above. Opening on the working copy works
  with Develop server 0.6.1 as well.
- **Develop reads a newer form of the `.dvlp` file** (version 2, with settings by name, where an
  edit came from, a short history and imported values kept for later), but still writes the form
  every earlier Develop and the phone apps read. It will start writing the new form once the phone
  apps read it too.
- **The working copy is smaller than the raw,** so zoomed in it looks softer until the raw is in. The
  photo's details say *Opened on its working copy* meanwhile.


### Installing
- **Windows:** run `develop_0.6.2_x64-setup.exe`, or update from inside Develop. It installs over an
  earlier version and keeps your settings, library and sidecar files.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.2_aarch64.dmg`. The first time, follow
  the macOS steps under 0.6.0 below (the app is unsigned).
- **Develop server:** pull `develop-server:0.6.2` (or `latest`) and recreate the container with the
  same settings, as in its setup guide.

---

## Develop 0.6.1

Delete photos from Develop, a filmstrip that keeps up with the folder, sharing a library without
stopping work, and phones that can follow Quick rating as it goes.


### New
- **Delete.** Right-click photos and choose **Delete…**, or press the **Delete** key. After asking,
  Develop moves them to the Recycle Bin (Windows) or the Trash (Mac), never away for good, with their
  edits and their own .xmp files, so you can put them back from there. If the open photo goes, the
  next one opens.
- **Develop server: choose which phone copies are kept.** The server's page has **Keep copies**:
  recently used up to a space limit (as before, the default), all of them (under 1 MB each), or only
  while in use (an hour after last use).


### Fixed
- **Sharing a library happens in the background.** Develop used to fill the window with a sharing box
  and wait, which could take a long time with a big library, and its progress bar didn't move. Now you
  can keep editing; the top bar shows **Sharing library** with how many files are done (click
  **Details**), Faces & Metadata waits until it's finished, and sharing slows down while you drag a
  slider, load or export. If you close Develop, sharing carries on next time from where it got to.
- **The filmstrip keeps up with the folder.** Photos added, removed or renamed outside Develop now show
  up or go away by themselves; you no longer need to press Refresh.
- **Develop server lists folders in a natural order.** Folder names are sorted ignoring capitals and
  with numbers by value ("Trip 9" before "Trip 10"), the way photos already were.
- **Quick rating from the phone shows its progress.** The Develop server now tells phones how far a
  Quick rating has got and when it's finished, and the same for Undo, so the phone can show a progress
  bar and the new stars without waiting or guessing. (The phone apps need an update to show it.)


## Develop 0.6.0

Quick rating, a Settings window, and a calmer screen: Develop can now give stars to the photos that
pass checks you choose (sharp, well exposed, eyes open, best of the burst, nobody cut off), on the
computer or from the phone.


### New
- **Quick rating.** Right-click photos or a folder and choose **Quick rating…**. Tick the checks you
  want (focus, exposure, eyes open, best of the burst, nobody cut off) and how strict, and photos get one
  more star on top of the stars they have for each ticked check they pass (5 at most). Each check counts once per photo, stars
  from Quick rating show in teal, and Undo or **Remove Quick rating stars** takes off only those. It
  works without Develop server.
- **Quick rating from the phone.** With Develop server, a computer running Develop that has joined
  the server does a Quick rating the phone asks for.
- **AI assistants use Quick rating too.** The `cull_photos` tool now adds stars on top of the
  stars photos have, one per check passed, with the same checks and rules as the window, instead of setting fixed
  ratings.

- **Settings.** A gear in the top bar (or Ctrl+, / Cmd+,) opens Settings: how the photo is drawn
  while you drag a slider (Automatic keeps it full size unless your computer can't keep up), the
  size of buttons and text, space used by thumbnails, and where the AI tools run.
- **Show photo info** (key I) hides the file details, the hint line and the graphics badge in the
  top bar. The hint line also goes away by itself once you know the tricks.
- **Clearer masks.** While you paint a mask, the Inspector says "Editing: Mask 1" with a Done
  button, shows that mask's sliders first, and folds the whole-photo sliders away.

### Fixed
- The mouse wheel over a slider scrolls the panel instead of moving the slider.
- A version edited on the phone replaces its copy on the computer instead of appearing twice.

### Good to know
- **Quick rating checks that have nothing to judge count as passed.** A photo with nobody in it
  passes Eyes open and Nobody cut off, and a photo with no near-identical shots taken seconds
  before or after counts as the best of its burst. Tick only the checks that matter for the photos
  you choose.
- **Eyes open** needs faces big enough to see the eyelids; smaller faces are left out of it.
- Quick rating looks at each photo once and remembers it, so the first run on a big folder takes
  a while (about two seconds a photo) and later runs are quick.
- **Quick rating from the phone** needs Develop server updated to its latest version, and a
  computer running this Develop that has joined the server.
- **Update every computer that edits the same photos to 0.6.0.** An older Develop keeps the stars
  but forgets which Quick rating checks have counted, so those checks could add stars again.

### Installing
- **Windows:** run `develop_0.6.0_x64-setup.exe`, or update from inside Develop. It installs
  over an earlier version and keeps your settings, library and sidecar files.
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_0.6.0_aarch64.dmg`, see below.
- Coming from 0.4.1 or earlier: the first time it opens, it moves the library into its new form.
  The old files are left as they were, so an older Develop still works.
- Coming from 0.5.1 or earlier: see what came in 0.5.2 below (masks, perspective correction,
  naming people on the photo), including its note about older versions.

#### macOS

**1. Install**

1. Double-click the `.dmg`. A window opens showing Develop.
2. Drag Develop into the Applications folder.
3. Eject the disk image (the eject icon next to it in Finder's sidebar).

**2. First launch (the app is unsigned)**

Develop isn't signed with an Apple developer certificate, so macOS blocks it the first time.

1. Open Applications and double-click Develop. macOS will say it can't be opened, or that
   it can't verify the developer.
2. Click **Done** or **Cancel**.
3. Open **System Settings → Privacy & Security** and scroll down to **Security**. You'll see
   a line saying "Develop" was blocked. Click **Open Anyway**, then enter your password.
4. Double-click Develop again and click **Open** in the dialog.

From then on it opens normally.

**If macOS says "Develop is damaged and can't be opened":** that's the download quarantine
flag, not real damage. Open Terminal and run:

```
xattr -cr /Applications/Develop.app
```

Then open the app again.

**If it bounces in the Dock and quits immediately,** re-sign it locally and try again:

```
codesign --force --deep --sign - /Applications/Develop.app
```

---

## What came in Develop 0.5.5

New colour for raw photos, one-click Auto looks, a whole photo collection shared between computers in
one go, better and safer face recognition, and a fix that keeps faces safe in shared libraries.

**New raw photos will look different.** They now open with Develop's own colour: natural
contrast, lively skin, and bright skies and lamps that blend gradually into white. Photos you have already edited keep the look
they had. To go back on a photo, choose your earlier profile or **Standard** under **Profile**.

### New
- **Develop's own colour.** A new **Develop** profile, made from measurements of 17 Canon, Nikon, Sony
  and Hasselblad cameras, with a general correction for the others (the user guide lists them). The
  Sony a7R V uses the a7R III's measurements. **Shadow Fade** sets how much colour very dark tones
  lose, which hides colour noise when you lift shadows.
- **Smooth highlights.** In the Develop profile, a bright colour of any kind (a sunset, a lamp, a red
  light) fades gradually into white, without a hard edge around the brightest part.
- **Auto looks:** **Neutral**, **Portrait** and **Punchy**, one click each. Develop works on the photo
  step by step and checks the result each time: the middle tones first, then the whites, then the
  blacks, then white balance, colour, texture, clarity and dehaze. Nights stay night, and bright photos
  stay bright. It moves the ordinary sliders, and **Strength** sets how far. Works on raws and finished
  pictures such as JPEGs.
- **Auto on many photos at once:** select them in the filmstrip or grid and click a look. Each photo is
  worked out on its own.
- **Auto also checks for noise.** On a noisy raw photo it switches on **AI Denoise**; on a noisy JPEG it
  uses the Noise Reduction slider.
- **Share all your library folders at once.** If your library is several folders inside one (a
  `Photos` folder with a folder per year), right-click any of them under Library, choose **Share
  this library…**, then **Share all**. Each stays a library folder of its own. Or right-click
  `Photos` under Folders and choose **Share its library folders…**.
- **Add them all at once on the other computer:** add `Photos` there, and every shared folder in it
  comes along, with its people, names, keywords and search. A folder added to the library later
  shows up on the other computers within a few minutes.
- If the other computer had already added `Photos` by itself, it changes over to the shared
  folders on its own.
- **Export from a person's page:** pick photos there and the Export button works on those, or
  right-click one of them and choose **Export**.
- **Small faces are recognised much better.** They are now read from the raw file's large preview.
  In a test on a real library, Find more recognised about 8 in 10 small faces, up from 4 in 10 for
  the smallest. This works for photos read from now on; those already in your library keep what was
  read before. Photos with small faces take longer to read.
- **Find more works with just a few photos** of someone, and no longer hides faces you once took
  out: **Show N taken out before** lists them, for you to check. It also tells you when the
  person's photos are in a folder that isn't in your library.

### Changed
- Every new raw opens with the Develop profile, even when others are installed. Before, it opened with
  the installed profile, or with the profile of the photo open before it. Presets can set another profile on
  many photos at once.
- **Reset All** also goes back to the default profile.
- **Naming a face on a photo names only that face.** It used to name everyone grouped with it,
  which could be hundreds of strangers. **See the N others like it** opens the group to check.
- **Unnamed groups no longer mix different people as easily,** and a new photo is put with someone
  you named only when the face is clearly theirs. The first time it opens, Develop splits up the
  mixed unnamed groups you already have, with a backup first. You will see more, smaller groups;
  people you named are not touched.
- Taking the last photo out of a name removes the name. An empty one left from before: right-click
  it and choose **Remove**.
- Develop makes a backup of its library data before sharing, and checks afterwards that every face
  arrived. Develop can't be used while it shares; with a big library that can take several minutes.
- **Stop sharing** works on all the folders shared together.
- People show up as soon as a shared folder is added; before, Develop had to be restarted.

### Fixed
- **Faces could be lost in a shared library** when two computers changed the same folder at about
  the same time, or when sharing was stopped (0.5.0 to 0.5.4). Libraries that were never shared
  are not affected.
- **The library no longer reads recycle bins.** Adding a whole `Photos` folder on a file server
  also brought in the deleted photos in its recycle bin, and the server's own thumbnails.

### Good to know
- Auto goes by the whole picture. A person against a bright window, or a scene in a single colour, may
  need a hand with Exposure.
- When Auto switches on AI Denoise, the photo is opened again, which takes some seconds. At full size
  skin and cloth can look a little smooth; switch **AI Denoise** off under **Detail** if you prefer the grain.
- The general correction has been checked on only a few cameras. If a colour looks wrong, try **Standard**.
- An older Develop doesn't know the Develop profile: photos edited with it look different there.
- **Update every computer that shares a library to 0.5.5** before using it again: an older version
  can still lose faces, and doesn't bring in all the folders of `Photos`.
- Folders inside `Photos` that aren't in the first computer's library are not shared or added.
- The other computer reads the shared library data each time Develop opens, so a big library opens
  slowly over Wi-Fi. Use a cable when you can.
- On a Mac, connect to the file server in Finder before opening Develop.

---

## What came in Develop 0.5.4

Faces and search on big libraries: much faster, no more freezes, and safer ways to fix who is
who. Tested on a library of 191,000 photos on a network drive.

### New
- **Search suggestions:** as you type in the search box, the people and keywords in your library
  that fit come up, with how many photos have each. Pick one (arrows and Enter, or click) and it
  goes in quotes, finding only that exact name: typing *talia cruz* as words also found every
  other Talia and every other Cruz.
- **To check,** on a named person's page: the faces that look about as much like someone else
  (a sister, a cousin), or not much like them at all, most doubtful first, each saying who else it
  looks like. Take out the wrong ones, then **✓ The rest are Talia** confirms the others, and they
  don't come up to check again.
- **Find more of Talia,** on a named person's page, replaces **Regroup**. It looks for faces not
  named yet that clearly match this person (or only the photos you picked, for one age of a
  child), and shows what it found, least sure first, for you to drop the wrong ones before
  anything is added. Dropped faces are remembered as not them. **Undo** under People puts back
  the last faces added.
- **Select all** (or Ctrl+A) on a person's page, and taking out or moving many photos at once.
- **← Back to Talia's photos:** after double-clicking a photo on a person's page, a button in the
  top bar takes you back to their page, where you were.

### Changed
- **Regroup is gone.** On a big library it could move thousands of faces to the wrong person
  (sisters were mixed up), all at once and with no way back. Find more does the same job a person
  at a time, with stricter matching, and you see everything before it is added.

### Faster
- **Library search** runs in the background: on a big network library it froze the window for up
  to two minutes. Reading the results' edits happens in the background too.
- **A person's page** opens and scrolls quickly with thousands of photos: the face cards are kept
  on your computer after the first time, and the ones on screen load first. It no longer keeps a
  processor core busy while open.
- **Picking many photos** on a person's page no longer freezes the window while their keywords are
  read from a network drive ("Reading the keywords of N folders…").
- **Library checks** no longer read photos again when only their `.dvlp` file changed (after
  naming someone in thousands of photos, the next check took over 20 minutes).
- **Develop sits idle** when nothing is happening: it used to keep using processor time while
  open.

### Fixed
- **Faces shown on the wrong photo.** Different photos with the same file name and size (cameras
  start numbering again after 9999) could share faces, so one photo showed another's faces and
  names. Each photo is now told apart by its date too. Your existing faces and names are carried
  over; the few photos that can't be told apart are read again and keep their names.
- **"Finding faces" never finished** when the library had photos Develop can't make a picture of
  (some very old raw files, large layered TIFFs from an editor): they were tried again on every
  check. They are now looked at once.
- **Copies of a photo in two folders** made its faces move back and forth between them on every
  check.

### Good to know
- **A large library on a network drive over Wi-Fi is not recommended.** It works, but reading the
  library, finding faces and opening photos are much slower than over a cable. Use a cable when
  you can, at least while Develop first reads a big library.
- The first library check after updating carries your faces over to the new way photos are told
  apart; on a big library it takes a little longer than usual.
- Faces in very old raw files (Canon CRW and CR2 from the 2000s) are found from the small picture
  stored inside them, so their close-ups look blurry.

---

## What came in Develop 0.5.3

- **Show in folder** after an export opened your Documents folder instead of the one you exported
  to, whenever the folder's name or path had a space in it. It now opens the right folder, with
  the exported photo selected. Show in File Explorer on photos and faces is fixed the same way.
- The **Export…** button in the Export dialog was easy to miss. It is now the large orange
  button at the bottom, like the one in the Inspector.

---

## What came in Develop 0.5.2

Masks: sliders that change only the parts of a photo you paint, perspective correction, and
naming people right on the photo.

### Masks
- **Masks** (Inspector, above Retouch): click **Brush** (or press **K**) and paint on the photo
  where the sliders should apply. Each mask has its own **Temp**, **Tint**, **Exposure**,
  **Contrast**, **Highlights**, **Shadows**, **Whites**, **Blacks**, **Texture**, **Clarity**,
  **Dehaze** and **Saturation**, added to the photo's own sliders where it is painted.
- Up to 8 masks per photo: **+ New** starts another one. Tick or untick a mask to compare, rename
  it, or delete it with **×**.
- **Add** and **Erase** brushes (hold **Alt** for the other one), with **Size**, **Feather** and
  **Flow**; `[` `]` change the size and Shift+`[` `]` the feather, as in Retouch.
- **Auto Mask** keeps the brush to areas that look like the one under its centre, so it stops at
  edges: paint a sky with the centre in the sky, and roofs, trees and people are left out.
- The mask being painted shows in red (**O** shows or hides it).
- Masks are saved with the photo's edit, in versions and in Undo, and copied with Copy settings.
  Presets leave them alone. AI assistants see which masks a photo has.

### Perspective correction (Transform)
- A new **Transform** section straightens converging lines: buildings leaning in, a wall seen at
  an angle, a tilted horizon.
- **Upright** finds the photo's long straight lines and sets the correction: **Level** (turn
  only), **Vertical** (upright lines stand straight), **Full** (level lines too) and **Auto** (a
  balanced Full).
- **Guided:** drag along two to four things that should be upright or level, and the photo turns
  to match as you draw.
- **Vertical**, **Horizontal**, **Rotate**, **Aspect**, **Scale** and **X / Y Offset**
  sliders. The correction follows the lens's focal length from the photo, and the crop stays
  inside the corrected photo. **Grid** shows lines over the photo while you judge it.
- Saved with the photo's edit and in versions; AI assistants can set the sliders too.

### Name people on the photo
- **Faces** at the bottom of the photo (or **F**) outlines the faces found in it, with each
  person's name under their face. Click a face to name it; names you already use come up as you
  type.
- Naming a face nobody has named yet names the faces grouped with it too, as under People. A face
  that already has a name is corrected on its own, and **Not (name)** takes the name off it.
- Works on photos outside your library too: their faces are found when you first show them.

### Known limitations
- The mask sliders use the same maths as the main sliders, but the same numbers may look a little different.
- A mask's edge is worked out on a copy of the photo about 2,400 pixels across, so at 100% zoom
  on a big photo its edge is soft rather than pixel-sharp.
- No gradient or radial masks, and no AI subject or sky selection yet.
- Upright and the Transform sliders are new and may correct a little more or less than you expect. Guided lines are not kept with
  the photo (the correction they set is).
- Upright looks at a copy of the photo about 1,200 pixels across: photos with few long straight
  edges (night scenes, nature) may give little or no correction; Guided works on any photo.
- An older Develop shows these photos without their masks and perspective correction, and
  editing one there removes them. Update every computer that edits the same photos (a shared
  library included).

---

## What came in Develop 0.5.1

A small update that helps find the cause when Develop stops responding.

### New
- If the window stops responding for more than a few seconds, Develop now writes down what it
  was doing in `freeze.log` in its settings folder, and notes when it responds again. If Develop
  ever freezes for you, please send that file along with what you were doing.

---

## What came in Develop 0.5.0

A big library on a network drive now stays fast, can be shared between computers, and can be
moved safely. Plus noise reduction for every photo, quick ways to tidy up people, and much
smaller updates.

### Share a library between computers
- Right-click a library folder (Faces & Metadata, Library) and choose **Share this library…**.
  Any other computer that adds the same folder to its library, another PC or a Mac, sees the same
  people, names, keywords and search. Changes made on one show on the other within seconds.
- Each new photo is read on one computer only, whichever gets to it first.
- If two computers change the same thing, nothing is lost: the newer name wins, and the People
  view says which computer gave the name ("named on MacBook-Air").
- **Stop sharing…** stops on this computer only (you can come back with **Use the shared library
  again**) or for everyone. Either way, every computer keeps a full copy, and the shared data is
  kept as a backup.

### Move a folder safely
- Right-click a folder and choose **Move to…**. A summary comes first: how many photos and files,
  their size, the free space at the destination, and any names already taken there.
- Every file is copied, read back and checked before the original is removed. If the move stops
  part-way, run it again and it carries on from where it stopped.
- On the same drive or network share, files are simply renamed, which is instant.
- **Keep both** gives a moved file a number (DSC01234-2.ARW) when its name is taken by a different
  photo, and its edits go with it. Nothing at the destination is ever replaced.
- The library follows the folder, so faces, names and search stay as they were.
- The progress shows "Checking what is already there" first, and the numbers sit above the bar
  where you can read them.

### Noise reduction for every photo
- **Detail › Noise Reduction**: **Luminance** with **Detail** and **Contrast**,
  and **Color** with **Detail** and **Smoothness**. It updates live as you drag, and works on
  JPEG, PNG, TIFF and HEIC as well as raw files.
- It removes single bright and dark specks and smooths grain and colour blotches without plastic
  patches. A trace of fine grain is kept, so smooth areas still look natural.
- AI Denoise stays for raw files. The new sliders are saved in presets and versions, and AI
  assistants can set them too.
- Sliders now sit on one row (name, track, value), so more of them fit.

### People
- **Regroup** (above the People grid) moves unnamed faces that clearly match someone you have
  named into their set. Borderline faces wait for you under Possible matches.
- Faces remember who they are **not**. A face you take out of someone's set is never put back by
  Regroup or offered as a possible match.
- While you type a name, names you already use come up: press Tab or click to use one.
- **Show** above a person's photos: **All**, **Least alike first**, or **Least like** the person.
  The last two bring wrong faces to the top: other people, things that aren't faces, and tiny
  faces. Nothing is taken out unless you take it out.
- **Cards: Photo / Face** shows each card as the whole photo or as the face up close.
- **Pause** stops finding faces for now and stays paused, also after closing Develop, until you
  press **Resume**. It's in the status at the top and in the Library section. Finding faces also
  pauses while a folder is being moved.

### Much faster with big libraries
- Develop shows a start-up box at once, with a progress bar, while it reads the library. On a
  library of 60,000 faces, the window is ready in about 5 seconds instead of more than 30.
- The window stays smooth while faces are being found. Naming a big group no longer freezes it,
  and neither does **Show all** in People or a person with thousands of photos.
- Finding faces is about five times faster per photo.
- Network folders open at once, even with thousands of photos. Capture dates are read in the
  background and remembered. **Network** lists your file server within a few seconds.
- The library is kept in a smaller, faster form. A drive that is asleep or unplugged no longer
  makes the library forget its photos.

### Smaller updates
- When you update from inside Develop, it downloads a small package of about 26 MB if your AI
  models are already up to date, instead of the full 228 MB installer. Otherwise it downloads the
  full installer, as before.

### Also new
- Right-click any photo and choose **Show in File Explorer** (Windows) or **Show in Finder** (Mac).

### Known limitations
- A shared library needs every computer on Develop 0.5.0.
- See also the limitations listed for 0.4.1 and 0.4.0 below.

---

## What came in Develop 0.4.1

### EXIF in Faces & Metadata
- A new **EXIF** section at the top of Faces & Metadata shows how the photo was taken, as the
  camera recorded it: when, camera, lens, focal length, shutter speed, aperture, ISO, exposure
  compensation, size, file size, artist, copyright and location. **Copy location** copies the
  coordinates, to paste into a map.
- It shows the open photo, or the photo picked in the filmstrip or the People view. The photo's
  name heads the panel, above EXIF and Keywords.

### Sections remember being open or closed
- EXIF, Keywords, People and Library in Faces & Metadata now collapse and expand by clicking
  their titles, like the Inspector's sections.
- Every section, in both panels, remembers whether you left it open or closed. On first launch
  they all start open (Presets, Versions, Crop, Lens Correction and Retouch used to start closed).

### Fixes
- Updating on Windows: Develop now waits until it has fully closed before starting the installer,
  so the installer no longer says Develop is still running. It may still ask if another copy is
  open, such as a second window or an AI app's Develop connection; clicking OK closes it.
- Windows now shows Develop's real version in the file's details (it showed 0.3.1).

### Known limitations (0.4.1)
- JPEGs show the camera details their EXIF holds; shutter speed and ISO show for camera raw files.

---

## What came in Develop 0.4.0

Develop now helps you find and sort photos, not only edit them: keywords, a search bar, a
library of folders searched together, faces recognised and grouped into people you name, and
keyword suggestions from what is in each photo. Everything runs on your computer.

### A new layout
- A bar above the panels: **Folders** and **Faces & Metadata** on the left choose what the left
  panel shows, **Inspector** on the right shows or hides the editing panel. The one showing is
  highlighted; click it again to hide its panel.
- Drag the edges of the left and right panels to make them wider or narrower, and the top edge
  of the filmstrip to make it taller: its thumbnails grow with it. Develop remembers the sizes.
- **Grid view:** the **Grid** button at the top of the filmstrip shows the thumbnails across the
  whole window, in rows that run edge to edge, with a **Size** slider at the bottom right.
  Double-click a photo to go back to it with the filmstrip underneath.
- The Inspector shows the file name on a line of its own, **when the photo was taken** under it,
  and Undo, Redo and Reset All below the camera line. A thick dark line marks where the scrolling
  editing sections begin.

### Keywords and search
- **Keywords** (Faces & Metadata): type a word and press Enter (commas for several); click × to
  remove one. With several photos selected, keywords go onto all of them. They are kept in each
  photo's `.dvlp` file, so they travel with it.
- **Suggested keywords:** Develop looks at the photo and offers words for what is in it (dog,
  beach, restaurant, car…); click one to add it. Nothing is added unless you click.
- **Search bar** at the top of the filmstrip: keywords, people's names and file names. Switch it
  from **This folder** to **Library** to search every library folder at once, and to also find
  photos by describing them ("people eating noodles", "surfboard on the sand").

### The library
- Add the folders you want searched together under **Library** (Faces & Metadata, **+ Add**), or
  right-click any folder under Folders and choose **Add to Library**.
- Develop reads each library photo once, in the background, to find faces and see what is in it.
  Progress shows above People and in the top bar ("Finding faces 37 of 410"). Closing Develop
  while it is still reading asks first; what is done is kept and the rest is read next time.

### People
- Faces found across the library are grouped into people, shown as a grid of faces under
  **People**, named people first. **Find a person** filters by name; long lists show their first
  rows until **Show all**.
- Click a face to open the **People view**: a large close-up of the face, a box to type their
  name (Enter saves), and every photo they are in with the face outlined. Hover the magnifying
  glass on a photo for a close-up of the face in it.
- Fix mistakes: × takes a photo out of the set; click, Ctrl-click or Shift-click to pick several
  and drag them onto the right face in the People list. Naming two groups the same joins them.
- **Possible matches:** below a line, faces that look somewhat like this person but were not
  sure enough to join them. Click the tick on the right ones, or pick several and drag them up.
- Names are written into the photos' `.dvlp` files, so you can search for them. The face
  fingerprints themselves stay in Develop's settings folder, never in your photos.

### AI assistants (MCP)
- New tools: `search_photos` (by keyword, person, file name or description, across the library or
  one folder), `set_keywords`, `suggest_keywords` and `list_people`.
- `list_photos` and `get_settings` now include each photo's keywords and people.

### Fixes
- Typing a person's name and pressing Enter now saves it.
- Scrolling the filmstrip or grid to the open photo no longer scrolls the editing panel too.

### Known limitations
- Face recognition and keyword suggestions read each photo's embedded preview; very small or
  blurred faces may be missed, and possible matches sometimes include people who only look alike.
- Searching by description and keyword suggestions work in English.
- Searching by description covers library folders only; **This folder** searches keywords,
  people and file names.
- The installer is larger (about 190 MB more) because it now includes the face recognition and
  image understanding models.
- Auto white balance's firelight setting was judged by eye on two firelit photos; firelit photos
  with nobody in them are left as the camera made them (still orange).
- Focus measurements are a guide, best for comparing frames of the same scene; very noisy
  photos read less reliably.
- In the Color Mixer and B&W Mix, purple and magenta are approximate.
- DNG lens corrections come from Lensfun lens profiles, so they are close to, not identical
  with, the camera makers' own corrections.
- Cameras other than Sony, Nikon, Canon, Panasonic and Fujifilm are tested less, and sliders may look a little different.
