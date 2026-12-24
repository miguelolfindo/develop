# .dvlp version 2 (proposal)

Status: the desktop reads it from this change. Nothing writes it by default yet.

## Why

The `settings` line is one row of 55 values in a fixed order. Every new setting goes at the
end, nothing can be left out, and a reader has to count fields to find one. Version 2 names
each setting, and adds room for where an edit came from, what was done to it, and imported
values Develop can't apply yet.

## The lines

```
Develop settings	1
settings	<the 55 positional fields, as today>
named	v=2	base=<check>	temp=5200	exposure=0.7	contrast=1	...	shadow_fade=60
source	import	DSC01234.xmp
history	1766300000	Develop 0.6.2 Windows	Imported settings
lr	Texture=12	GrainAmount=20
```

- `named`: `key=value`, tab-separated. A value is exactly what that setting's field holds in
  the `settings` line; settings that take several fields (`crop`, `sharpen`, `lens`, `noise`)
  join them with commas. The keys and their fields are the `NAMED` table in
  `core/src/dvlp.rs`. Missing keys keep their starting values. Keys a reader doesn't know
  are kept and written back.
- `base`: a check of the `settings` line the `named` line was written with (FNV-1a 64-bit of
  the fields after `settings<TAB>`, as 16 hex digits). If the `settings` line no longer
  matches, an app that doesn't know `named` lines changed the edit, and the `settings` line
  wins.
- `source`: a kind (`preset`, `import`, `copy`, `auto`) and a name.
- `history`: seconds since 1970, the app (`Develop 0.6.2 Windows`, `Develop mobile Android`),
  and what was done, in a few words. One line each, oldest first.
- `lr`: imported values not applied yet, by the names they came with.

One older line has a meaning worth stating: `rating<TAB>0`, written by a phone, says someone took
the stars off, and the computer takes them off too. A file with no `rating` line says nothing about
stars, and the computer keeps its own.

- `rated<TAB><time><TAB><stars>`: when a person gave the photo its stars (seconds since 1970, by the
  server's clock where the device knows it) and how many that was. It counts only while the number is
  the same as in the `rating` line: another number there means an app that doesn't know this line
  changed the stars since, and there is no time. When two files of one photo both have a time, the
  newest stars count. Where one has none, the older rule stands: what the phone's edit says is taken.
  Stars that Quick rating adds don't change the time, or have time 0 when no one had given any, so
  they never count as newer than a person's.

A file with another header, or whose own edit can't be read, is never written over: the server tells
the phone so (409, with the reason in words), and a phone edit for it waits on the computer until the
file can be read. An edit made on the computer itself is saved in a new file, after the old one is
renamed `<photo>.dvlp.unreadable`.

All four are kept as they are by apps that don't know them (unknown lines are already kept).

## Steps

1. Now: every app reads `named`, `source`, `history`, `lr`, and the header
   `Develop settings<TAB>2`. The desktop writes nothing new unless `DEVELOP_DVLP_NAMED=1` is
   set (for testing).
2. Once both phones read it: the desktop writes a `named` line beside `settings` (header
   stays 1, so older copies of Develop still open the edit).
3. Before the `settings` line can go: the server can turn away an app that is too old. The app
   sends its version with each request, the server knows the oldest version that can save
   safely, and an older app (or one that sends no version) is told "please update" instead of
   being allowed to save. It can still look at photos. Both phone apps show that message, and
   the phone keeps the unsaved edit. Neither the server nor the phone apps do this yet.
4. Only once step 3 has been out long enough, and no older reader matters: header 2, `named`
   only, no `settings` line. Version lines (`version`) get the same treatment, as
   `version_named`. Until then the `settings` line stays in every file: without it, an older
   app opens an edited photo as if it had no edits, and saving from there can damage the file.

## What the phones need to change, in step

- Accept the header `Develop settings<TAB>2` wherever they check for `...<TAB>1`.
- Read `named` (with the `base` rule above) and prefer it when it stands.
- Keep `named`, `source`, `history` and `lr` lines when they rewrite a file (they already keep
  lines they don't know, if they follow the desktop).
- Use the same key names and the same check, so all three apps agree.
