#[path = "support/own_folders.rs"]
mod own_folders;

#[path = "../src/build_commit.rs"]
mod build_commit;

#[test]
fn override_wins_over_git() {
    assert_eq!(
        build_commit::resolve(Some("0123456789abcdef0123456789abcdef01234567"), || {
            panic!("git must not run when the override is set")
        }),
        "0123456789ab"
    );
}

#[test]
fn short_override_is_kept_as_given() {
    assert_eq!(
        build_commit::resolve(Some("abc1234"), || panic!("no git")),
        "abc1234"
    );
}

#[test]
fn blank_override_falls_back_to_git_then_unknown() {
    assert_eq!(
        build_commit::resolve(Some("  "), || Some("abc1234".to_string())),
        "abc1234"
    );
    assert_eq!(build_commit::resolve(None, || None), "unknown");
}
