"""Claude Agent SDK provider adapter。"""

from __future__ import annotations

from dataclasses import dataclass

from claude_agent_sdk import ClaudeSDKClient


@dataclass(slots=True)
class ClaudeRuntimeSession:
    """ClaudeSDKClient を provider-aware session として包む薄い adapter。"""

    client: ClaudeSDKClient
    provider: str = "claude"

    async def disconnect(self) -> None:
        await self.client.disconnect()

    async def query(self, prompt: str) -> None:
        await self.client.query(prompt)

    def receive_response(self):
        return self.client.receive_response()
