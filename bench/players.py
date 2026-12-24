"""Made-up players for measuring a server: they join (offline mode), answer what a client must, and count the chunks they get.

Only for a server of your own with `online_mode = false`. Uses nothing but Python itself. Packet numbers come from SteelMC's
`packets.json`, so a new Minecraft version needs no change here unless a packet's shape changed.
"""

import asyncio
import json
import struct
import time
import uuid
import zlib


def varint(n):
    n &= 0xFFFFFFFF
    out = bytearray()
    while n > 0x7F:
        out.append(n & 0x7F | 0x80)
        n >>= 7
    out.append(n)
    return bytes(out)


def read_varint(data, at=0):
    n = shift = 0
    while True:
        b = data[at]
        at += 1
        n |= (b & 0x7F) << shift
        shift += 7
        if not b & 0x80:
            return n, at


def text(s):
    return varint(len(s.encode())) + s.encode()


class Packets:
    """The number of each packet, by phase and name."""

    def __init__(self, path):
        with open(path, encoding="utf-8") as f:
            all_of_them = json.load(f)
        self.version = all_of_them["version"]
        self.to_server = {phase: {n: i for i, n in enumerate(names)} for phase, names in all_of_them["serverbound"].items()}
        self.to_client = {phase: dict(enumerate(names)) for phase, names in all_of_them["clientbound"].items()}


class Player:
    def __init__(self, packets, name, port, view=8):
        self.packets, self.name, self.port, self.view = packets, name, port, view
        self.phase, self.squeeze = "login", -1
        self.chunks, self.last_chunk = 0, 0.0
        self.pos = None
        self.joined = asyncio.Event()
        self.gone = None

    def send(self, name, body=b""):
        data = varint(self.packets.to_server[self.phase][name]) + body
        if self.squeeze >= 0:
            data = varint(len(data)) + zlib.compress(data) if len(data) >= self.squeeze else b"\0" + data
        self.writer.write(varint(len(data)) + data)

    async def join(self):
        self.reader, self.writer = await asyncio.open_connection("127.0.0.1", self.port)
        hello = varint(0) + varint(self.packets.version) + text("127.0.0.1") + struct.pack(">H", self.port) + varint(2)
        self.writer.write(varint(len(hello)) + hello)
        self.send("hello", text(self.name) + uuid.uuid3(uuid.NAMESPACE_DNS, self.name).bytes)
        self.task = asyncio.create_task(self.listen())
        await asyncio.wait([asyncio.create_task(self.joined.wait()), self.task], timeout=60, return_when=asyncio.FIRST_COMPLETED)
        if not self.joined.is_set():
            raise RuntimeError(f"{self.name} couldn't join: {self.gone or 'no answer'}")

    async def packet(self):
        n = shift = 0
        while True:
            b = (await self.reader.readexactly(1))[0]
            n |= (b & 0x7F) << shift
            shift += 7
            if not b & 0x80:
                break
        data = await self.reader.readexactly(n)
        if self.squeeze >= 0:
            full, at = read_varint(data)
            # Only the first bytes: which packet it is, and all that is read of it.
            data = zlib.decompressobj().decompress(data[at:], 4096) if full else data[at:]
        return read_varint(data)[0], data[read_varint(data)[1]:]

    async def listen(self):
        try:
            while True:
                number, body = await self.packet()
                self.answer(self.packets.to_client[self.phase].get(number), body)
        except (asyncio.IncompleteReadError, ConnectionError) as e:
            self.gone = self.gone or f"the connection ended ({type(e).__name__})"
        except Exception as e:  # a packet it couldn't read: told by `check`
            self.gone = self.gone or repr(e)
            self.writer.close()

    def check(self):
        if self.gone:
            raise RuntimeError(f"{self.name} left early: {self.gone}")

    def answer(self, name, body):
        if name in ("login_disconnect", "disconnect"):
            self.gone = body[:300].decode("utf-8", "replace")
        elif name == "login_compression":
            self.squeeze = read_varint(body)[0]
        elif name == "login_finished":
            self.send("login_acknowledged")
            self.phase = "config"
            self.send("client_information", text("en_us") + struct.pack(">bBBBBBBB", self.view, 0, 1, 127, 1, 0, 1, 0))
        elif name == "hello":
            self.gone = "the server wants encryption: set online_mode and encryption to false"
            self.writer.close()
        elif name == "select_known_packs":
            self.send("select_known_packs", body)
        elif name == "custom_payload" and body.startswith(text("weld:hello")):
            # As Weld Client that has the server's content already.
            self.send("custom_payload", text("weld:hello_reply") + varint(1) + text("bench") + varint(0))
        elif name == "finish_configuration":
            self.send("finish_configuration")
            self.phase = "play"
        elif name == "keep_alive":
            self.send("keep_alive", body[:8])
        elif name == "ping":
            self.send("pong", body[:4])
        elif name == "login" and self.phase == "play":
            self.send("player_loaded")
            self.joined.set()
        elif name == "player_position":
            number, at = read_varint(body)
            x, y, z = struct.unpack_from(">ddd", body, at)
            self.pos = (x, y, z)
            self.send("accept_teleportation", varint(number) + struct.pack(">dddff", x, y, z, 0, 0))
        elif name == "level_chunk_with_light":
            self.chunks += 1
            self.last_chunk = time.perf_counter()
        elif name == "chunk_batch_finished":
            self.send("chunk_batch_received", struct.pack(">f", 64.0))

    async def leave(self):
        self.writer.close()
        await asyncio.wait([self.task], timeout=5)
