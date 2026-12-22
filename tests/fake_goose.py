#!/usr/bin/env python3
"""A stand-in for `goose serve`, to try the agent's panel without an agent.

    pip install websockets
    python3 tests/fake_goose.py [--log FILE]
    AI_ACP_SECRET=test ai-terminal

It answers with a fixed text, and asks for approval when the question
contains "starta om" or "restart". What it was sent is printed (or logged).
"""

import argparse
import asyncio
import json
import sys

import websockets

ANSWER = """Kommandot misslyckades eftersom **katalogen inte finns**: `ls` letar efter \
`/finns/inte` och får *No such file or directory*.

## Gör så här

1. Skapa katalogen:

```sh
mkdir -p ~/finns/inte
```

2. Titta sedan efter att den finns, med `ls -la`:

```sh
ls -la ~/finns
```

- Stavade du fel? Ta bort den felaktiga katalogen:

```sh
rm -rf ~/finns
```
"""


class Session:
    def __init__(self, ws, log):
        self.ws, self.log = ws, log
        self.sessions = 0
        self.cancelled = asyncio.Event()
        self.answers = {}

    async def send(self, **msg):
        await self.ws.send(json.dumps({"jsonrpc": "2.0", **msg}))

    async def update(self, sid, **update):
        await self.send(method="session/update", params={"sessionId": sid, "update": update})

    async def say(self, sid, text):
        for i in range(0, len(text), 12):
            if self.cancelled.is_set():
                return
            await self.update(sid, sessionUpdate="agent_message_chunk", content={"type": "text", "text": text[i:i + 12]})
            await asyncio.sleep(0.01)

    async def approve(self, sid):
        await self.update(sid, sessionUpdate="tool_call", toolCallId="t2", title="actions: restart service", status="pending")
        self.answers["p1"] = asyncio.get_running_loop().create_future()
        await self.send(id="p1", method="session/request_permission", params={
            "sessionId": sid,
            "toolCall": {"toolCallId": "t2", "title": "actions: restart service", "rawInput": {"unit": "nginx.service"}},
            "options": [
                {"optionId": "always", "name": "Allow Always", "kind": "allow_always"},
                {"optionId": "once", "name": "Allow Once", "kind": "allow_once"},
                {"optionId": "no", "name": "Reject Once", "kind": "reject_once"},
            ]})
        outcome = (await self.answers["p1"])["outcome"]
        print("approval:", outcome, file=self.log, flush=True)
        return outcome.get("optionId") in ("once", "always")

    async def prompt(self, rid, sid, text):
        print("prompt:", text, file=self.log, flush=True)
        self.cancelled.clear()
        await asyncio.sleep(0.6)
        await self.update(sid, sessionUpdate="tool_call", toolCallId="t1", title="filesystem: read file", status="pending")
        if "starta om" in text or "restart" in text:
            done = await self.approve(sid)
            await self.say(sid, "Tjänsten är omstartad." if done else "Då låter jag tjänsten vara.")
        else:
            await self.say(sid, ANSWER)
        reason = "cancelled" if self.cancelled.is_set() else "end_turn"
        await self.send(id=rid, result={"stopReason": reason})

    async def run(self):
        try:
            await self.serve()
        except websockets.ConnectionClosed:
            pass

    async def serve(self):
        async for raw in self.ws:
            msg = json.loads(raw)
            method, rid, params = msg.get("method"), msg.get("id"), msg.get("params", {})
            if method == "initialize":
                await self.send(id=rid, result={"protocolVersion": 1, "agentCapabilities": {}})
            elif method == "session/new":
                self.sessions += 1
                await self.send(id=rid, result={"sessionId": f"s{self.sessions}"})
            elif method == "session/prompt":
                text = "".join(p.get("text", "") for p in params["prompt"])
                asyncio.create_task(self.prompt(rid, params["sessionId"], text))
            elif method == "session/cancel":
                self.cancelled.set()
            elif rid in self.answers:
                self.answers[rid].set_result(msg.get("result", {}))


async def main():
    args = argparse.ArgumentParser()
    args.add_argument("--port", type=int, default=3284)
    args.add_argument("--secret", default="test")
    args.add_argument("--log")
    args = args.parse_args()
    log = open(args.log, "w", encoding="utf-8") if args.log else sys.stdout

    def check(connection, request):
        if request.path != "/acp" or request.headers.get("X-Secret-Key") != args.secret:
            return connection.respond(401, "Unauthorized\n")
        return None

    async with websockets.serve(lambda ws: Session(ws, log).run(), "127.0.0.1", args.port, process_request=check):
        await asyncio.Future()


if __name__ == "__main__":
    asyncio.run(main())
