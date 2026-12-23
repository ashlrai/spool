"""Every file of the brand is what draw.py draws."""
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import draw  # noqa: E402

NATIVE = draw.DESKTOP / "src-tauri"


class DrawTests(unittest.TestCase):
    def test_every_file_is_what_the_script_draws(self):
        self.assertEqual([str(path) for path in draw.stale()], [], "Run python3 brand/draw.py")

    def test_a_changed_drawing_or_a_changed_picture_is_found(self):
        icon = draw.ICONS / "icon.icns"
        with patch.object(draw, "app_icon", lambda size, grid=False: f"<svg>{size}</svg>"):
            self.assertIn(icon, draw.stale())
        with tempfile.TemporaryDirectory() as temp:
            copy = Path(temp) / "icon.icns"
            drawings = {copy: draw.pictures()[icon]}
            with patch.object(draw, "pictures", lambda: drawings), patch.object(draw, "texts", dict):
                self.assertEqual(draw.stale(), [copy])
                shutil.copyfile(icon, copy)
                self.assertEqual(draw.stale(), [])
                body = bytearray(copy.read_bytes())
                body[body.index(b"IDAT") + 40] ^= 1
                copy.write_bytes(body)
                self.assertEqual(draw.stale(), [copy])

    def test_macos_gets_layers_and_an_icon_in_its_own_shape(self):
        # A tile of another shape, or with other margins, gets a gray plate from macOS 26.
        icons = json.loads((NATIVE / "tauri.macos.conf.json").read_bytes())["bundle"]["icon"]
        self.assertEqual(icons, ["icons/icon.icns", "icons/Spool.icon"])
        layers = json.loads((draw.ICONS / "Spool.icon/icon.json").read_bytes())
        names = {layer["image-name"] for group in layers["groups"] for layer in group["layers"]}
        self.assertEqual(names, {path.name for path in (draw.ICONS / "Spool.icon/Assets").iterdir()})
        self.assertIn(f'd="{draw.tile(100, 100, 824)}"', draw.app_icon(1024, grid=True))

    def test_a_few_pixels_show_one_thread(self):
        self.assertIn(draw.FRONT, draw.app_icon(48))
        self.assertNotIn(draw.FRONT, draw.app_icon(32))


if __name__ == "__main__":
    unittest.main()
