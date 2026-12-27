use super::*;

fn target(text: &str) -> TypedMachine {
    TypedMachine::Target(text.to_owned())
}

/// A throwaway home directory, removed on drop.
struct Home(std::path::PathBuf);

impl Home {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("apollo-hosts-{}-{n}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct SshFiles(Home);

impl SshFiles {
    fn new(files: &[(&str, &str)]) -> Self {
        let home = Home::new();
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        let files_in = Self(home);
        for (name, text) in files {
            files_in.write(name, text);
        }
        files_in
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.path().join(".ssh").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn hosts(&self) -> Vec<String> {
        ssh_hosts(&self.0.path().join(".ssh"), self.0.path())
    }
}

#[test]
fn ordinary_search_text_is_not_a_machine() {
    for text in ["", "  ", "split", "new tab", "ssh", "ssh ", "you@", "@host", "a:b", "12:30"] {
        assert_eq!(typed_machine(text), TypedMachine::None, "{text:?}");
    }
}

#[test]
fn typed_and_pasted_machines_become_one_target() {
    for (text, expected) in [
        ("you@devbox", "you@devbox"),
        (" you@devbox ", "you@devbox"),
        ("you@devbox:2222", "ssh://you@devbox:2222"),
        ("devbox:2222", "ssh://devbox:2222"),
        ("ssh://you@devbox:2222", "ssh://you@devbox:2222"),
        ("ssh://devbox/", "devbox"),
        ("ssh://you@[::1]:2222", "ssh://you@[::1]:2222"),
        ("ssh devbox", "devbox"),
        ("$ ssh you@devbox", "you@devbox"),
        ("ssh -p 2222 you@devbox", "ssh://you@devbox:2222"),
        ("ssh you@devbox -p2222", "ssh://you@devbox:2222"),
        ("ssh -l you -p 2222 devbox", "ssh://you@devbox:2222"),
        ("ssh -l you devbox", "you@devbox"),
        ("ssh -p 22 you@fe80::1", "ssh://you@[fe80::1]:22"),
        ("me@corp.example@devbox", "me@corp.example@devbox"),
        ("me@corp.example@devbox:22", "ssh://me%40corp.example@devbox:22"),
    ] {
        assert_eq!(typed_machine(text), target(expected), "{text:?}");
    }
}

#[test]
fn unsupported_or_unsafe_machines_are_refused() {
    for text in [
        "ssh -i key you@devbox",
        "ssh -J jump you@devbox",
        "ssh -oProxyCommand=evil you@devbox",
        "ssh you@devbox uptime",
        "ssh -p",
        "ssh -p 0 you@devbox",
        "ssh -p 70000 you@devbox",
        "ssh -p 22 -p 23 you@devbox",
        "ssh -l you me@devbox",
        "ssh -p 22 ssh://devbox:23",
        "ssh://you:secret@devbox",
        "ssh://devbox:0",
        "ssh://devbox/path",
        "ssh://",
        "you@-oProxyCommand=evil",
        "-you@devbox",
        "you@dev box",
        "you@dev;box",
        "you@$(id)",
        "`id`@devbox",
        "you@devbox\u{1b}[31m",
        "you@d\u{e9}vbox",
    ] {
        assert!(
            matches!(typed_machine(text), TypedMachine::Refused(_)),
            "{text:?} -> {:?}",
            typed_machine(text)
        );
    }
    let long = format!("you@{}", "h".repeat(2000));
    assert!(matches!(typed_machine(&long), TypedMachine::Refused(_)));
}

#[test]
fn config_hosts_come_first_without_patterns_or_code_hosts() {
    let files = SshFiles::new(&[
        (
            "config",
            "# Host commented\n\
             Host devbox gpu *.lab !old web?\n  HostName 10.0.0.5\n\
             host=\"quoted\"\n\
             HOST\ttabbed # trailing\n\
             Host github-work\n  HostName github.com\n\
             Host github.com\n\
             Match host other\n  HostName hidden\n\
             Host *\n  User you\n\
             Host -bad bad;name\n",
        ),
        (
            "known_hosts",
            "# comment\n\
             zeta ssh-ed25519 AAAA\n\
             zeta ssh-rsa AAAA\n\
             10.0.0.5 ssh-ed25519 AAAA\n\
             devbox,10.0.0.9 ssh-ed25519 AAAA\n\
             192.168.1.7,named ssh-ed25519 AAAA\n\
             [ported]:2222 ssh-ed25519 AAAA\n\
             [fe80::1]:2200 ssh-ed25519 AAAA\n\
             |1|abc=|def= ssh-ed25519 AAAA\n\
             @revoked gone ssh-ed25519 AAAA\n\
             @cert-authority *.example ssh-ed25519 AAAA\n\
             *.wild ssh-ed25519 AAAA\n\
             gitlab.com ssh-ed25519 AAAA\n\
             [ssh.github.com]:443 ssh-ed25519 AAAA\n\
             nokey\n",
        ),
    ]);
    assert_eq!(
        files.hosts(),
        [
            "devbox",
            "gpu",
            "quoted",
            "tabbed",
            "zeta",
            "named",
            "ssh://ported:2222",
            "ssh://[fe80::1]:2200",
        ]
    );
}

#[test]
fn includes_are_followed_with_limits() {
    let files = SshFiles::new(&[
        ("config", "Include config.d/*.conf ~/.ssh/home missing\nHost last\n"),
        ("config.d/b.conf", "Host beta\nInclude config\n"),
        ("config.d/a.conf", "Host alpha\n"),
        ("config.d/skip.txt", "Host skipped\n"),
        ("home", "Host tilde\n"),
    ]);
    assert_eq!(files.hosts(), ["alpha", "beta", "tilde", "last"]);

    let loops = SshFiles::new(&[("config", "Host one\nInclude config\n")]);
    assert_eq!(loops.hosts(), ["one"]);
}

#[test]
fn missing_oversized_and_special_files_are_harmless() {
    assert!(SshFiles::new(&[]).hosts().is_empty());

    let big = SshFiles::new(&[]);
    let line = "Host again\n";
    big.write("config", &line.repeat(MAX_FILE_BYTES as usize / line.len() + 10));
    assert!(big.hosts().is_empty());

    let many = SshFiles::new(&[]);
    let text: String = (0..MAX_HOSTS + 50).map(|n| format!("Host h{n}\n")).collect();
    many.write("config", &text);
    assert_eq!(many.hosts().len(), MAX_HOSTS);

    let directory = SshFiles::new(&[]);
    std::fs::create_dir(directory.0.path().join(".ssh/config")).unwrap();
    assert!(directory.hosts().is_empty());

    let binary = SshFiles::new(&[]);
    std::fs::write(
        binary.0.path().join(".ssh/known_hosts"),
        b"\xff\xfe junk\nfine ssh-ed25519 AAAA\n",
    )
    .unwrap();
    assert_eq!(binary.hosts(), ["fine"]);
}

#[cfg(unix)]
#[test]
fn a_named_pipe_does_not_block() {
    let files = SshFiles::new(&[]);
    let path = files.0.path().join(".ssh/config");
    assert!(std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap()
        .success());
    assert!(files.hosts().is_empty());
}

#[test]
fn separate_fields_make_the_same_targets_as_typed_addresses() {
    for (host, user, port, made, shown) in [
        ("devbox", "", "", "devbox", "devbox"),
        (" devbox ", " alice ", "", "alice@devbox", "alice@devbox"),
        ("devbox", "alice", "2222", "ssh://alice@devbox:2222", "alice@devbox:2222"),
        ("::1", "a@corp", "22", "ssh://a%40corp@[::1]:22", "a@corp@[::1]:22"),
    ] {
        let address = Address::from_parts(host, user, port).unwrap();
        assert_eq!(address.target().unwrap(), made);
        assert_eq!(Address::parse(made).unwrap(), address, "{made}");
        assert_eq!(shown_target(made), shown);
    }
    let part = |host, user, port| Address::from_parts(host, user, port).unwrap_err();
    for host in ["", " ", "-oProxyCommand=x", "a b", "a;b"] {
        assert!(matches!(part(host, "", ""), BadPart::Host(_)), "{host:?}");
    }
    for user in ["-l", "a b", "a:b", "$(id)"] {
        assert!(matches!(part("devbox", user, ""), BadPart::User(_)), "{user:?}");
    }
    for port in ["0", "65536", "ssh", "-1"] {
        assert!(matches!(part("devbox", "", port), BadPart::Port(_)), "{port:?}");
    }
}

#[test]
fn the_same_target_has_the_same_user() {
    assert!(same_target("you@DEVBOX", "ssh://you@devbox"));
    // `Port` in the SSH settings may be another one.
    assert!(!same_target("devbox", "ssh://devbox:22"));
    assert!(!same_target("you@devbox", "devbox"));
    assert!(!same_target("devbox", "you@devbox"));
    assert!(!same_target("you@devbox", "you@devbox2"));
}

#[test]
fn defaults_come_from_what_ssh_prints() {
    let settings = "host devbox\nuser alice\nhostname 10.0.0.5\nport 2222\nuserknownhostsfile x\n";
    let expected = SshDefaults {
        host: "devbox".into(),
        user: "alice".into(),
        port: 2222,
    };
    assert_eq!(parse_defaults("devbox", settings), Some(expected));
    assert_eq!(parse_defaults("devbox", "user \nport 22\n"), None);
    assert_eq!(ssh_defaults("-V"), None);
}
