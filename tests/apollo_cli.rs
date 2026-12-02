#![cfg(feature = "apollo")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A fresh temp root so neither bin can see the user's live herdr config or state.
fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("apollo-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("create temp root");
    root
}

fn command(bin: &str, root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(bin);
    command
        .args(args)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_RUNTIME_DIR", root.join("run"))
        .env_remove("HERDR_CONFIG_PATH")
        .env_remove("HERDR_ENV");
    command
}

fn run(bin: &str, root: &Path, args: &[&str]) -> Output {
    let output = command(bin, root, args).output().expect("run cli");
    assert!(output.status.success(), "{bin} {args:?}: {output:?}");
    output
}

/// `apollo config check` against `config` written under the temp root.
fn config_check(root: &Path, config: &str) -> (Option<i32>, String) {
    config_check_with(env!("CARGO_BIN_EXE_apollo"), root, config)
}

/// `<bin> config check` against `config` written under the temp root.
fn config_check_with(bin: &str, root: &Path, config: &str) -> (Option<i32>, String) {
    let path = root.join("check.toml");
    std::fs::write(&path, config).expect("write config");
    let output = command(bin, root, &["config", "check"])
        .env("HERDR_CONFIG_PATH", &path)
        .output()
        .expect("run config check");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("utf-8 check output"),
    )
}

#[test]
fn apollo_version_names_herdr_base_and_commit() {
    let root = temp_root("version");
    let output = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--version"]);
    let stdout = String::from_utf8(output.stdout).expect("utf-8 version");
    let pattern =
        regex::Regex::new(r"^apollo 0\.1\.0 \(herdr 0\.9\.5 [0-9a-f]{7,12}\)\n$").unwrap();
    assert!(pattern.is_match(&stdout), "{stdout:?}");
    let _ = std::fs::remove_dir_all(root);
}

/// Help stays herdr (R14): the text never prints argv[0], so apollo's help is
/// herdr's help byte for byte. Running both bins also proves they build together.
#[test]
fn apollo_help_matches_herdr_help() {
    let root = temp_root("help");
    let herdr = run(env!("CARGO_BIN_EXE_herdr"), &root, &["--help"]);
    let apollo = run(env!("CARGO_BIN_EXE_apollo"), &root, &["--help"]);
    assert!(!herdr.stdout.is_empty());
    assert_eq!(
        String::from_utf8(apollo.stdout).expect("utf-8 help"),
        String::from_utf8(herdr.stdout).expect("utf-8 help")
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Cargo features apply to the whole package, so the herdr bin built next to
/// apollo (`--features apollo --bins`) must still print the stock version.
#[test]
fn herdr_bin_in_the_apollo_build_stays_stock() {
    let root = temp_root("herdr-version");
    let output = run(env!("CARGO_BIN_EXE_herdr"), &root, &["--version"]);
    assert_eq!(
        String::from_utf8(output.stdout).expect("utf-8 version"),
        format!("herdr {}\n", env!("CARGO_PKG_VERSION"))
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn config_check_names_apollo_key_paths() {
    let root = temp_root("check-issues");
    let (code, stdout) = config_check(
        &root,
        "[apollo.ui]\nlink_detectt = \"urls\"\ntab_bar_left = [{ type = \"session\", pad = 20 }]\n",
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("unknown config key apollo.ui.link_detectt; ignoring key"),
        "{stdout}"
    );
    assert!(
        stdout.contains("apollo.ui.tab_bar_left[0].pad 20 is above 16; clamped to 16"),
        "{stdout}"
    );
    assert!(!stdout.contains("[apollo]"), "{stdout}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn config_check_accepts_every_apollo_key() {
    let root = temp_root("check-full");
    let (code, stdout) = config_check(&root, include_str!("fixtures/apollo_full.toml"));
    assert_eq!((code, stdout.as_str()), (Some(0), "config: ok\n"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn config_check_reports_a_non_ascii_colour_without_panicking() {
    let root = temp_root("check-non-ascii");
    let (code, stdout) = config_check(&root, "[apollo.ui.tab_style.active]\nfg = \"#一二\"\n");
    assert_eq!(code, Some(1), "{stdout}");
    assert_eq!(
        stdout,
        "config: issues found\napollo.ui.tab_style.active.fg \"#一二\" is not a colour; using stock\n"
    );
    let _ = std::fs::remove_dir_all(root);
}

const MALFORMED_APOLLO: &str =
    "[ui]\nconfirm_close = false\n\n[apollo.ui]\ntab_label = \" {icon} {name}\n";

/// A TOML syntax error anywhere, `[apollo]` included, fails the whole file the
/// way it does in stock herdr; apollo adds that stock cannot read it either.
#[test]
fn config_check_reports_malformed_apollo_like_stock_plus_one_line() {
    let root = temp_root("check-malformed");
    let (code, stdout) = config_check(&root, MALFORMED_APOLLO);
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.starts_with(
            "config: issues found\nconfig parse error: TOML parse error at line 5, column 28\n"
        ),
        "{stdout}"
    );
    assert!(
        stdout.ends_with(
            "; using defaults\nthe TOML syntax error also stops stock herdr from reading this file\n"
        ),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// A bad `[apollo]` value in valid TOML keeps a stock-style positioned error.
#[test]
fn config_check_positions_an_invalid_apollo_value() {
    let root = temp_root("check-positioned");
    let (code, stdout) = config_check(
        &root,
        "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detect = \"everything\"\n",
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.starts_with(
            "config: issues found\ninvalid apollo config: TOML parse error at line 4, column 15\n"
        ),
        "{stdout}"
    );
    assert!(
        stdout.ends_with("; using default apollo settings\n"),
        "{stdout}"
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Files whose `herdr config check` output must match stock herdr exactly.
const STOCK_PARITY_CONFIGS: &[&str] = &[
    "[ui]\nconfirm_close = false\n[apollo.ui]\nlink_detectt = \"urls\"\ntab_bar_left = [{ type = \"session\", pad = 20 }]\n",
    "[apollo.ui]\nlink_detect = \"everything\"\n[apollo.ui.tab_style.active]\nfg = \"#一二\"\n",
    MALFORMED_APOLLO,
    include_str!("fixtures/apollo_full.toml"),
    "[ui]\nconfirm_close = 1\n[apollo.ui]\n",
    "[ui]\nconfirm_close = false\n[apollo.ui]\ntab_label = \"\"\"\n[ui]\nconfirm_close = 1\n\"\"\"\n",
    "[ui]\nnote = \"\"\"\n[apollo.ui]\n\"\"\"\nconfirm_close = \n",
    "[ui]\nconfirm_close = false\n[apollo]\nui = [\"always\", \"urls\"]\n",
    "\"$__toml_private_datetime\" = 1\n",
    "[ui]\nconfirm_close = 1\n[x]\n\"$__toml_private_datetime\" = 1\n",
];

/// What stock herdr 0.9.5 prints for a parseable file whose only issue is
/// `[apollo]` (recorded from `/opt/homebrew/bin/herdr config check`).
const STOCK_APOLLO_ONLY_CHECK: &str =
    "config: issues found\nunknown config section [apollo]; ignoring section\n";

/// The herdr bin built next to apollo never reads `[apollo]`: it prints the
/// same unknown-section line stock 0.9.5 prints, and no apollo warnings.
#[test]
fn herdr_bin_config_check_ignores_apollo_like_stock() {
    for (index, config) in [
        STOCK_PARITY_CONFIGS[0],
        STOCK_PARITY_CONFIGS[1],
        STOCK_PARITY_CONFIGS[3],
    ]
    .into_iter()
    .enumerate()
    {
        let root = temp_root(&format!("herdr-check-{index}"));
        let output = config_check_with(env!("CARGO_BIN_EXE_herdr"), &root, config);
        assert_eq!(
            output,
            (Some(1), STOCK_APOLLO_ONLY_CHECK.to_string()),
            "{config}"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Byte-for-byte parity with an installed stock herdr, each run in its own
/// temp HOME. Skipped where stock herdr is not installed.
#[test]
fn herdr_bin_config_check_matches_installed_stock_herdr() {
    let stock = Path::new("/opt/homebrew/bin/herdr");
    if !stock.exists() {
        eprintln!("skipping: {} is not installed", stock.display());
        return;
    }
    for (index, config) in STOCK_PARITY_CONFIGS.iter().enumerate() {
        let ours_root = temp_root(&format!("parity-ours-{index}"));
        let stock_root = temp_root(&format!("parity-stock-{index}"));
        let ours = config_check_with(env!("CARGO_BIN_EXE_herdr"), &ours_root, config);
        let theirs = config_check_with(stock.to_str().unwrap(), &stock_root, config);
        assert_eq!(ours, theirs, "{config}");
        let _ = std::fs::remove_dir_all(ours_root);
        let _ = std::fs::remove_dir_all(stock_root);
    }
}

#[test]
fn config_check_rejects_an_array_as_the_apollo_ui_table() {
    let root = temp_root("check-ui-array");
    let (code, stdout) = config_check(
        &root,
        "[ui]\nconfirm_close = false\n[apollo]\nui = [\"always\", \"urls\"]\n",
    );
    assert_eq!(
        (code, stdout.as_str()),
        (
            Some(1),
            "config: issues found\ninvalid apollo config: apollo.ui must be a table; using default apollo settings\n"
        )
    );
    let _ = std::fs::remove_dir_all(root);
}

/// Valid TOML that stock fails on a type error gets no syntax note.
#[test]
fn config_check_adds_no_syntax_note_to_a_stock_type_error() {
    let root = temp_root("check-magic-key");
    let (code, stdout) = config_check(
        &root,
        "[ui]\nconfirm_close = 1\n[x]\n\"$__toml_private_datetime\" = 1\n",
    );
    assert_eq!(code, Some(1), "{stdout}");
    assert!(stdout.ends_with("; using defaults\n"), "{stdout}");
    assert!(!stdout.contains("syntax error"), "{stdout}");
    let _ = std::fs::remove_dir_all(root);
}
