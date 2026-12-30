"""Writes the licences that the app shows, app/src/main/assets/licences.txt: of the Go modules that are in
libtailnet.so, of Go itself, and of the libraries in app/gradle.lockfile. Needs Go in PATH and the module cache.

  python android/tailnet/licences.py          run it after a dependency changed

It stops at a library whose licence it does not know, so that a new one is looked at by somebody.
"""
import json
import os
import pathlib
import re
import subprocess

here = pathlib.Path(__file__).resolve().parent
env = dict(os.environ, GOOS="android", GOARCH="arm64", CGO_ENABLED="1", GOWORK="off", GOFLAGS="-mod=readonly")


def go(*args):
    return subprocess.run(["go", *args], cwd=here, env=env, check=True, capture_output=True, text=True,
                          encoding="utf8").stdout


APACHE = re.compile(r"androidx\.|com\.google\.guava:listenablefuture|com\.google\.zxing:core|com\.squareup\.|"
                    r"org\.jetbrains|org\.jspecify:")
texts = {}


def add(name, text):
    texts.setdefault(text.replace("\r\n", "\n").strip(), []).append(name)


modules = {}
decoder = json.JSONDecoder()
listing = go("list", "-deps", "-json=Module", "-tags", (here / "tags.txt").read_text().strip(), ".")
while listing := listing.lstrip():
    package, end = decoder.raw_decode(listing)
    listing = listing[end:]
    module = package.get("Module")
    if module and not module.get("Main"):
        modules[module["Path"]] = module
root = pathlib.Path(go("env", "GOROOT").strip())
add("Go " + go("env", "GOVERSION").strip()[2:], (root / "LICENSE").read_text(encoding="utf8"))
apache = None
for path, module in sorted(modules.items()):
    files = [f for f in sorted(pathlib.Path(module["Dir"]).iterdir())
             if re.match(r"(LICEN[CS]E|COPYING|NOTICE|PATENTS)", f.name, re.I) and f.is_file()]
    if not any(re.match("LICEN|COPYING", f.name, re.I) for f in files):
        raise SystemExit(f"{path} has no licence")
    for file in files:
        text = file.read_text(encoding="utf8")
        add(f"{path} {module['Version']}", text)
        if path == "github.com/google/btree":
            apache = text
assert apache and "Apache License" in apache
for line in (here.parent / "app/gradle.lockfile").read_text().splitlines():
    if "releaseRuntimeClasspath" in line and not line.startswith("empty="):
        name = line.split("=")[0]
        if not APACHE.match(name):
            raise SystemExit(f"{name}: look at its licence and add it here")
        add(name, apache)
add("com.squareup.okhttp3:okhttp, the file publicsuffixes.gz",
    "Compiled from The Public Suffix List, https://publicsuffix.org/list/public_suffix_list.dat\n"
    "It is subject to the terms of the Mozilla Public License, v. 2.0: https://mozilla.org/MPL/2.0/")

parts = []
for text, names in sorted(texts.items(), key=lambda item: item[1][0].lower()):
    parts.append("\n".join(names) + "\n\n" + text)
out = here.parent / "app/src/main/assets/licences.txt"
out.write_text("\n\f\n".join(parts) + "\n", encoding="utf8", newline="\n")
print(len(texts), "licences,", len(modules), "Go modules,", out.stat().st_size, "bytes")
