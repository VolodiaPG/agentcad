"""Write data/texts/cli.json: every command's options, usage and help text, read from the Python CLI.

The native CLI parses arguments and prints help from this file, so both programs accept the same
command lines. Run it again after a change to the Python CLI:

    PYTHON blood/tools/extract_cli.py     where PYTHON is the one that parity/reference.sh makes
"""
import json
import os
from pathlib import Path

os.environ["COLUMNS"] = "80"
os.environ["AGENTCAD_NO_LOG"] = "1"
import click

from agentcad.cli import cli

TYPES = {"text": "text", "integer": "int", "float": "float", "boolean": "bool", "choice": "choice",
         "path": "path", "integer range": "int", "float range": "float", "file": "path", "directory": "path", "filename": "path"}


def plain(value):
    return value if isinstance(value, (str, int, float, bool, type(None))) else list(value) if isinstance(value, tuple) else None


def parameter(param):
    kind = param.type
    out = {"name": param.name, "option": isinstance(param, click.Option), "type": TYPES.get(kind.name, kind.name),
           "required": param.required, "nargs": param.nargs, "multiple": param.multiple, "default": plain(param.default)}
    if out["option"]:
        out.update(opts=param.opts, off=param.secondary_opts, flag=param.is_flag, hidden=param.hidden, eager=param.is_eager,
                   flag_value=plain(param.flag_value))
    if isinstance(kind, click.Choice): out["choices"] = list(kind.choices)
    for key in ("min", "max", "min_open", "max_open", "exists", "dir_okay", "file_okay"):
        value = getattr(kind, key, None)
        if value is not None and value is not False: out[key] = value  # A bound of 0 counts.
    if param.envvar: out["envvar"] = param.envvar
    if param.metavar: out["metavar"] = param.metavar
    return out


def command(cmd, path):
    ctx = click.Context(cmd, info_name=" ".join(path), **cmd.context_settings)
    out = {"name": path[-1], "usage": cmd.get_usage(ctx).strip(), "hidden": cmd.hidden,
           "params": [parameter(p) for p in cmd.params]}
    if len(path) == 1:
        cmd.format_epilog = lambda *_: None  # The guide after it depends on the project's runtime.
    out["help"] = cmd.get_help(ctx)
    out["callback"] = cmd.callback is not None
    if isinstance(cmd, click.Group):
        out["invoke_without_command"] = cmd.invoke_without_command
        out["commands"] = [command(sub, [*path, name]) for name, sub in cmd.commands.items()]
    return out


target = Path(__file__).resolve().parent.parent / "data" / "texts" / "cli.json"
target.write_text(json.dumps(command(cli, ["agentcad"]), indent=1) + "\n")
print(target, target.stat().st_size)
