"""Run a real MCP session against the local synthetic server."""
import asyncio
from pathlib import Path
import sys
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client


async def main():
    params = StdioServerParameters(command=sys.executable,
                                   args=["-B", str(Path(__file__).with_name("server.py"))])
    async with stdio_client(params) as streams:
        async with ClientSession(*streams) as client:
            info = await client.initialize()
            names = {t.name for t in (await client.list_tools()).tools}
            assert names == {"mesh_ask", "evidence_read", "workflow_start", "workflow_get"}
            print(info.protocolVersion, sorted(names))

            async def call(tool, **args):
                reply = await client.call_tool(tool, args)
                assert not reply.isError and reply.structuredContent is not None, reply
                return reply.structuredContent

            assert (await call("evidence_read", handle="R9"))["handle"] == "R9"
            denied = await client.call_tool("evidence_read", {"handle": "private"})
            assert denied.isError
            print(await call("mesh_ask", request_key="q1", peer="scout", patch="P1"))
            args = dict(request_key="r1", template="review", patch="P1")
            receipt = await call("workflow_start", **args)
            assert receipt == await call("workflow_start", **args)
            assert receipt == {"id": "W1", "state": "queued"}
            print(await call("workflow_get", run=receipt["id"]))


if __name__ == "__main__":
    asyncio.run(asyncio.wait_for(main(), timeout=20))
