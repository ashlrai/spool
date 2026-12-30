"""Everything the app's pages are made of has to be in the archive that a release is built from.

The fonts were not, so the installed app was drawn with the letters of the system. The companion's
page was not either, so no system could build the app.

It also may not get too large, which only the first try of a release would tell.
"""

from collections import Counter
from pathlib import Path
import os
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

sizes = Counter()
for folder, inside, names in os.walk(ROOT):
    inside[:] = [name for name in inside if name[0] != "." and name not in ("target", "node_modules", "dist")]
    for name in names:
        file = Path(folder, name)
        path = file.relative_to(ROOT).as_posix()
        if SourceBuild.sends(path):
            sizes[path] = file.stat().st_size
used = 100 * sum(sizes.values()) / SourceBuild.SENT
if used > 95:
    sys.exit(f"The archive has {used:.1f}% of what an installed Spool can read, and beyond that nobody can make "
             "a release. Make files smaller, or leave out what no build needs in release/source_build.py. "
             "The largest:\n" + "\n".join(f"{size:>9,} {path}" for path, size in sizes.most_common(12)))
print(f"All {len(files)} files are in the archive, and it is {used:.0f}% full.")
