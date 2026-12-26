import contextlib
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path

from PIL import Image

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import measure as m


class Measure(unittest.TestCase):
    def test_ink_table_says_na_for_a_missing_image(self):
        # Rule 1336: run.ps1 writes no gpu pass when there is no adapter, and `-Only` can leave sidebar-open out.
        # Only the software image at scale 1 is here; every other cell is n/a, and nothing crashes.
        with tempfile.TemporaryDirectory() as d:
            Image.new("RGB", (1000, 640), (20, 20, 20)).save(Path(d) / "sidebar-open-1-software.png")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                m.ink_table(Path(d))
        lines = out.getvalue().splitlines()
        gpu = [l for l in lines if l.startswith("gpu")]
        soft = [l for l in lines if l.startswith("software")]
        self.assertEqual(len(gpu), len(m.ICONS))
        self.assertTrue(all(l.split()[2:] == ["n/a"] * len(m.SCALES) for l in gpu), gpu)
        self.assertTrue(all(l.split()[2] == "none" and l.split()[3:] == ["n/a"] * 7 for l in soft), soft)

    def title(self, rows):
        """title_table over one image at scale 1 whose pixel row y has the grey level rows(y)."""
        with tempfile.TemporaryDirectory() as d:
            img = Image.new("RGB", (1000, 640))
            for y in range(640):
                img.paste((rows(y),) * 3, (0, y, 1000, y + 1))
            img.save(Path(d) / "sidebar-open-1-software.png")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                bad = m.title_table(Path(d), ["sidebar-open"])
        soft = next(l for l in out.getvalue().splitlines() if " software " in l)
        return bad, soft.split()[2]

    def test_title_table_reads_the_line_between_two_colours(self):
        # The row beside the sidebar and the page under it have two colours, with the line between them.
        self.assertEqual(self.title(lambda y: 13 if y < 36 else 39 if y == 36 else 23), (0, "1"))

    def test_title_table_fails_a_line_that_is_too_thick_or_blended(self):
        self.assertEqual(self.title(lambda y: 13 if y < 36 else 39 if y < 38 else 23), (1, "2!"))
        self.assertEqual(self.title(lambda y: 13 if y < 35 else (26, 39)[y - 35] if y < 37 else 23), (1, "2!"))


if __name__ == "__main__":
    unittest.main()
