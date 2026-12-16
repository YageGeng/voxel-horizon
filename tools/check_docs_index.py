"""Check the spec and plan status tables against the files they describe."""

import re
from collections import Counter
from pathlib import Path

STATUSES = {"现行", "部分现行", "已被取代", "已废弃", "历史"}


def check_index(root: Path) -> None:
    """Reject missing, duplicate or stale entries and unsupported status labels."""
    files = {
        path.relative_to(root).as_posix()
        for folder in ("specs", "plans")
        for path in (root / folder).rglob("*")
        if path.is_file()
    }
    counts = Counter()
    errors = []
    section = None
    in_table = False
    for line in (root / "README.md").read_text(encoding="utf-8").splitlines():
        # Only rows in the two status tables count. Notes can name several successors.
        if line.startswith("## "):
            section = re.search(r"\b(specs|plans)\b", line)
        if not line.startswith("|"):
            in_table = False
            continue
        if re.match(r"^\|\s*文档\s*\|\s*状态\s*\|", line):
            in_table = True
        row = re.match(r"^\|\s*`((?:specs|plans)/[^`]+)`\s*\|([^|]*)\|(.*)$", line)
        if not row:
            continue
        name, status, note = (cell.strip() for cell in row.groups())
        if not in_table or not section or section[1] != name.split("/", 1)[0]:
            errors.append(f"Outside the expected status table: {name}")
            continue
        counts[name] += 1
        if status not in STATUSES:
            errors.append(f"Invalid status {status!r} for {name}")
        if status in {"部分现行", "已被取代", "已废弃"} and not note.strip("| "):
            errors.append(f"Missing supersession note for {name}")
    errors.extend(f"Missing row for {name}" for name in sorted(files - counts.keys()))
    for name, count in sorted(counts.items()):
        if name not in files:
            errors.append(f"Missing file for {name}")
        if count != 1:
            errors.append(f"Found {count} rows for {name}")
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Verified {len(files)} spec and plan entries")


if __name__ == "__main__":
    check_index(Path(__file__).resolve().parents[1] / "docs/superpowers")
