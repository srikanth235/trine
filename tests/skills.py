"""Check contributor skill discovery and local Markdown links without a model or a server."""

import re
from pathlib import Path

root = Path(__file__).resolve().parents[1]
skills = root / ".agents/skills"
index = (root / "AGENTS.md").read_text()
for alias, target in [("CLAUDE.md", "AGENTS.md"), (".claude/skills", ".agents/skills")]:
    link = root / alias
    if not link.is_symlink() or not link.samefile(root / target):
        raise SystemExit(f"{alias} must link to {target}")

guides = sorted(skills.glob("*/SKILL.md"))
if not guides:
    raise SystemExit("No contributor skills found")
for guide in guides:
    path = guide.relative_to(root)
    if f"]({path})" not in index:
        raise SystemExit(f"Missing link to {path} in AGENTS.md")
    name = guide.parent.name
    header = guide.read_text().split("---\n", 2)
    if len(header) != 3 or header[0] or f"name: {name}" not in header[1].splitlines():
        raise SystemExit(f"{path} needs frontmatter with name: {name}")
    if not re.search(r"^description: \S", header[1], re.MULTILINE):
        raise SystemExit(f"Missing description in {path}")

for page in [root / "AGENTS.md", root / "tests/skills.md", *skills.rglob("*.md")]:
    for url in re.findall(r"\]\(([^)]+)\)", page.read_text()):
        path = url.partition("#")[0]
        if path and "://" not in path and not (page.parent / path).exists():
            raise SystemExit(f"{page.relative_to(root)} links to missing {path}")
print(f"Checked {len(guides)} contributor skills and their local links")
