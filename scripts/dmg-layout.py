#!/usr/bin/env python3
"""Rewrites resources/dmg/DS_Store: how the disk image's window looks in the Finder.

Run by hand when the layout or the volume's name changes; the result is committed, so building
a release needs neither this script nor a Finder. Needs `pip install ds-store mac-alias` and
rsvg-convert.

    python3 scripts/dmg-layout.py
"""
import os
import subprocess
import tempfile

from ds_store import DSStore
from mac_alias import Alias

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "resources", "dmg")
VOLUME = "Baboon.sh"
WIDTH, HEIGHT = 660, 540
ICONS = {"Baboon.sh.app": (180, 165), "Applications": (480, 165), "Read Me First.txt": (330, 440)}


def run(*command):
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)


def main():
    with tempfile.TemporaryDirectory() as work:
        one, two = os.path.join(work, "one.png"), os.path.join(work, "two.png")
        svg = os.path.join(ROOT, "background.svg")
        run("rsvg-convert", "-o", one, svg)
        run("rsvg-convert", "-z", "2", "-o", two, svg)
        run("sips", "-s", "dpiWidth", "144", "-s", "dpiHeight", "144", two)
        picture = os.path.join(ROOT, "background.tiff")
        run("tiffutil", "-cathidpicheck", one, two, "-out", picture)

        # The picture is found through an alias, which has to be made on a volume of the name.
        stage, image = os.path.join(work, "stage"), os.path.join(work, "layout.dmg")
        os.makedirs(os.path.join(stage, ".background"))
        run("cp", picture, os.path.join(stage, ".background", "background.tiff"))
        run("hdiutil", "create", "-volname", VOLUME, "-srcfolder", stage, "-fs", "HFS+", "-format", "UDRW", "-quiet", image)
        mount = os.path.join("/Volumes", VOLUME)
        if os.path.exists(mount):
            raise SystemExit(f"{mount} is in use; eject it first")
        run("hdiutil", "attach", image, "-nobrowse", "-noautoopen", "-quiet")
        try:
            alias = Alias.for_file(os.path.join(mount, ".background", "background.tiff")).to_bytes()
        finally:
            run("hdiutil", "detach", mount, "-quiet")

    out = os.path.join(ROOT, "DS_Store")
    if os.path.exists(out):
        os.remove(out)
    with DSStore.open(out, "w+") as store:
        store["."]["bwsp"] = {
            "ShowStatusBar": False, "ShowToolbar": False, "ShowTabView": False, "ShowPathbar": False,
            "ShowSidebar": False, "ContainerShowSidebar": False, "PreviewPaneVisibility": False, "SidebarWidth": 0,
            "WindowBounds": f"{{{{200, 160}}, {{{WIDTH}, {HEIGHT + 28}}}}}",
        }
        store["."]["icvp"] = {
            "viewOptionsVersion": 1, "arrangeBy": "none", "iconSize": 112.0, "textSize": 13.0, "gridSpacing": 100.0,
            "gridOffsetX": 0.0, "gridOffsetY": 0.0, "labelOnBottom": True, "showIconPreview": True, "showItemInfo": False,
            "scrollPositionX": 0.0, "scrollPositionY": 0.0,
            "backgroundType": 2, "backgroundImageAlias": alias,
            "backgroundColorRed": 1.0, "backgroundColorGreen": 1.0, "backgroundColorBlue": 1.0,
        }
        store["."]["vSrn"] = ("long", 1)
        for name, place in ICONS.items():
            store[name]["Iloc"] = place
    print(f"wrote {os.path.relpath(out)}")


main()
