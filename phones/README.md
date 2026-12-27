# develop-phones

Develop's drawing for the phone apps. It is the desktop's own engine (`../engine`: the same shader,
colour profiles, lens corrections, healing and masks) behind calls that
[UniFFI](https://mozilla.github.io/uniffi-rs) makes for Kotlin and Swift, so a photo looks the same
on every device. The edit file's calls (`../core`) are in this library too: an app needs only this one.

- `Drawing`: the phone's graphics. Make one when the app starts and keep it.
- `DrawnPhoto`: a photo opened from a raw's working copy (`open_working_copy`) or from the pixels of a
  JPEG, HEIC, PNG or TIFF (`open_picture`). `set_edits` takes the settings by name, `draw` gives the
  pixels for the screen; `draw_moving` does both in one, faster, for a slider being dragged (finish
  with the other two). The crop's limits and Upright are here as well.
- Heal: `add_spot` for a tap or a stroke (it chooses where to copy from), `touch` for what a
  finger is on, `move_spot` for a drag, `spot_outlines` to draw over the photo, and `spot_looks`,
  `change_spot` and `remove_spot`. Each takes the `spots` setting and gives the whole new one back.
- Auto: `auto_looks` for the looks to show, `put_look_on` to work one out for the open photo,
  `set_look_strength` and `take_look_off`. They are the computer's looks, worked out the same way.
  Faces are found with the model in `../models` (YuNet, MIT), which is built into the library. AI
  Denoise stays on the computer.
- Auto on several photos: `seems_edited` to count them from their edit files,
  `already_edited` for the question to ask, `is_edited` for one open photo, and
  `LookRun` for the run itself: which photo is next, which to leave alone, stopping and going on after
  the app was closed, and what to say at the end. The order of the calls is at the top of
  `../core/src/look_run.rs`.
- `GalleryEdits` (in develop-core): the edits of the phone's own photos, kept as `.dvlp` files in the app, and
  which photo each belongs to. The order of the calls is at the top of `core/src/gallery_edits.rs`.
- `picture_print`: what tells one picture from another, for `GalleryEdits`.
- `mask_list`, `add_mask`, `paint_begin`, `draw_area` and the calls around them: Dodge, Burn and masks, painted or
  drawn. The order of the calls is at the top of `phones/src/masks.rs`.
- `read_photo_details`: camera, lens and the time a photo was taken, read as on the computer, for the
  search of the phone's own photos. The app hands over a `PhotoFile` that reads parts of the file.

Phones open the server's working copies, so the library leaves out the engine's `raws` feature, which
is what opens camera raws, and with it the decoder rawler (LGPL-2.1). Keep it that way: an app whose
code isn't public can't simply include it. To check: `cargo tree -p develop-phones -e normal -i rawler`
finds nothing.

`src/lib.rs` says what each call does. AI Denoise and camera profiles installed on a computer stay on
the computer: a phone draws such a photo without them, as a computer that hasn't got them does.

## Building it

As in [../core/README.md](../core/README.md), with this package's name:

```
cargo rustc -p develop-phones --lib --crate-type cdylib --profile phones --target aarch64-linux-android
cargo rustc -p develop-phones --lib --crate-type staticlib --profile phones --target aarch64-apple-ios
```

The first makes `libdevelop_phones.so`, the second `libdevelop_phones.a`. For the Kotlin and Swift
files, build the library for the computer you are on and give it to the generator, which writes the
files of both `develop_phones` and `develop_core`:

```
cargo rustc -p develop-phones --lib --crate-type cdylib
cargo run -p develop-core --features bindgen --bin develop-bindgen -- generate --library target/debug/develop_phones.dll --language kotlin --no-format --out-dir <folder>
```

That is for Kotlin, on Windows. The library is `libdevelop_phones.dylib` on a Mac and
`libdevelop_phones.so` on Linux; `--language swift` makes the Swift files, which can all go in one
module of the app.

Rust writes the folders of the computer it runs on into a library's error messages. Leave them out of
an app you give to others: set `CARGO_ENCODED_RUSTFLAGS` to `--remap-path-prefix=<folder>=<name>` for
your `.cargo` folder and for this project's, with the character 0x1F between the two.

## Checking that devices draw alike

`examples/draw.rs` draws photos with edits through these calls and saves them, on a computer, a phone or
a simulator; compare the pictures it makes. Graphics chips round differently, so a few pixels at sharp
edges differ by several levels; the overall colour must not. `examples/compare.rs` compares a raw drawn
as the desktop does with its working copy drawn as a phone does. `examples/slide.rs` times a dragged
slider. `examples/looks.rs` puts each Auto look on a raw and on its working copy, and says how far
the two are apart.

## Lens profiles

The library carries the lens profiles of the [Lensfun](https://lensfun.github.io) project
(`../lensfun`, CC BY-SA 3.0). An app that uses it must credit them: "Lens profiles: the Lensfun
project, CC BY-SA 3.0".
