"""Write the texts and parameter facts that the native text commands and usage errors embed.

    python blood/tools/extract_docs.py

data/texts/cli.json leaves out a bound of 0, the name of a number type, environment variables and file parameters, so
data/usage.texts/params.json has them.
"""
import json
from pathlib import Path

import click

from agentcad.cli import cli
from agentcad.commands.docs import WORKFLOW_SECTION_GROUPS, get_sections
from agentcad.commands.feedback import FEEDBACK_TEMPLATE

data = Path(__file__).resolve().parent.parent / "data"


def rollup(sections):
    """The full text of `agentcad docs`, grouped as commands/docs.py groups it."""
    grouped = []
    for stage, names in WORKFLOW_SECTION_GROUPS:
        content = [sections[name] for name in names if name in sections]
        if content:
            grouped.append(f"=== {stage} ===\n" + "\n".join(content))
    return "\n".join(grouped)


for runtime in ("build123d", "cadquery"):
    sections = get_sections(runtime)
    (data / "cmd_docs.texts" / f"docs_{runtime}.json").write_text(json.dumps({"sections": sections, "full": rollup(sections)}) + "\n")

(data / "cmd_feedback.texts" / "template.md").write_text(FEEDBACK_TEMPLATE)


def facts(param):
    kind = param.type
    out = {}
    if isinstance(kind, (click.types.IntParamType, click.types.FloatParamType)):
        out["type"] = kind.name
        for key in ("min", "max", "min_open", "max_open"):
            if getattr(kind, key, None) is not None:
                out[key] = getattr(kind, key)
    if isinstance(kind, click.File):
        out["type"] = "file"
    if getattr(param, "envvar", None):
        out.update(envvar=param.envvar, show_envvar=param.show_envvar)
    return out


found = {}


def walk(command, path):
    for param in command.params:
        extra = facts(param)
        if extra:
            found[f"{' '.join(path)}:{param.name}"] = extra
    for name, sub in getattr(command, "commands", {}).items():
        walk(sub, [*path, name])


walk(cli, [])
(data / "usage.texts" / "params.json").write_text(json.dumps(found, indent=1) + "\n")
