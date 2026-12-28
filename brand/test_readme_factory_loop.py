"""The generated README illustration preserves its motion and still contracts."""
from pathlib import Path
import subprocess
import sys
import unittest
from xml.etree import ElementTree as ET

ROOT = Path(__file__).resolve().parent.parent
IMAGES = ROOT / "docs/images"
NS = "{http://www.w3.org/2000/svg}"


class ReadmeFactoryLoop(unittest.TestCase):
    def test_generated_assets_match_source(self):
        subprocess.run([sys.executable, str(ROOT / "brand/readme_factory_loop.py"), "--check"], check=True)

    def test_default_motion_stops_and_still_has_no_animation(self):
        for theme in ("", "-dark"):
            for mode in ("", "-teaser", "-still"):
                with self.subTest(theme=theme, mode=mode):
                    root = ET.parse(IMAGES / f"readme-factory-loop{mode}{theme}.svg").getroot()
                    animation = list(root.iter(NS + "animateTransform"))
                    if mode == "-still":
                        self.assertFalse(animation)
                    else:
                        self.assertEqual(len(animation), 11)
                        for item in animation:
                            if mode == "-teaser":
                                self.assertLessEqual(float(item.attrib["dur"].removesuffix("s")), 5)
                                self.assertEqual(item.attrib["fill"], "freeze")
                                self.assertNotIn("repeatCount", item.attrib)
                            else:
                                self.assertEqual(item.attrib["repeatCount"], "indefinite")
