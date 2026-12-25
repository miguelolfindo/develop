"""Lists the open-source software that Develop, its server and its phone library are built from, with
licences and pages, for the About pages: writes core/src/parts.txt (see core/src/credits.rs).
Run it from the project's folder before a release, and whenever a dependency was added or removed."""

import pathlib, re, subprocess

BUILDS = [
    ("c", ["develop", "develop-server"], ["x86_64-pc-windows-msvc", "aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]),
    ("a", ["develop-phones"], ["aarch64-linux-android"]),
    ("i", ["develop-phones"], ["aarch64-apple-ios"]),
]
parts = {}
for letter, packages, targets in BUILDS:
    for target in targets:
        # What is in the finished program: without what only helps to build it.
        command = ["cargo", "tree", "--locked", "--prefix", "none", "--no-dedupe", "-e", "normal,no-proc-macro", "-f", "{p}|{l}|{r}", "--target", target]
        for p in packages:
            command += ["-p", p]
        for line in subprocess.run(command, check=True, capture_output=True, text=True, encoding="utf-8").stdout.splitlines():
            if "|" not in line:
                continue
            package, licence, page = line.replace(" (*)", "").split("|")
            name = package.split(" ")[0]
            if name.startswith("develop"):
                continue
            page = re.sub(r"(\.git)?/?$", "", page.replace("http://", "https://").split("/tree/")[0]) or f"https://crates.io/crates/{name}"
            licence = licence.replace(" / ", " or ").replace("/", " or ").replace(" OR ", " or ").replace(" AND ", " and ").replace(" WITH ", " with ")
            parts.setdefault((page, licence), {}).setdefault(name, set()).add(letter)
# One line for each page and licence, and set of devices.
lines = []
for (page, licence), names in parts.items():
    groups = {}
    for name, on in names.items():
        groups.setdefault("".join(sorted(on)), []).append(name)
    for on, some in groups.items():
        lines.append(f"{', '.join(sorted(some))}|{licence}|{page}|{on}")
out = pathlib.Path(__file__).parent.parent / "core/src/parts.txt"
out.write_text("\n".join(sorted(lines, key=str.lower)) + "\n", encoding="utf-8", newline="\n")
print(len(lines), "lines in", out)
