"""Writes data/mcp.texts/server.json and image_viewer.html from the Python server. Run it when the server changes.

    PYTHON blood/tools/extract_mcp.py     where PYTHON is the one that parity/reference.sh makes
"""
import asyncio
import json
import os
import shutil
import tempfile
import typing
from pathlib import Path

os.environ["HOME"] = tempfile.mkdtemp()

from mcp import types  # noqa: E402

from agentcad.mcp import image_ui  # noqa: E402
from agentcad.mcp.server import mcp  # noqa: E402

DATA = Path(__file__).resolve().parent.parent / "data" / "mcp.texts"


def shape(annotation):
    """The pydantic type of one parameter: [kind, may be None, the values of a Literal]."""
    text = str(annotation)
    optional = type(None) in typing.get_args(annotation)
    inner = annotation
    if optional:
        rest = [a for a in typing.get_args(annotation) if a is not type(None)]
        if len(rest) != 1:
            assert rest == [str, list[float]], text
            return ["str_or_floats", True, []]
        inner = rest[0]
    origin = typing.get_origin(inner)
    if inner in (str, int, float, bool):
        return [inner.__name__, optional, []]
    if inner is dict or origin is dict:
        return ["dict", optional, []]
    if origin is typing.Literal:
        return ["literal", optional, list(typing.get_args(inner))]
    if origin is list and typing.get_origin(typing.get_args(inner)[0]) is typing.Literal:
        return ["literals", optional, list(typing.get_args(typing.get_args(inner)[0]))]
    raise SystemExit(f"a new kind of parameter: {text}")


async def main():
    dump = lambda items: [i.model_dump(by_alias=True, mode="json", exclude_none=True) for i in items]
    options = mcp._mcp_server.create_initialization_options()
    result = types.InitializeResult(
        protocolVersion=types.LATEST_PROTOCOL_VERSION, capabilities=options.capabilities,
        serverInfo=types.Implementation(name=options.server_name, version=options.server_version),
        instructions=options.instructions).model_dump(by_alias=True, mode="json", exclude_none=True)
    args = {}
    for tool in mcp._tool_manager.list_tools():
        rows = []
        for name, field in tool.fn_metadata.arg_model.model_fields.items():
            rows.append([name, *shape(field.annotation), field.is_required(), None if field.is_required() else field.default])
        args[tool.name] = rows
    data = {"initialize": result, "tools": dump(await mcp.list_tools()), "args": args,
            "resources": dump(await mcp.list_resources()),
            "viewer": {"uri": image_ui.URI, "mimeType": image_ui.MIME_TYPE}}
    (DATA / "server.json").write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n", encoding="utf-8")
    shutil.copyfile(Path(image_ui.__file__).with_name("image_viewer.html"), DATA / "image_viewer.html")


asyncio.run(main())
