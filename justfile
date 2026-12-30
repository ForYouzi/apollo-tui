# apollo task runner
set windows-shell := ["cmd.exe", "/d", "/s", "/c"]

python := if os() == "windows" { "python" } else { "python3" }

# Run tests
test:
    cargo nextest run --locked --features apollo --no-fail-fast --status-level fail --final-status-level fail --failure-output immediate-final --success-output never
    just maintenance-test
    just ui-hot-path-architecture-test
    just integration-assets-test

# Run repository maintenance contract tests
maintenance-test:
    sh scripts/check-no-herdr.sh
    {{python}} -m unittest scripts.test_ci_tmux scripts.test_apollo_accept scripts.test_apollo_ansi_to_svg scripts.test_apollo_graphics_host scripts.test_apollo_install scripts.test_apollo_screenshots scripts.test_check_apollo_docs scripts.test_check_wiki scripts.test_conventional_commits scripts.test_hermes_integration_asset scripts.test_vendor_libghostty_vt scripts.test_vendor_portable_pty scripts.test_windows_cross scripts.test_windows_input

# Local interactive Windows Terminal input qualification (never runs in normal CI).
[windows]
test-windows-input *args:
    pwsh -NoProfile -File scripts/test_windows_input.ps1 -AllowInputInjection -ClearClipboard {{args}}

# Run one nextest filter, e.g. `just test-one codex_stale_working`
test-one filter:
    cargo nextest run --locked "{{filter}}" --status-level fail --final-status-level fail --failure-output immediate-final --success-output never

# Enforce deterministic UI hot-path architecture boundaries
ui-hot-path-architecture-test:
    {{python}} -m unittest scripts.test_ui_hot_path_architecture

# Compare the everyday screens and key bytes of the debug build with v0.5.8
[unix]
frames *scenes:
    cargo build --locked -p apollo -p apollo-frames
    target/debug/apollo-frames check target/debug/apollo crates/apollo-frames/v0.5.8 {{scenes}}

# Run fast local lint checks
[unix]
lint:
    cargo fmt --check
    cargo clippy --all-targets --locked --features apollo -- -D warnings

[script("powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File")]
[windows]
lint:
    & .\scripts\windows_check.ps1 -Mode lint

# Run PR CI checks
ci filter='all()': lint
    just ci-tests "{{filter}}"

# Keep the test build independently configurable from clippy in CI.
ci-tests filter='all()':
    cargo nextest run --locked --features apollo --no-fail-fast -E "{{filter}}" --status-level fail --final-status-level slow --failure-output immediate-final --success-output never
    just maintenance-test
    just ui-hot-path-architecture-test
    just integration-assets-test

# Download the Windows SDK once (requires xwin; prompts for Microsoft's SDK license)
[unix]
setup-windows-cross *args:
    {{python}} scripts/windows_cross.py setup {{args}}

# Run Windows target lint from Unix/macOS to catch cfg(windows) compile and clippy failures before CI
[unix]
windows-lint:
    {{python}} scripts/windows_cross.py lint

# Check formatting + run unit tests + Windows target lint
[unix]
check: ci windows-lint

[script("powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File")]
[windows]
check:
    & .\scripts\windows_check.ps1 -Mode check

# Install repo-local git hooks
install-hooks:
    git config core.hooksPath .githooks
    chmod +x .githooks/pre-commit
    chmod +x .githooks/commit-msg
    @echo "installed git hooks from .githooks"

# Build release binary
[unix]
build:
    cargo build --release --locked

[windows]
build:
    cargo build --release --locked

# Non-gating full-render scaling profile for background workspaces and active panes
bench-render-scale:
    cargo test --release --locked --bin apollo render_scale_profile -- --ignored --nocapture --test-threads=1

# What 1 and 15 busy panes cost the window, core and the helper. APOLLO_TEST_CORE is core's folder.
bench-panes:
    cargo test --release --locked -p apollo --test core_load -- --ignored --nocapture

# Profile terminal target name resolution at increasing pane counts.
bench-terminal-targets:
    cargo test --release --locked --bin apollo terminal_target_lookup_profile -- --ignored --nocapture --test-threads=1

# Profile Windows foreground inspection of isolated idle shells, without a server.
[windows]
bench-process-inspection:
    cargo test --release --locked --bin apollo windows_process_inspection_profile -- --ignored --nocapture --test-threads=1

# Profile BSP split collection and construction with balanced and skewed trees.
bench-bsp-layout:
    cargo test --release --locked --bin apollo bsp_layout_profile -- --ignored --nocapture --test-threads=1

# Profile full and retained text, static-image, and unchanged-image updates.
bench-retained-graphics:
    cargo test --release --locked --bin apollo render_scale_profile_retained_graphics -- --ignored --nocapture --test-threads=1

# Profile first-batch latency and aggregate drain cost for external API bursts.
bench-api-fairness:
    cargo test --release --locked --bin apollo external_api_burst_profile -- --ignored --nocapture --test-threads=1

# Test bundled agent integration assets
integration-assets-test:
    bun test crates/apollo-app/src/integration/assets/hooks.test.ts
    bun test crates/apollo-app/src/integration/assets/apollo-agent-state.test.ts
    bun test crates/apollo-app/src/integration/assets/opencode/apollo-agent-state.test.ts
    bun test crates/apollo-app/src/integration/assets/opencode/apollo-tui-session.test.ts
    bun test crates/apollo-agents/src/hooks/assets/hooks.test.ts
    bun test crates/apollo-agents/src/hooks/assets/apollo-agent-state.test.ts
    bun test crates/apollo-agents/src/hooks/assets/opencode/apollo-agent-state.test.ts
    bun test crates/apollo-agents/src/hooks/assets/opencode/apollo-tui-session.test.ts

# Regenerate the C API bindings with bindgen-cli 0.72.1
libghostty-bindings *clang_args:
    bash scripts/generate_libghostty_bindings.sh {{clang_args}}

# Build the vendored libghostty-vt source dist
build-libghostty-vt:
    scripts/build_vendored_libghostty_vt.sh

# Print default config
default-config:
    cargo run --release --locked -- --default-config
