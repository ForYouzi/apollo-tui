//! A line to core that takes time, as that to another machine does.
#![allow(dead_code)] // Each test file uses a part of it.

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use super::World;

/// Stands between a client and core, and holds back all that goes either way for half of the time
/// that the line takes there and back.
const LINE: &str = r#"#!/usr/bin/env python3
import os, queue, subprocess, sys, threading, time
core, usual = "CORE", HALF
late = f"{sys.argv[0]}-{os.getppid()}"
def half():
    try:
        return float(open(late).read())
    except (OSError, ValueError):
        return usual
if sys.argv[1:2] != ["connect"]:
    os.execv(core, ["apollo-core"] + sys.argv[1:])
if os.path.exists(late + "-down"):
    sys.exit(1)
open(late + "-pids", "a").write(f"{os.getpid()}\n")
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
        line.put((time.monotonic() + half(), data))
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

/// From now on the line of one client needs another time there and back.
pub fn change_line(world: &World, client: u32, there_and_back: Duration) {
    let half = (there_and_back.as_secs_f64() / 2.0).to_string();
    std::fs::write(world.core.join(format!("apollo-core-{client}")), half).unwrap();
}

/// Cuts the line of one client, which can have another one at once.
pub fn cut_line(world: &World, client: u32) {
    let lines = world.core.join(format!("apollo-core-{client}-pids"));
    let pids = std::fs::read_to_string(&lines).unwrap();
    std::fs::remove_file(&lines).unwrap();
    for pid in pids.lines() {
        // SAFETY: the lines that this test started for its own client.
        unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
    }
}

/// Cuts the line of one client, which gets no other one until [`line_is_back`].
pub fn line_goes_down(world: &World, client: u32) {
    let down = world.core.join(format!("apollo-core-{client}-down"));
    std::fs::write(down, "").unwrap();
    cut_line(world, client);
}

/// Waits until the client has a line again.
pub fn line_is_back(world: &World, client: u32) {
    let line = world.core.join(format!("apollo-core-{client}"));
    std::fs::remove_file(line.with_file_name(format!("apollo-core-{client}-down"))).unwrap();
    let pids = line.with_file_name(format!("apollo-core-{client}-pids"));
    super::world::wait_until("another line", || pids.exists());
}
