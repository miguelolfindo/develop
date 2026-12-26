# develop-core

The part of Develop that every app shares, the phone apps included:

- the `.dvlp` edit file: reading and writing it, versions, and taking in an edit made on a phone
  (`src/dvlp.rs`, format in [docs/dvlp-v2.md](../docs/dvlp-v2.md));
- the settings an edit holds (`edit`, `tone`, `transform`, `crop`, `lens`, `spots`, `masks`);
- white balance (`src/color.rs`);
- the library list and its file: searching, counting, and the copy of Develop server's list
  that a phone or computer keeps (`src/library.rs`, `src/list_file.rs`, `src/phone_search.rs`);
- edits made on a phone while the server can't be reached, kept and sent later (`src/waiting.rs`);
- getting the photos a phone keeps offline: what to ask for, what went wrong and what to say (`src/offline.rs`);
- going on with changes that weren't saved when a phone closed the app (`src/unsaved.rs`);
- finding the server on the home network, and again when its address changed (`src/find_server.rs`);
- the time as the server has it (`src/clock.rs`).

Nothing here opens a raw file or draws. It is plain Rust but for SQLite, which is built in and needs a C
compiler. The engine (`../engine`) builds on it.

The phone apps get these calls in one library with the drawing, `../phones`; the steps below also make
one of `develop-core` alone. They call `src/phone.rs`. [UniFFI](https://mozilla.github.io/uniffi-rs) makes the Kotlin
and Swift files from it, so both phones get the same calls, and a mistake comes back as an
exception (Kotlin) or a thrown error (Swift).

## Building it for a phone

Run these in the project folder. The library goes to `target/<target>/phones/`, or to
`CARGO_TARGET_DIR` when that is set.

**Android** (64-bit ARM). Needs `rustup target add aarch64-linux-android` and an Android NDK. Set
`CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER` to the NDK's `aarch64-linux-android<API>-clang` (with
`.cmd` on Windows), where `<API>` is the app's lowest Android version or older. Set
`CC_aarch64_linux_android` to the same file, and `AR_aarch64_linux_android` to the NDK's `llvm-ar`.

```
cargo rustc -p develop-core --lib --crate-type cdylib --features phones --profile phones --target aarch64-linux-android
```

This makes `libdevelop_core.so`.

**iOS.** Needs a Mac, and `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`.

```
cargo rustc -p develop-core --lib --crate-type staticlib --features phones --profile phones --target aarch64-apple-ios
cargo rustc -p develop-core --lib --crate-type staticlib --features phones --profile phones --target aarch64-apple-ios-sim
```

Each makes a `libdevelop_core.a`; `xcodebuild -create-xcframework` packs the two together.

## Making the Kotlin and Swift files

Build the library for the computer you are on, then make the files from it (the library's name is
`develop_core.dll` on Windows, `libdevelop_core.dylib` on a Mac and `libdevelop_core.so` on Linux):

```
cargo rustc -p develop-core --lib --crate-type cdylib --features phones
cargo run -p develop-core --features bindgen --bin develop-bindgen -- generate --library target/debug/develop_core.dll --language kotlin --no-format --out-dir <folder>
cargo run -p develop-core --features bindgen --bin develop-bindgen -- generate --library target/debug/develop_core.dll --language swift --no-format --out-dir <folder>
```

Make the library and these files from the same version of the project; the app checks that they
match when it starts.
