//! A line to core that takes time, as that to another machine does.

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use super::World;

/// Stands between a client and core, and holds back all that goes either way for half of the time
/// that the line takes there and back.
const LINE: &str = r#"#!/usr/bin/env python3
import os, queue, subprocess, sys, threading, time
core, half = "CORE", HALF
if sys.argv[1:2] != ["connect"]:
    os.execv(core, ["apollo-core"] + sys.argv[1:])
child = subprocess.Popen([core] + sys.argv[1:], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def way(read, write):
    line = queue.Queue()
    def late():
        while True:
            at, data = line.get()
            time.sleep(max(0, at - time.monotonic()))
            if not data:
                return os.close(write)
            try:
                os.write(write, data)
            except OSError:
                return
    thread = threading.Thread(target=late, daemon=True)
    thread.start()
    while True:
        data = os.read(read, 65536)
        line.put((time.monotonic() + half, data))
        if not data:
            return thread.join()
threading.Thread(target=way, args=(0, child.stdin.fileno()), daemon=True).start()
way(child.stdout.fileno(), 1)
os._exit(child.wait())
"#;

/// Every client of this world reaches core over such a line.
pub fn slow_line(world: &mut World, there_and_back: Duration) {
    let programs = world.root.join("bin");
    std::fs::create_dir_all(&programs).unwrap();
    let real = world.core.join("apollo-core");
    let text = LINE
        .replace("CORE", real.to_str().unwrap())
        .replace("HALF", &(there_and_back.as_secs_f64() / 2.0).to_string());
    let line = programs.join("apollo-core");
    std::fs::write(&line, text).unwrap();
    std::fs::set_permissions(&line, std::fs::Permissions::from_mode(0o755)).unwrap();
    world.core = programs;
}
