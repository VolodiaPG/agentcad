# Finishes one tool call with the Python server's own code, for the parts that need agentcad's Python modules:
# response budgets, the inspection cache and the image viewer. The command has already run; it is not run again.
import sys
sys.path = [entry for entry in sys.path if entry]
import json
from mcp.server.fastmcp.utilities.func_metadata import _convert_to_content
from mcp.types import CallToolResult, TextContent
from agentcad.mcp import image_ui, server

request = json.load(sys.stdin)
if request.get("result") is not None:
    server._invoke = lambda *args, **kwargs: request["result"]
image_ui.supported = lambda mcp: request["ui"]
name = request["tool"]
try:
    value = server.mcp._tool_manager.get_tool(name).fn(**request["arguments"])
    if not isinstance(value, CallToolResult):
        value = CallToolResult(content=_convert_to_content(value), isError=False)
except Exception as error:
    value = CallToolResult(content=[TextContent(type="text", text=f"Error executing tool {name}: {error}")], isError=True)
sys.stdout.write("\n" + value.model_dump_json(by_alias=True, exclude_none=True) + "\n")
