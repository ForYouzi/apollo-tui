"""Checks for scripts/apollo-graphics-host.py, the recording Kitty graphics host."""

from __future__ import annotations

import base64
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path


PROJECT_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = PROJECT_ROOT / "scripts" / "apollo-graphics-host.py"


def load():
    spec = importlib.util.spec_from_file_location("apollo_graphics_host", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def apc(control: str, payload: bytes = b"") -> bytes:
    return b"\x1b_G" + control.encode() + b";" + payload + b"\x1b\\"


class GraphicsHostTest(unittest.TestCase):
    def setUp(self) -> None:
        self.m = load()
        self.dir = Path(tempfile.mkdtemp(prefix="apollo-graphics-host-test."))
        self.addCleanup(shutil.rmtree, self.dir)
        self.host = self.m.GraphicsHost(self.dir, (14, 30))

    def state(self) -> dict:
        return json.loads((self.dir / "state.json").read_text(encoding="utf-8"))

    def test_query_gets_ok_and_never_reaches_the_outer_terminal(self) -> None:
        out, replies = self.host.feed(
            b"a" + apc("i=1634758508,s=1,v=1,a=q,t=d,f=24", b"AAAA") + b"\x1b[cb")
        self.assertEqual(out, b"a\x1b[cb")
        self.assertEqual(replies, b"\x1b_Gi=1634758508;OK\x1b\\")

    def test_chunked_upload_then_placement_records_cells_and_crop(self) -> None:
        pixels = bytes(range(2 * 2 * 4))
        encoded = base64.b64encode(zlib.compress(pixels))
        stream = (apc("a=t,t=d,f=32,s=2,v=2,i=10001,o=z,q=2,m=1", encoded[:8])
                  + apc("m=0", encoded[8:])
                  + b"\x1b[3;5H" + apc("a=p,i=10001,p=7,c=4,r=2,z=-1,C=1,q=2,y=1,h=1"))
        # Split mid-sequence, as a pty read may.
        out = b""
        for part in (stream[:5], stream[5:40], stream[40:]):
            chunk, replies = self.host.feed(part)
            out += chunk
            self.assertEqual(replies, b"")
        self.assertEqual(out, b"\x1b[3;5H")
        placement, = self.state()["placements"]
        self.assertEqual((placement["col"], placement["row"]), (4, 2))
        self.assertEqual((placement["cols"], placement["rows"]), (4, 2))
        self.assertEqual(placement["source"], [0, 1, 2, 1])
        self.assertEqual(placement["size"], [2, 2])
        png = (self.dir / placement["image"]).read_bytes()
        self.assertEqual(self.m.png_size(png), (2, 2))

    def test_delete_removes_placements(self) -> None:
        upload = apc("a=t,t=d,f=24,s=1,v=1,i=5,q=2", base64.b64encode(b"\1\2\3"))
        self.host.feed(upload + b"\x1b[1;1H" + apc("a=p,i=5,p=1,c=1,r=1")
                       + b"\x1b[2;1H" + apc("a=p,i=5,p=2,c=1,r=1"))
        self.assertEqual(len(self.state()["placements"]), 2)
        self.host.feed(apc("a=d,d=i,i=5,p=1,q=2"))
        self.assertEqual([p["row"] for p in self.state()["placements"]], [1])
        self.host.feed(apc("a=d,d=I,i=5,q=2"))
        self.assertEqual(self.state()["placements"], [])

    def test_png_upload_keeps_its_bytes(self) -> None:
        png = self.m.png_bytes(3, 1, b"\0" * 9, 3)
        self.host.feed(apc("a=t,f=100,i=9", base64.b64encode(png)) + apc("a=p,i=9,c=2,r=1"))
        placement, = self.state()["placements"]
        self.assertEqual((self.dir / placement["image"]).read_bytes(), png)
        self.assertEqual(placement["source"], [0, 0, 3, 1])

    def test_other_escape_sequences_pass_through(self) -> None:
        text = b"\x1b]0;title\x07\x1b[38;2;1;2;3mx\x1bP>|v\x1b\\\x1b7y\x1b8"
        self.assertEqual(self.host.feed(text), (text, b""))

    @unittest.skipUnless(sys.platform != "win32" and shutil.which("sh"), "needs a pty")
    def test_cli_reports_pixel_geometry_and_strips_graphics(self) -> None:
        import pty

        # The child reads its size at once and exits before the reply lands.
        child = ("import fcntl,struct,sys,termios;"
                 "r,c,x,y=struct.unpack('HHHH',fcntl.ioctl(0,termios.TIOCGWINSZ,bytes(8)));"
                 "sys.stdout.write(f'{x}/{c} {y}/{r}\\x1b_Ga=q,i=3;AAAA\\x1b\\\\done')")
        pid, fd = pty.fork()
        if pid == 0:
            import fcntl
            import struct
            import termios
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 10, 20, 0, 0))
            os.execv(sys.executable, [sys.executable, "-I", str(SCRIPT), str(self.dir),
                                      "7", "15", "--", sys.executable, "-I", "-c", child])
        output = b""
        while True:
            try:
                data = os.read(fd, 4096)
            except OSError:
                break
            if not data:
                break
            output += data
        os.waitpid(pid, 0)
        self.assertIn(b"140/20 150/10", output)
        self.assertIn(b"done", output)
        self.assertNotIn(b"\x1b_G", output)
        self.assertNotIn(b"Traceback", output)
        self.assertNotIn(b"Warning", output)


class UsageTest(unittest.TestCase):
    def test_usage_without_command(self) -> None:
        result = subprocess.run([sys.executable, "-I", str(SCRIPT), "x", "1", "2"],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 2)
        self.assertIn("apollo-graphics-host.py", result.stderr)


if __name__ == "__main__":
    unittest.main()
