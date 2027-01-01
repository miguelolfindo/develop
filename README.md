# Develop

A fast raw photo editor for Windows and macOS. Every adjustment runs on the GPU, so sliders
respond instantly, even on 61-megapixel files.

## Documentation

- **[User guide](docs/USER-GUIDE.md):** every feature, step by step: browsing, searching,
  keywords, people, sharing a library, moving folders, editing, presets, versions, retouching, exporting, DNG, keyboard shortcuts,
  where edits are kept, and troubleshooting.
- **[AI assistants (MCP)](docs/MCP.md):** connecting an AI app, every tool and setting, good
  practice and privacy; plus a ready-made [assistant guide](docs/develop-skill/SKILL.md).
- **[Release notes](RELEASE_NOTES.md)** for the current version, and the
  [Releases](https://github.com/miguelolfindo/develop/releases) page for downloads and history.

## About Develop

Develop is **free and open-source software** (GNU GPL v3). There is nothing to buy, no
subscription, no account and no cloud. It is an independent project, not affiliated with or
endorsed by Adobe.

**What it is:** a develop-only raw editor. You browse folders on your drives or your network
and edit photos directly; each photo's edits are saved in a small `.dvlp` file beside it, and
the original is never changed.

**What it does well:** fast global editing (every adjustment runs on the GPU), one-click Auto looks, familiar
Tone, Presence and Color sliders, a tone curve and color mixer, a white balance eyedropper,
noise reduction for every photo plus AI denoise for raw files, lens corrections, crop and straighten, spot healing and cloning (circles or
painted strokes), removing things from a photo, black & white, develop presets, saved versions of an edit, undo and redo,
copying settings between photos, ratings and filters, keywords (with suggestions from what is
in each photo), face recognition, search across a library of folders (including by
description), a library shared between computers (a PC and a Mac, say), moving folders safely
with the library following them, exporting one photo or a whole selection to JPEG, PNG or TIFF, working on two displays, and an MCP server so
AI assistants can help with your work.

**When you're away from your desk:** your photos are at home, and you often aren't. **Develop
server** is a small program that stays on at home, on a file server or on your own computer. When your laptop fills up
halfway through a long trip, send its photos home, filed in your library, and make room for more once you have checked that they arrived. If
the laptop is lost, what you sent is safe at home. Your pictures stay on your own drives instead of with an online
photo service. See [more examples](docs/USER-GUIDE.md#when-develop-server-helps).

**What it does not have:**
- A full catalog: no collections, smart collections, map or import; the library is a list of
  folders, and keywords and names live in each photo's `.dvlp` file.
- AI subject and sky selection for masks.
- A color grading panel and per-channel (red, green, blue) curves.
- HDR and panorama merge, printing, mobile apps and cloud sync.

Develop's own AI runs entirely on your own computer: noise reduction, face recognition, and
reading what is in your photos for keyword suggestions and search. If you choose to, you can
also connect an AI assistant of your own through the [MCP server](#ai-assistants-mcp).

## Features

- **Raw files:** every format the [rawler](https://github.com/dnglab/dnglab) decoder reads,
  around 825 camera models: ARW, CR2, CR3, CRW, CRM, NEF, NRW, RW2, RWL, RAF (including
  X-Trans), ORF, ORI, PEF, SRW, IIQ, 3FR, FFF, DCR, DCS, KDC, MEF, MOS, MRW, ERF, X3F, ARI,
  QTK, RAW and DNG, plus JPEG, PNG, TIFF and HEIC. See [Cameras](#cameras) for which ones
  are tested most.
- **One display or two:** one room at a time; your photos and Edit side by side on a large display; or Choose in a
  window of its own on a second display.
- **Editing tools,** in the Edit room:
  - **Presets:** save the current look as a preset (optionally with its white balance), and
    apply a preset to the open photo or to every picked photo with one click. A preset
    carries tone, presence, color, curve, mixer, detail and profile settings; crop,
    rotation, lens correction, perspective, masks and retouching stay as they are on each photo.
  - **Versions:** save named versions of a photo's edit, switch between them (Undo goes
    back), update or delete them, and show any version as "before" in the A/B split to
    compare it with the current edit. Versions are kept in the photo's `.dvlp` file, and
    appear in the filmstrip as smaller cards (V1, V2...) grouped with their photo in a
    shared frame; click one to open the photo at that version, and right-click it to export,
    copy or paste that version's settings.
  - **Auto:** four one-click looks, **Neutral**, **Portrait**, **Punchy** and **De-log** (for
    flat log pictures, with a tone curve where the sliders run out), worked out for each photo
    step by step: middle tones, whites, blacks, then white balance, color, detail and noise
    (with AI Denoise for a noisy raw), with a **Strength** slider. They move the ordinary
    sliders, so you can continue from there. With several photos selected, each gets its own.
  - **Profile:** **Color** or **Black & White** treatment, and the camera profile (Develop's
    own, see below, or others installed on the computer). In Black & White the
    Color Mixer becomes a **B&W Mix** that sets how bright each color turns out in gray,
    and Vibrance and Saturation are switched off.
  - **Crop:** crop, straighten and aspect ratio.
  - **White Balance:** temperature and tint (in kelvin for raws and any file that states its
    white balance; warmer or cooler for JPEG, HEIC and others), an eyedropper (W): click something that
    should be neutral and the white balance is set to make it so, **Auto**, which makes the
    gray parts of the picture neutral, or, when there is almost nothing gray (firelight,
    tungsten), goes by people's skin, and **Skin**, which goes by the people only.
  - **Tone:** Exposure, Contrast, Highlights, Shadows, Whites, Blacks.
    Highlights, Shadows and Whites adapt to each photo's own brightness, and blown lights such as
    the sun fade to white without a colored ring.
  - **Presence:** Texture, Clarity, Dehaze (also adapting to the photo), Vibrance and
    Saturation.
  - **Tone Curve:** a point curve (click to add a point, drag, double-click to remove) and
    four regions (Highlights, Lights, Darks, Shadows), applied so hues hold.
  - **Color Mixer:** hue, saturation and luminance for eight colors, on the colors as
    displayed.
  - **Detail:** sharpening; **Noise Reduction** (Luminance with Detail and
    Contrast, Color with Detail and Smoothness), matched to each photo's own noise and live on
    the GPU for every photo, JPEGs included; and **AI noise reduction** with an Amount (RawNIND model, runs on the GPU through DirectML on
    Windows; works on Bayer raws, X-Trans raws and linear DNGs).
  - **Lens correction:** Lensfun lens profiles (database included), the camera's own
    correction data for Sony lenses, plus manual distortion, defringe and vignette.
    Distortion correction is applied automatically for Nikon Z, Panasonic, Olympus / OM
    System and Fujifilm cameras.
  - **Transform:** perspective correction. **Upright** (Auto, Level, Vertical,
    Full) finds the photo's straight lines and stands them up; **Guided** does it for lines you
    draw; **Vertical**, **Horizontal**, **Aspect**, **Scale** and offsets by hand. The
    correction follows the photo's focal length, and the crop stays inside the result.
  - **Masks** (K): paint, or draw a gradient or round area, where a set of sliders applies
    (Temp, Tint, Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Texture, Clarity,
    Dehaze, Saturation), up to 8 masks per photo, each with its own sliders. **Dodge** and
    **Burn** are ready-made ones for making parts lighter or darker. Add and Erase brushes with size, feather and flow,
    and **Auto Mask**, which keeps the brush to areas like the one under its center so it
    stops at edges. A red overlay shows the mask being painted.
  - **Heal** (Q): click a dust spot or blemish to remove it, or paint over a longer
    one (a wire, a branch, a scratch). Develop picks a nearby area to copy from; **Heal**
    blends it into the surroundings, **Clone** copies it as it is. Spots are layered in
    order: each copies from the photo as the spots before it left it, so
    you can heal from a healed area, or clone out an awkward edge first and heal over it. Drag either outline to move
    it; `[` `]` change the brush size, Shift+`[` `]` the feather, and each spot has its own
    opacity. Space+drag (or the middle button) pans, Delete removes the selected spot, H
    hides the outlines, Esc finishes. Spots are saved with the photo's other edits, can be
    undone, and are copied with Copy / Paste settings (useful for sensor dust across a
    series).
  - **Remove:** paint over something you want gone and press Remove; Develop fills the place with
    what could be behind it. **Try another** fills it from pieces of the photo instead, without AI.
    It all happens on your computer, and **Put back** shows what was there again.
- **Camera profiles:** new raw photos open with Develop's own color: natural contrast, and
  highlights that blend gradually into white. It is made from measurements of 17 cameras, with a
  general correction for the others. **Shadow Fade** sets how much color dark tones lose, which
  keeps lifted shadows clean. Develop also uses the camera profiles (`.dcp`) installed on the
  computer when there are any.
- **Three rooms:** **Choose** has your library and folders, the photos, and what can be done
  to the picked ones; **Edit** has one photo, large, with one tool open at a time; **Tag** has the people
  and keywords in your photos. **G** goes between Choose and Edit and **T** to Tag, and a double-click opens a photo in Edit. Drag the panels and the filmstrip to the
  size you like.
- **Camera details:** when, camera, lens, shutter speed, aperture, ISO, location and more, for the open or
  picked photo, at the right of Choose.
- **Keywords and search:** add keywords (Develop suggests them from what is in the photo; you
  click to accept), and search a folder or your whole library by keyword, person, file name or a
  description such as "people eating noodles".
- **Automatic keywords**, if you turn them on: Develop server and your computers note what is in your photos, so
  searches find those nobody gave keywords to. They stay apart from your own keywords until you accept one.
- **Library and people:** add folders to the library; Develop recognizes faces across it and
  groups them into people you name. The people you named and the faces without a name are kept apart, as tiles, as a
  list or one at a time, with several named in one go. Each person's page shows their photos with their face
  outlined (as whole photos or face close-ups), lets you fix mistakes by dragging, offers possible
  matches to confirm, and shows the least alike faces first to find wrong ones. **To check** lists
  the faces that may be someone else (a sister, a cousin) for you to take out or confirm, and
  **Find more** finds unnamed faces that clearly match someone you named, for you to check before
  they are added (with Undo). Search suggests names and keywords as you type, and finds names with or
  without accents. **Faces** (F) on the open photo outlines
  each face with its name; click one to name it or correct it. Finding faces can be paused. Names go
  into the photos' `.dvlp` files; face fingerprints stay on your computer.
- **Shared library:** **Share this library…** lets several computers (PCs and Macs) use one
  library's people, names, keywords and search; changes show on the others within seconds, and
  nothing one computer does overwrites another's. Share a `Photos` folder with a folder per year
  in one go: the other computer adds `Photos` and gets every year, also ones added later.
- **Move to…:** move a folder to another drive or a file server safely: every file is copied and
  checked before the original goes, a stopped move continues where it left off, and the
  library follows the folder.
- **Filmstrip** with ratings, sorting and filtering, a photo's saved versions grouped with it,
  **histogram and scopes**, **before/after split** (against the original or any saved version),
  and clipping warnings.
- **Quick rating:** pick photos (or right-click a folder), choose the checks that matter (in focus, well
  exposed, eyes open, best of the burst, nobody cut off) and how strict, and each check a photo
  passes adds one star on top of your own (5 at most), shown in teal. Each check counts once per
  photo, and Undo or **Remove Quick rating stars** takes off only those stars. It runs in the
  background and moves to the top bar while you keep working; with Develop server, the phone can
  ask for it too. Stars never get a fixed meaning: what they mean is up to you.

  ![The Quick rating window](docs/images/quick-rating.png)
- **Settings** (the gear, or Ctrl+, / Cmd+,): how the photo is drawn while you drag a slider
  (Automatic stays full size unless your computer can't keep up), the size of buttons and text,
  **Show photo info** (key I), the space thumbnails use, opening raws on a Develop server's
  working copy, where the AI tools run, and how many processor threads background work uses
  (Automatic measures what each drive keeps up with).
- **Background work on every thread:** thumbnails, previews, capture dates and the library's
  first reading spread over the computer's processor threads, below the window's priority, so
  a big library is read sooner and editing stays smooth. Work suited to the graphics card stays
  there.
- **Opens at once from Develop server:** with the library on a file server that runs Develop
  server, a raw opens right away on the server's small working copy, with its edit, and the
  full raw takes its place when it has been read. The copy shows sharpening, noise reduction and
  Presence about as strong as the raw will. Thumbnails come from the server first too, many
  at a time.
- **One list with Develop server:** photos and edits that come from a phone or another computer are found
  in a library search within about half a minute, and the server needn't read again what your computer
  has read.
- **HEIC photos on a file server that can't open them:** your computers make small pictures of them for
  Develop server, so phones get thumbnails.
- **Your phone without a file server:** turn on Develop server on this computer in Settings, **Phones**. It is
  off until you do. Close Develop and an icon stays by the clock so your phones still reach your
  photos; you choose whether the window closes, freeing its memory, or only hides.
- **Away from home:** any VPN into your home network reaches Develop server. For those without one,
  Tailscale comes with the server, off until you turn it on.
- **Send photos to Develop server:** copies of photos on this computer go into one folder or straight into your
  library there, in folders made by your own rule (year and month, for example). Nothing there is changed or replaced.
- **Develop server's page:** in a browser at home, see how the phone copies are doing, what arrived
  last and your folders, pair a phone, pause a computer, and choose what the server does itself. A
  photo that can't be prepared is listed and skipped, and the others continue. See the [setup notes](server/docker/SETUP.md).
- **Copy and paste settings:** Ctrl+C / Ctrl+V (Cmd on a Mac), or right-click a photo.
  Paste onto the open photo or onto every selected photo in the filmstrip.
- **Network browsing:** the folder tree has a **Network** entry listing the computers and
  NAS boxes on your network and the folders they share; add one by address
  (`\\computer\share` on Windows, `smb://computer/share` on macOS). Windows asks for a
  password when a computer needs one; on macOS, shares are mounted through Finder and
  your Keychain. Big network folders open at once. A large library on a network drive works best
  over a cable: over Wi-Fi it works, but reading it and finding faces are much slower.
- **Non-destructive:** edits are saved in a small `.dvlp` sidecar file next to each photo;
  the original is never changed. Changes made by another program (an AI assistant, or a
  second copy of Develop) show at once in the open folder, and Undo goes back. Photos added or
  removed outside Develop show up or go away in the filmstrip by themselves. An edit file Develop
  can't read (damaged, or from a newer version) is kept, never replaced.
- **Delete** (right-click, or the Delete key) moves photos to the Recycle Bin or Trash after
  asking, with their edits, so they can always be put back.
- **Export** to JPEG, PNG or TIFF, with resizing and metadata options, one photo or a
  batch (right-click a photo, or select several, also on a person's page), with a progress bar and **Show in folder**
  when it is done.
- **Convert to DNG:** choose **DNG (original raw)** as the format in the Export dialog, or
  right-click raw photos and choose **Convert to DNG…**, to save the
  original raw data in the open DNG format, losslessly compressed (optionally with the
  original raw file embedded inside it). Develop writes the DNG itself, with the camera and
  lens details, the camera's baseline exposure (including Fujifilm DR200 / DR400
  compensation), and, for cameras whose lenses are designed to be corrected in software (Nikon Z,
  Panasonic, Olympus / OM System, Fujifilm), that distortion and color-fringe correction as a
  standard DNG lens-correction instruction, so other DNG readers correct it too. The correction
  comes from the Lensfun lens profile rather than the camera maker's own data, so it is close
  to, not identical with, theirs. Develop's edits come along in a `.dvlp` file beside each
  DNG, so Develop reopens it as you left it; other applications open the DNG unedited.

## AI assistants (MCP)

Develop includes an [MCP](https://modelcontextprotocol.io) server, so any AI assistant that
speaks MCP (Claude, Gemini, ChatGPT-based tools, local models in LM Studio, Cursor, VS Code
Copilot, Codex, Continue and others) can help with your photos: list a folder, read and change
edits, apply presets, rate, save and restore versions, look at a rendered preview or measure it with numbers (for AIs that cannot see images), export,
convert to DNG, search your library (by keyword, person or description) and add keywords. Develop also does the arithmetic-heavy jobs itself, so even small local
models handle a whole shoot quickly: **Quick rating** (one star on top for each check a photo passes, such as focus and best of the
burst), **measure focus** at full size, and **set white balance automatically** (from skin or
neutral areas). Renders for the assistant happen without opening a window. It works with the photos' `.dvlp` files exactly as the app does and never
changes the original raw files. Each request to an AI is saved as one clearly labeled version
per photo (`AI · ...`), your edit is kept first (`Before AI · ...`), and versions you made can
never be changed or removed through MCP.

- `develop --mcp` for AI apps on your computer (they start it themselves).
- `develop --mcp-http <port>` for AI services that connect over the network: listens on this
  computer only and requires an access token.

**[docs/MCP.md](docs/MCP.md)** has the setup for each AI app, every tool and setting, good
practice, privacy notes and troubleshooting. **[docs/develop-skill](docs/develop-skill/SKILL.md)**
is a ready-made guide to give your assistant (as a Claude skill, custom instructions, a system
prompt or an `AGENTS.md`) so it edits carefully: saving versions first, previewing before
batch changes, and asking before exporting.

## Cameras

**Tested most:** Sony, Nikon, Canon, Panasonic and Fujifilm.

**Supported, tested less:** every other camera the decoder reads, including
Olympus / OM System, Pentax, Leica, Samsung, Hasselblad, Phase One, Sigma, Kodak, Minolta,
Epson and DNG files from phones and other software. These open and edit normally, with
Develop's general color correction, or, for DNG files from phones and drones, the camera's
own color data (camera profiles installed on the computer can be picked
too), but the same slider value may look a little different, and the
starting exposure may differ slightly.

## Install

Download the installer for your system from the
[Releases](../../releases) page:

- **Windows:** `develop_x.y.z_x64-setup.exe`. Run it and choose who will use Develop: just you
  (no administrator rights needed) or everyone on the computer (an administrator has to approve).
- **macOS (Apple silicon, macOS 13.4 or later):** `Develop_x.y.z_aarch64.dmg`. See
  [Installing on macOS](#installing-on-macos) below.

### Installing on macOS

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

```bash
xattr -cr /Applications/Develop.app
```

Then open the app again.

**If it bounces in the Dock and quits immediately,** re-sign it locally and try again:

```bash
codesign --force --deep --sign - /Applications/Develop.app
```

### If Develop stops responding

When the window stops responding for more than a few seconds, Develop notes what it was doing
in `freeze.log` in its settings folder (`%APPDATA%\Develop` on Windows,
`~/Library/Application Support/Develop` on a Mac). Please attach that file to a bug report,
with what you were doing at the time.

## Building from source

Requires [Rust](https://rustup.rs/) (stable), [CMake](https://cmake.org/) and, on Windows, the Clang tools of
Visual Studio (they build the encoder for the small copies phones use).

```bash
cargo build --release
```

The program is `target/release/develop` (`develop.exe` on Windows).

**Develop server**, for running it on this computer, is a program of its own that Develop looks for beside
itself. Without it Develop works, and only Settings, **Phones** can't turn the server on.

```bash
cargo build --release -p develop-server
```

**AI noise reduction** uses the two RawNIND model files in `models/`, which come with the
repository, so a fresh clone has AI denoise for every supported format. The model for **Remove** comes with it too. **Face recognition**
(SFace) and **image understanding** (CLIP) need three larger model files that are not in the
repository: download them into `models/` as described in [models/README.md](models/README.md),
which also says where every model comes from and its license. Without them, Develop works but
has no People, suggestions or search by description.

**Installers** are built with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager):

```bash
cargo install cargo-packager --locked
```

```bash
cargo packager --release
```

This makes an NSIS installer on Windows and a `.dmg` on macOS, in `dist/`. Pushing a tag such as `v0.3.3` builds both on GitHub Actions and attaches them to a release.
Releases follow [RELEASING.md](RELEASING.md); every release must update all the documentation
first, and the release workflow checks it.

## License

Copyright (C) 2026 Miguel Olfindo

Develop is free software: you can redistribute it and/or modify it under the terms of
the GNU General Public License as published by the Free Software Foundation, either
version 3 of the License, or (at your option) any later version. It is distributed in the
hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty
of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE) for the
full text.

## Credits

- Raw decoding: [rawler](https://github.com/dnglab/dnglab) (LGPL-2.1).
- Sony embedded lens corrections are read the way
  [darktable](https://github.com/darktable-org/darktable) reads them.
- `patches/objc2` and `patches/objc2-0.3`: modified copies of
  [objc2](https://github.com/madsmtm/objc2), MIT license (see the `LICENSE-MIT` file in
  each).
- `patches/cmake`: a modified copy of [cmake](https://github.com/rust-lang/cmake-rs), MIT or
  Apache-2.0 license (see the files in it).
- Making the small copies of raws that phones edit: [libjxl](https://github.com/libjxl/libjxl)
  (BSD-3-Clause), through [jpegxl-rs](https://github.com/inflation/jpegxl-rs) (GPL-3.0); opening them: [jxl-oxide](https://github.com/tirr-c/jxl-oxide) (MIT or
  Apache-2.0).
- Reading and writing pictures: [image](https://github.com/image-rs/image) (MIT or Apache-2.0).
- Comparing names without their accents:
  [unicode-normalization](https://github.com/unicode-rs/unicode-normalization) (MIT or Apache-2.0).
- The library list's file: [SQLite](https://www.sqlite.org) (public domain), through
  [rusqlite](https://github.com/rusqlite/rusqlite) (MIT).
- Lens profiles: the [Lensfun](https://github.com/lensfun/lensfun) database, CC BY-SA
  3.0 (see `lensfun/README.md`).
- AI noise reduction model: RawNIND (Brummer & De Vleeschouwer), GPL-3.0, as packaged
  by [darktable-ai](https://github.com/darktable-org/darktable-ai).
- Remove's fill model: Develop's own, GPL-3.0 like the rest of the program (see `models/README.md`).
- Face detector: YuNet (Shiqi Yu and others), MIT, from
  [opencv_zoo](https://github.com/opencv/opencv_zoo) (see `models/LICENSE-YuNet.txt`).
- Face recognition: SFace (Yaoyao Zhong and others), Apache-2.0, from
  [opencv_zoo](https://github.com/opencv/opencv_zoo) (see `models/LICENSE-SFace.txt`).
- Face points for Quick rating's Eyes open: MediaPipe Face Mesh V2 (Google), Apache-2.0, as
  converted to ONNX by
  [fernandotonon/QtMeshEditor-facemesh-onnx](https://huggingface.co/fernandotonon/QtMeshEditor-facemesh-onnx)
  (see `models/LICENSE-FaceMesh.txt`).
- Image understanding for keywords and search: CLIP ViT-B/32 (OpenAI), MIT, as converted by
  [Xenova/clip-vit-base-patch32](https://huggingface.co/Xenova/clip-vit-base-patch32) (see
  `models/LICENSE-CLIP.txt`).
- User interface: [egui / eframe](https://github.com/emilk/egui); GPU:
  [wgpu](https://github.com/gfx-rs/wgpu); ONNX inference:
  [ort](https://github.com/pykeio/ort), and on the server
  [tract](https://github.com/sonos/tract) (MIT or Apache-2.0).
- In the phone apps: [UniFFI](https://github.com/mozilla/uniffi-rs) (MPL-2.0); on Android also
  [Java Native Access](https://github.com/java-native-access/jna) (Apache-2.0),
  [Android Jetpack](https://developer.android.com/jetpack/androidx) with Compose,
  [Kotlin](https://github.com/JetBrains/kotlin),
  [kotlinx.coroutines](https://github.com/Kotlin/kotlinx.coroutines),
  [Guava](https://github.com/google/guava)'s ListenableFuture and
  [JSpecify](https://github.com/jspecify/jspecify) (all Apache-2.0).
- The rest of the open-source software inside, with licenses, is listed in
  [core/src/parts.txt](core/src/parts.txt) and in Develop under Settings > About.
- Develop's own color profiles: derived from camera measurements by Weta Digital, Physlight
  (Winquist and Thurston, 2022), Apache-2.0, <https://doi.org/10.5281/zenodo.6590768>. The
  measurements were converted into color profiles (see `profiles/README.md` and
  `profiles/LICENSE-Physlight.txt`).
- DNG: This product includes DNG technology under license by Adobe.
- Other makers' camera profiles are not included; Develop reads them only if they are
  already installed on the computer.
