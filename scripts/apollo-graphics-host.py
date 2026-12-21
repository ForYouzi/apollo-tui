"""Runs a command as a Kitty-graphics host terminal and records its images.

    python3 -I scripts/apollo-graphics-host.py <dir> <cell-w-px> <cell-h-px> -- <cmd>...

The screenshot capture runs the Apollo client under tmux, which keeps text
only. This host sits between them on its own pty: it answers the Kitty
graphics query (`a=q`) with OK, strips every APC string before tmux sees it,
and keeps the images the client uploads (`t=d`, chunked, optionally `o=z`)
and where it places them (`a=p` after a cursor move). After each change it
rewrites <dir>/state.json:

    {"cell": [w, h], "placements": [{"image": "<file>.png", "col": 0,
      "row": 0, "cols": 1, "rows": 1, "source": [x, y, w, h], "offset": [X, Y],
      "z": 0, "size": [w, h]}]}

Image files are named by content, so a copied state stays valid. The child
pty reports the caller's grid and <cell-w-px> x <cell-h-px> pixels per cell.
Stdlib only.
"""

from __future__ import annotations

import base64
import binascii
import hashlib
import json
import os
import struct
import sys
import zlib
from pathlib import Path

ESC = 0x1B


def png_bytes(width: int, height: int, pixels: bytes, channels: int) -> bytes:
    """Encodes 8-bit RGB (3) or RGBA (4) rows as a PNG."""
    stride = width * channels
    if len(pixels) != stride * height:
        raise ValueError("pixel data does not match the image size")
    raw = b"".join(b"\0" + pixels[y * stride:(y + 1) * stride] for y in range(height))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return (struct.pack(">I", len(data)) + kind + data
                + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF))

    colour = 6 if channels == 4 else 2
    header = struct.pack(">IIBBBBB", width, height, 8, colour, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def png_size(data: bytes) -> tuple[int, int]:
    if data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        raise ValueError("not a PNG")
    return struct.unpack(">II", data[16:24])


def parse_control(text: str) -> dict[str, str]:
    control = {}
    for item in text.split(","):
        key, sep, value = item.partition("=")
        if sep and key:
            control[key] = value
    return control


class GraphicsHost:
    """Filters a client's output stream and keeps its Kitty graphics state."""

    def __init__(self, out_dir: Path, cell: tuple[int, int]) -> None:
        self.out_dir = out_dir
        self.cell = cell
        self.pending = b""
        self.cursor = (0, 0)
        self.upload: tuple[dict[str, str], list[bytes]] | None = None
        self.images: dict[int, tuple[str, int, int]] = {}
        self.placements: dict[tuple[int, int], dict] = {}
        self.order = 0
        out_dir.mkdir(parents=True, exist_ok=True)
        self.write_state()

    def feed(self, data: bytes) -> tuple[bytes, bytes]:
        """Returns (bytes for the outer terminal, replies for the client)."""
        buf = self.pending + data
        self.pending = b""
        out = bytearray()
        replies = bytearray()
        i, n = 0, len(buf)
        while i < n:
            esc = buf.find(b"\x1b", i)
            if esc < 0:
                out += buf[i:]
                break
            out += buf[i:esc]
            if esc + 1 >= n:
                self.pending = buf[esc:]
                break
            kind = buf[esc + 1]
            if kind == ord("_"):
                end = buf.find(b"\x1b\\", esc + 2)
                if end < 0:
                    self.pending = buf[esc:]
                    break
                body = buf[esc + 2:end]
                if body[:1] == b"G":
                    replies += self.command(body[1:])
                i = end + 2
                continue
            if kind == ord("["):
                j = esc + 2
                while j < n and not 0x40 <= buf[j] <= 0x7E:
                    j += 1
                if j >= n:
                    self.pending = buf[esc:]
                    break
                if buf[j] in b"Hf":
                    self.move_cursor(buf[esc + 2:j])
                out += buf[esc:j + 1]
                i = j + 1
                continue
            out += buf[esc:esc + 2]
            i = esc + 2
        return bytes(out), bytes(replies)

    def move_cursor(self, params: bytes) -> None:
        if params[:1] in (b"?", b">", b"<", b"="):
            return
        parts = params.split(b";")
        try:
            row = int(parts[0] or 1)
            col = int(parts[1] or 1) if len(parts) > 1 else 1
        except ValueError:
            return
        self.cursor = (max(row, 1) - 1, max(col, 1) - 1)

    def command(self, body: bytes) -> bytes:
        text, _, payload = body.partition(b";")
        control = parse_control(text.decode("ascii", "replace"))
        if self.upload is not None:
            first, parts = self.upload
            parts.append(payload)
            if control.get("m", "0") != "1":
                self.upload = None
                self.finish_upload(first, parts)
            return b""
        action = control.get("a", "t")
        if action == "q":
            image = control.get("i")
            return f"\x1b_Gi={image};OK\x1b\\".encode() if image else b""
        if action in ("t", "T"):
            if control.get("m") == "1":
                self.upload = (control, [payload])
                return b""
            self.finish_upload(control, [payload])
            return b""
        if action == "p":
            self.place(control)
        elif action == "d":
            self.delete(control)
        return b""

    def finish_upload(self, control: dict[str, str], parts: list[bytes]) -> None:
        if control.get("t", "d") != "d":
            return
        try:
            data = b"".join(base64.b64decode(p) for p in parts)
            if control.get("o") == "z":
                data = zlib.decompress(data)
            image_id = int(control.get("i", "0"))
            fmt = control.get("f", "32")
            if fmt == "100":
                encoded = data
                width, height = png_size(data)
            else:
                width, height = int(control["s"]), int(control["v"])
                encoded = png_bytes(width, height, data, 3 if fmt == "24" else 4)
        except (binascii.Error, zlib.error, KeyError, ValueError):
            return
        name = hashlib.sha256(encoded).hexdigest()[:16] + ".png"
        path = self.out_dir / name
        if not path.exists():
            path.write_bytes(encoded)
        self.images[image_id] = (name, width, height)
        if control.get("a") == "T":
            self.place(control)
        else:
            self.write_state()

    def place(self, control: dict[str, str]) -> None:
        def number(key: str) -> int:
            try:
                return int(control.get(key, "0"))
            except ValueError:
                return 0

        image_id = number("i")
        if image_id not in self.images:
            return
        name, width, height = self.images[image_id]
        source = [number("x"), number("y"), number("w") or width - number("x"),
                  number("h") or height - number("y")]
        row, col = self.cursor
        cell_w, cell_h = self.cell
        cols = number("c") or -(-(source[2] + number("X")) // cell_w)
        rows = number("r") or -(-(source[3] + number("Y")) // cell_h)
        self.order += 1
        self.placements[(image_id, number("p"))] = {
            "image": name, "col": col, "row": row, "cols": cols, "rows": rows,
            "source": source, "offset": [number("X"), number("Y")], "z": number("z"),
            "size": [width, height], "order": self.order,
        }
        self.write_state()

    def delete(self, control: dict[str, str]) -> None:
        target = control.get("d", "a")
        image = control.get("i")
        if target in ("a", "A"):
            self.placements.clear()
        elif target in ("i", "I") and image is not None:
            image_id = int(image)
            placement = control.get("p")
            for key in list(self.placements):
                if key[0] == image_id and (placement is None or key[1] == int(placement)):
                    del self.placements[key]
            if target == "I":
                self.images.pop(image_id, None)
        else:
            return
        self.write_state()

    def write_state(self) -> None:
        placements = sorted(self.placements.values(), key=lambda p: (p["z"], p["order"]))
        state = {"cell": list(self.cell),
                 "placements": [{k: v for k, v in p.items() if k != "order"} for p in placements]}
        tmp = self.out_dir / "state.json.tmp"
        tmp.write_text(json.dumps(state, indent=1) + "\n", encoding="utf-8")
        os.replace(tmp, self.out_dir / "state.json")


def run(out_dir: Path, cell: tuple[int, int], argv: list[str]) -> int:
    import fcntl
    import pty
    import select
    import signal
    import termios
    import tty

    host = GraphicsHost(out_dir, cell)

    def grid() -> tuple[int, int]:
        rows, cols, _, _ = struct.unpack("HHHH", fcntl.ioctl(0, termios.TIOCGWINSZ, b"\0" * 8))
        return rows, cols

    def winsize() -> bytes:
        rows, cols = grid()
        return struct.pack("HHHH", rows, cols, cols * cell[0], rows * cell[1])

    initial = winsize()
    pid, master = pty.fork()
    if pid == 0:
        try:
            # Size the pty before exec: the command may read it at once.
            fcntl.ioctl(0, termios.TIOCSWINSZ, initial)
            os.execvp(argv[0], argv)
        finally:
            os._exit(127)

    def resize(*_: object) -> None:
        fcntl.ioctl(master, termios.TIOCSWINSZ, winsize())

    signal.signal(signal.SIGWINCH, resize)
    # A resize between the first read and the handler would otherwise be lost.
    resize()
    def send(data: bytes) -> None:
        # The command may already have exited; its output is still drained.
        try:
            os.write(master, data)
        except OSError:
            pass

    saved = termios.tcgetattr(0)
    tty.setraw(0)
    try:
        while True:
            try:
                ready, _, _ = select.select([0, master], [], [])
            except InterruptedError:
                continue
            if master in ready:
                try:
                    data = os.read(master, 65536)
                except OSError:
                    data = b""
                if not data:
                    break
                out, replies = host.feed(data)
                if out:
                    os.write(1, out)
                if replies:
                    send(replies)
            if 0 in ready:
                data = os.read(0, 65536)
                if not data:
                    break
                send(data)
    finally:
        termios.tcsetattr(0, termios.TCSADRAIN, saved)
    _, status = os.waitpid(pid, 0)
    return os.waitstatus_to_exitcode(status)


def main(argv: list[str]) -> int:
    if len(argv) < 5 or argv[3] != "--":
        print(__doc__.strip().splitlines()[2].strip(), file=sys.stderr)
        return 2
    try:
        cell = (int(argv[1]), int(argv[2]))
    except ValueError:
        return 2
    if min(cell) <= 0:
        return 2
    return run(Path(argv[0]), cell, argv[4:])


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
