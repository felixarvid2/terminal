#!/usr/bin/env python3
"""A stand-in for `goose serve`, to try the agent's panel without an agent.

    pip install websockets
    python3 tests/fake_goose.py [--log FILE]
    AI_ACP_SECRET=test ai-terminal-blood

It answers with a fixed text, and asks for approval when the question
contains "starta om" or "restart". What it was sent is printed (or logged).
With --state FILE it remembers its sessions when it is started again.
"""

import argparse
import asyncio
import json
import pathlib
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

REPORT = """Katalogen `rapporter` finns inte i din nuvarande katalog. Därför avslutades `ls` med **felkod 2**.

## Prova så här

Kontrollera först vilka kataloger som finns i projektet.

```sh
ls -d */
```

Om du vill lägga rapporterna i en ny katalog kan du skapa den med

```sh
mkdir -p rapporter
```
"""


class Session:
    def __init__(self, ws, log, state):
        self.ws, self.log, self.state = ws, log, state
        # What has been said in each session.
        self.sessions = json.loads(state.read_text()) if state and state.exists() else {}
        self.cancelled = asyncio.Event()
        self.answers = {}

    async def send(self, **msg):
        await self.ws.send(json.dumps({"jsonrpc": "2.0", **msg}))

    async def update(self, sid, **update):
        await self.send(method="session/update", params={"sessionId": sid, "update": update})

    def remember(self, sid, who, text):
        self.sessions[sid].append([who, text])
        if self.state:
            self.state.write_text(json.dumps(self.sessions))

    async def say(self, sid, text):
        self.remember(sid, "agent", text)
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
        print(f"prompt in {sid}, {len(self.sessions[sid])} before:", text, file=self.log, flush=True)
        self.remember(sid, "user", text)
        self.cancelled.clear()
        await asyncio.sleep(0.6)
        await self.update(sid, sessionUpdate="tool_call", toolCallId="t1", title="filesystem: read file", status="pending")
        if "starta om" in text or "restart" in text:
            done = await self.approve(sid)
            await self.say(sid, "Tjänsten är omstartad." if done else "Då låter jag tjänsten vara.")
        else:
            await self.say(sid, REPORT if "Command: ls rapporter" in text else ANSWER)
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
                await self.send(id=rid, result={"protocolVersion": 1, "agentCapabilities": {"loadSession": bool(self.state)}})
            elif method == "session/new":
                sid = f"s{len(self.sessions) + 1}"
                self.sessions[sid] = []
                await self.send(id=rid, result={"sessionId": sid})
            elif method == "session/load":
                sid = params["sessionId"]
                print("load:", sid, file=self.log, flush=True)
                if sid not in self.sessions:
                    await self.send(id=rid, error={"code": -32602, "message": "no such session"})
                    continue
                # All of it again, as the protocol says.
                for who, text in self.sessions[sid]:
                    await self.update(sid, sessionUpdate=f"{who}_message_chunk", content={"type": "text", "text": text})
                await self.send(id=rid, result=None)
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
    args.add_argument("--state", type=pathlib.Path)
    args.add_argument("--ready", type=pathlib.Path)
    args = args.parse_args()
    log = open(args.log, "a", encoding="utf-8") if args.log else sys.stdout

    def check(connection, request):
        if request.path != "/acp" or request.headers.get("X-Secret-Key") != args.secret:
            return connection.respond(401, "Unauthorized\n")
        return None

    async with websockets.serve(lambda ws: Session(ws, log, args.state).run(), "127.0.0.1", args.port, process_request=check) as server:
        if args.ready:
            args.ready.write_text(str(server.sockets[0].getsockname()[1]))
        await asyncio.Future()


if __name__ == "__main__":
    asyncio.run(main())
