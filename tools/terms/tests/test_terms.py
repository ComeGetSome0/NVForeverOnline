"""The old online terminology check (tools/terms/terms.py, online stage 9): its matcher,
its allowlist and the repository itself."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import terms  # noqa: E402


class Matcher(unittest.TestCase):
    def test_the_old_names_are_found(self):
        for text in ["coop", "co-op", "Co-op", "CO-OP", "co_op", "NVF_COOP_TEST", "coop-token.txt",
                     "CoopError", "NVFCoopHealingHands", "PipBoyLiveInCoop", "nvforever-coop.exe",
                     "a_co_op_session", "fnvtool coop quests", "magic NVCO", "coops"]:
            with self.subTest(text=text):
                self.assertTrue(terms.old_words(text), text)

    def test_other_words_are_not(self):
        for text in ["Cooper", "cooperative", "co-operate", "scoop", "Coopers", "online",
                     "NVCOMP", "NVFO", "hoop", "cooperation"]:
            with self.subTest(text=text):
                self.assertFalse(terms.old_words(text), text)


class Allowlist(unittest.TestCase):
    ALLOW = [
        terms.Allow("docs/handoff/**", "history"),
        terms.Allow("src/migrate.rs", "the conversion", lines=r"OLD_"),
    ]

    def test_a_whole_file_or_only_its_matching_lines(self):
        self.assertEqual(terms.scan_file("docs/handoff/a.md", b"the coop branch\n", self.ALLOW), [])
        found = terms.scan_file("src/migrate.rs", b'const OLD_KEY: &str = "coop";\nlet coop = 1;\n', self.ALLOW)
        self.assertEqual(found, ["src/migrate.rs:2: let coop = 1;"])

    def test_a_files_name_counts(self):
        self.assertEqual(terms.scan_file("docs/coop-notes.md", b"nothing\n", self.ALLOW), ["docs/coop-notes.md: the file's name"])

    def test_binary_files_are_checked_by_name_only(self):
        self.assertEqual(terms.scan_file("a.bin", b"\0coop", self.ALLOW), [])

    def test_globs(self):
        self.assertTrue(terms.glob_regex("docs/handoff/**").match("docs/handoff/archive/x.md"))
        self.assertTrue(terms.glob_regex("**/LICENSE*").match("LICENSE-MIT"))
        self.assertFalse(terms.glob_regex("docs/*.md").match("docs/a/b.md"))

    def test_every_entry_says_why(self):
        for a in terms.ALLOW:
            self.assertTrue(a.reason.strip(), a.glob)


class Repository(unittest.TestCase):
    def test_no_old_online_terminology(self):
        found = terms.scan()
        self.assertEqual(found, [], "\n".join(found[:40]))


if __name__ == "__main__":
    unittest.main()
