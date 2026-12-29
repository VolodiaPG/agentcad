"""Write the long texts that the native CLI embeds: the agent guide and skill, and the version.

    PYTHON blood/tools/extract_text.py     where PYTHON is the one that parity/reference.sh makes
"""
from pathlib import Path

from agentcad import __version__, cli, guide
from agentcad.commands import instructions, skill

data = Path(__file__).resolve().parent.parent / "data" / "texts"
(data / "instructions.md").write_text(instructions.instructions_block("build123d"))
(data / "skill.md").write_text(skill._skill_content("build123d"))
(data / "fingerprint.txt").write_text(guide.guide_fingerprint("build123d"))
(data / "epilog.txt").write_text(cli._build_guide("build123d"))
(data / "version.txt").write_text(__version__)
