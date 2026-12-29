"""Write the long texts that the native CLI embeds: the agent guide and skill, per runtime, and the version.

    python blood/tools/extract_text.py
"""
from pathlib import Path

from agentcad import __version__, cli, guide
from agentcad.commands import instructions, skill

data = Path(__file__).resolve().parent.parent / "data" / "texts"
for runtime in ("build123d", "cadquery"):
    (data / f"instructions_{runtime}.md").write_text(instructions.instructions_block(runtime))
    (data / f"skill_{runtime}.md").write_text(skill._skill_content(runtime))
    (data / f"fingerprint_{runtime}.txt").write_text(guide.guide_fingerprint(runtime))
    (data / f"epilog_{runtime}.txt").write_text(cli._build_guide(runtime))
(data / "version.txt").write_text(__version__)
