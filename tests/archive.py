"""Everything the app's pages are made of has to be in the archive that a release is built from.

The fonts were not, so the installed app was drawn with the letters of the system. The companion's
page was not either, so no system could build the app.
"""

from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "release"))
from source_build import SourceBuild  # noqa: E402

files = [f.relative_to(ROOT).as_posix() for at in ("src", "public") for f in (ROOT / "desktop" / at).rglob("*")
         if f.is_file() and f.name != ".DS_Store"]
files += [f.relative_to(ROOT).as_posix() for f in (ROOT / "desktop").glob("*.html")]
left = [name for name in files if not SourceBuild.allowed(name)]
if left or "desktop/src/fonts.css" not in files:
    sys.exit("The archive leaves these out. An installed Spool knows no other kinds of files, "
             "so give them one it knows, as desktop/src/fonts.css does:\n" + "\n".join(left))
print(f"All {len(files)} files are in the archive.")
