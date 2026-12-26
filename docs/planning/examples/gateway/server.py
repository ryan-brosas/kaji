"""Optional MCP stdio demo with in-memory state and no real Kaji connection."""
from typing import Any, Literal

from mcp.server.fastmcp import FastMCP
from gateway import Gateway

server = FastMCP("kaji-demo")
host = Gateway()


@server.tool()
def evidence_read(handle: str) -> dict[str, Any]:
    """Read one allowed evidence summary. The demo permits R9."""
    return host.read_evidence(handle)


@server.tool()
def mesh_ask(request_key: str, peer: Literal["scout"], patch: str) -> dict[str, Any]:
    """Ask Scout to check distinct write receipts for R9 on this patch."""
    return host.submit("ask", request_key, peer, patch)


@server.tool()
def workflow_start(request_key: str, template: Literal["review"], patch: str) -> dict[str, Any]:
    """Queue independent review and clean tests for the current patch."""
    return host.submit("start", request_key, template, patch)


@server.tool()
def workflow_get(run: str) -> dict[str, Any]:
    """Read a scoped workflow status. Queued does not mean complete."""
    return host.status(run)


if __name__ == "__main__":
    server.run(transport="stdio")
