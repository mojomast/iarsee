"""Check the Renaissance roadmap with python -I -S -B scripts/test_renaissance_roadmap.py."""

from graphlib import CycleError, TopologicalSorter
from pathlib import Path
import re
import unittest


DOCS = Path(__file__).resolve().parents[1] / "docs"
COUNTS = {17: 20, 18: 25, 19: 20, 20: 20, 21: 20, 22: 20, 23: 25, 24: 18, 25: 24, 26: 25}
EXPECTED = {f"C{chapter}.{number:02d}" for chapter, count in COUNTS.items()
            for number in range(1, count + 1)}
REFERENCE = re.compile(r"\b[Cc]\d+\.\d+\w*")
RANGE = re.compile(r"\b(C\d{2})\.(\d{2})[–-](\d{2})\b")


def expand(match):
    chapter, first, last = match.groups()
    if int(last) < int(first):
        raise ValueError(f"Reversed dependency range: {match[0]}")
    return ", ".join(f"{chapter}.{n:02d}" for n in range(int(first), int(last) + 1))


def validate(documents, expected):
    locations = {}
    graph = {}
    references = {}
    for filename, text in documents.items():
        header = None
        for number, line in enumerate(text.splitlines(), 1):
            where = f"{filename}:{number}"
            for ref in REFERENCE.findall(line):
                references.setdefault(ref, where)
            if not line.strip().startswith("|"):
                header = None
                continue
            row = line.strip()[1:].removesuffix("|")
            cells = [cell.strip() for cell in re.split(r"(?<!\\)\|", row)]
            if header is None:
                header = cells
                if not re.match(r"^[Cc]\d", cells[0]):
                    continue
                raise ValueError(f"{where}: task without table header")
            if all(re.fullmatch(r":?-+:?", cell) for cell in cells):
                continue
            # Ignore unrelated tables (media candidates, extensions, overview).
            if not re.match(r"^[Cc]\d", cells[0]) and len(header) not in (5, 6):
                continue
            if len(cells) != len(header) or len(cells) not in (5, 6) or not all(cells):
                raise ValueError(f"{where}: expected {len(header)} nonempty task fields: {line}")
            task = cells[0]
            if task not in expected:
                raise ValueError(f"{where}: unexpected task ID {task}")
            if task in locations:
                raise ValueError(f"{where}: duplicate {task}, first at {locations[task]}")
            locations[task] = where
            # Both layouts end in dependencies, acceptance and verification.
            # Named prerequisites without task IDs do not create graph edges.
            dependency = next((i for i, label in enumerate(header)
                               if label.casefold().startswith(("dep", "prereq"))), -3)
            graph[task] = REFERENCE.findall(RANGE.sub(expand, cells[dependency]))
            for ref in graph[task]:
                references.setdefault(ref, where)

    missing = expected - graph.keys()
    unknown = references.keys() - graph.keys()
    if missing or unknown:
        unresolved = [f"{ref} at {references[ref]}" for ref in sorted(unknown)]
        raise ValueError(f"Missing IDs: {sorted(missing)}; unresolved references: {unresolved}")
    try:
        tuple(TopologicalSorter(graph).static_order())
    except CycleError as error:
        raise ValueError("Dependency cycle: " + " -> ".join(error.args[1])) from error
    return graph


class RoadmapTests(unittest.TestCase):
    def test_complete_roadmap(self):
        documents = {path.name: path.read_text(encoding="utf-8")
                     for path in sorted(DOCS.glob("renaissance-*.md"))}
        documents["renaissance.md"] = (DOCS / "renaissance.md").read_text(encoding="utf-8")
        self.assertEqual(len(validate(documents, EXPECTED)), 217)

    def setUp(self):
        self.expected = {"C17.01", "C20.01"}
        self.documents = {
            "one.md": "| Task | Feature | Prerequisites | Criteria | Test |\n"
                      "| --- | --- | --- | --- | --- |\n"
                      "| C17.01 | Start | Local settings | Compare C20.01 | Replay |\n",
            "two.md": "| ID | State | Capability | Depends on | Acceptance | Verification |\n"
                      "| --- | --- | --- | --- | --- | --- |\n"
                      "| C20.01 | QUEUED | Stop | C17.01, consent | Close | Inspect |\n",
        }

    def test_only_dependencies_create_edges(self):
        self.assertEqual(validate(self.documents, self.expected),
                         {"C17.01": [], "C20.01": ["C17.01"]})

    def test_dependency_ranges(self):
        self.assertEqual(RANGE.sub(expand, "C21.05–07"), "C21.05, C21.06, C21.07")
        for value, reason in (("C17.01–02", "unresolved"), ("C17.02-01", "Reversed")):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, reason):
                validate({**self.documents, "two.md": self.documents["two.md"].replace("C17.01", value)},
                         self.expected)

    def test_invalid_rows_and_references(self):
        for old, new, reason in (
            ("Start", " ", "nonempty"), ("Start |", "", "nonempty"),
            ("C17.01", "C17.02", "unexpected"), ("Compare C20.01", "See C27.01", "unresolved"),
            ("Local settings", "C17.01", "cycle"), ("Local settings", "C20.01", "cycle"),
            ("Local settings", "C17.02", "unresolved"),
        ):
            with self.subTest(new=new), self.assertRaisesRegex(ValueError, reason):
                validate({**self.documents, "one.md": self.documents["one.md"].replace(old, new)},
                         self.expected)

    def test_missing_and_duplicate_tasks(self):
        with self.assertRaisesRegex(ValueError, "Missing IDs.*C20.01"):
            validate({"one.md": self.documents["one.md"]}, self.expected)
        with self.assertRaisesRegex(ValueError, "duplicate C17.01"):
            validate({**self.documents, "copy.md": self.documents["one.md"]}, self.expected)


if __name__ == "__main__":
    unittest.main()
