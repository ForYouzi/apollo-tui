import { describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const workflowPath = (name: string) => new URL(`../.github/workflows/${name}.yml`, import.meta.url);
const load = (name: string): any => Bun.YAML.parse(readFileSync(workflowPath(name), "utf8"));
// No existsSync guard: a missing workflow must fail the whole file.
const text = readFileSync(workflowPath("apollo-release"), "utf8");
const workflow = load("apollo-release");
const jobs = workflow.jobs;
const repoRoot = new URL("..", import.meta.url).pathname;

const step = (job: string, id: string): any => {
  const found = jobs[job].steps.find((s: any) => s.id === id);
  if (!found) throw new Error(`no step ${id} in ${job}`);
  return found;
};

const platforms = ["macos-aarch64", "macos-x86_64", "linux-x86_64", "linux-aarch64"];
const roles = ["apollo", "apollo-server"];
const sha = "0123456789abcdef0123456789abcdef01234567";
const line = (role: string) => `${role} 0.1.3 (herdr 0.9.5 ${sha.slice(0, 12)})`;
const record = (role: string) => `\0APOLLO_IDENTITY=${line(role)}\0`;
const zips = (version: string) => platforms.map((name) => `apollo-${version}-${name}.zip`);

/** Runs a step's script under bash in `cwd` with extra env; PATH may be prefixed with stub tools. */
const run = (script: string, cwd: string, env: Record<string, string>, stubs?: string) =>
  spawnSync("bash", ["-c", `set -euo pipefail\n${script}`], {
    cwd,
    env: { ...process.env, ...(stubs ? { PATH: `${stubs}:${process.env.PATH}` } : {}), ...env },
    encoding: "utf8",
  });

const withDir = <T>(fn: (dir: string) => T): T => {
  const dir = mkdtempSync("/var/tmp/apollo-release-test-");
  try {
    return fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

const writeTree = (dir: string, brand = "0.1.0", herdr = "0.9.5") => {
  mkdirSync(join(dir, "src"), { recursive: true });
  writeFileSync(join(dir, "src/brand.rs"), `/// Apollo's own version.\npub const APOLLO_VERSION: &str = "${brand}";\n`);
  writeFileSync(join(dir, "Cargo.toml"), `[package]\nname = "herdr"\nversion = "${herdr}"\n\n[dependencies]\nfoo = { version = "9.9.9" }\n`);
};

/** Env for real git in a fixture: no inherited GIT_* and no user or system config. */
const gitEnv = (home: string) => {
  const env: Record<string, string> = {};
  for (const [key, value] of Object.entries(process.env)) {
    if (!key.startsWith("GIT_") && value !== undefined) env[key] = value;
  }
  return { ...env, HOME: home, GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: "/dev/null" };
};

/**
 * A bare `origin` and a clone `work` with one commit pushed under `tag`
 * (annotated or lightweight). Returns the clone, its `dist` dir and the commit.
 */
const tagFixture = (dir: string, tag: string, annotated: boolean) => {
  const env = gitEnv(dir);
  const git = (cwd: string, ...args: string[]) => {
    const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd, env, encoding: "utf8" });
    if (r.status !== 0) throw new Error(`git ${args.join(" ")}: ${r.stderr}`);
    return r.stdout.trim();
  };
  git(dir, "init", "-q", "--bare", "origin.git");
  git(dir, "init", "-q", "work");
  const work = join(dir, "work");
  git(work, "commit", "-q", "--allow-empty", "-m", "release");
  if (annotated) git(work, "tag", "-a", "-m", tag, tag);
  else git(work, "tag", tag);
  git(work, "remote", "add", "origin", join(dir, "origin.git"));
  git(work, "push", "-q", "origin", "--tags");
  const dist = join(work, "dist");
  mkdirSync(dist);
  return { work, dist, sha: git(work, "rev-parse", "HEAD"), git, env };
};

/** Jobs that need no checkout, with the reason; every other job checks out. */
const NO_CHECKOUT: Record<string, string> = {
  "dry-run-bundle": "it only downloads, checks, sums and re-uploads build artifacts",
};

/** Steps the dry-run bundle and publish share, identical in both. */
const SHARED_BUNDLE_STEPS = ["download", "names", "contents", "checksums"];

/** Runs the checks job's version step; returns success and the GITHUB_OUTPUT lines. */
const versionStep = (env: Record<string, string>, brand = "0.1.0") =>
  withDir((dir) => {
    writeTree(dir, brand);
    const out = join(dir, "out");
    writeFileSync(out, "");
    const result = run(step("checks", "version").run, dir, { GITHUB_OUTPUT: out, DRY_RUN_INPUT: "", ...env });
    return { ok: result.status === 0, output: readFileSync(out, "utf8"), stderr: result.stderr };
  });

describe("apollo release workflow", () => {
  test("fires on Apollo tags, the exact short v0.1.2 tag and a dry-run dispatch; no other workflow fires on a tag", () => {
    expect(Object.keys(workflow.on).sort()).toEqual(["push", "workflow_dispatch"]);
    expect(workflow.on.push).toEqual({ tags: ["apollo-v*", "v0.1.2"] });
    const dryRun = workflow.on.workflow_dispatch.inputs.dry_run;
    expect([dryRun.type, dryRun.default]).toEqual(["boolean", true]);
    const tagged = readdirSync(new URL("../.github/workflows/", import.meta.url))
      .filter((f) => f.endsWith(".yml") && f !== "apollo-release.yml" && load(f.slice(0, -4)).on?.push?.tags);
    expect(tagged).toEqual([]);
  });

  test("jobs are checks, build, dry-run-bundle, publish with least-privilege permissions", () => {
    expect(Object.keys(jobs).sort()).toEqual(["build", "checks", "dry-run-bundle", "publish"]);
    expect(workflow.permissions).toEqual({ contents: "read" });
    expect(jobs.checks.permissions).toEqual({ contents: "read", "pull-requests": "read", issues: "read", actions: "read" });
    expect(jobs.build.permissions).toBeUndefined();
    expect(jobs["dry-run-bundle"].permissions).toEqual({ contents: "read" });
    expect(jobs.publish.permissions).toEqual({ contents: "write" });
    expect(jobs.build.needs).toBe("checks");
    expect(jobs["dry-run-bundle"].needs).toEqual(["checks", "build"]);
    expect(jobs.publish.needs).toEqual(["checks", "build"]);
    // A dispatch only bundles; only a tag push publishes.
    expect(jobs["dry-run-bundle"].if).toBe("github.event_name == 'workflow_dispatch' && needs.checks.outputs.dry_run == 'true'");
    expect(jobs.publish.if).toBe("github.event_name == 'push' && needs.checks.outputs.dry_run == 'false'");
    expect(workflow.concurrency).toEqual({ group: "apollo-release-${{ github.ref }}", "cancel-in-progress": false });
  });

  test("the admin gate is the first step of every job", () => {
    expect(Object.keys(jobs).length).toBe(4);
    for (const name of Object.keys(jobs)) {
      const gate = jobs[name].steps[0];
      expect([gate.name, gate.shell, gate.run], name).toEqual(["Require repository admins for publishing and reruns", "bash", jobs.checks.steps[0].run]);
      expect(gate.env, name).toEqual({ GH_TOKEN: "${{ github.token }}" });
      for (const line of ['for actor in "$GITHUB_ACTOR" "$GITHUB_TRIGGERING_ACTOR"; do', 'gh api "repos/$GITHUB_REPOSITORY/collaborators/$actor/permission" --jq .permission', 'if [ "$permission" != "admin" ]; then'])
        expect(gate.run, name).toContain(line);
    }
  });

  test.skipIf(process.platform === "win32")("the admin gate passes only when every actor is an admin", () => {
    const gate = jobs.checks.steps[0].run;
    withDir((dir) => {
      writeFileSync(join(dir, "gh"), `#!/bin/sh
case "$2" in
  repos/ForYouzi/apollo-tui/collaborators/admin-*/permission) echo admin ;;
  repos/ForYouzi/apollo-tui/collaborators/writer/permission) echo write ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
      for (const [actor, trigger, ok] of [
        ["admin-one", "admin-two", true],
        ["writer", "writer", false],
        ["admin-one", "writer", false],
        ["writer", "admin-one", false],
        ["admin-one", "api-error", false],
      ] as const) {
        const result = run(gate, dir, { GITHUB_REPOSITORY: "ForYouzi/apollo-tui", GITHUB_ACTOR: actor, GITHUB_TRIGGERING_ACTOR: trigger }, dir);
        expect(result.status === 0, `${actor}/${trigger}: ${result.stderr}`).toBe(ok);
      }
    });
  });

  test("the normalized tag regex accepts apollo-vX.Y.Z and -preview.N only", () => {
    const script = step("checks", "version").run;
    const match = script.match(/"\$tag" =~ (\S+)/);
    expect(match?.[1]).toBe("^apollo-v([0-9]+\\.[0-9]+\\.[0-9]+)(-preview\\.[0-9]+)?$");
    const regex = new RegExp(match![1]);
    for (const good of ["apollo-v0.1.0-preview.1", "apollo-v0.1.0", "apollo-v0.1.0-preview.12"]) {
      expect(regex.test(good), good).toBe(true);
    }
    for (const bad of ["apollo-v0.1", "v0.1.0", "apollo-v0.1.0-rc.1", "apollo-v0.1.0-preview", "apollo-v0.1.0-preview.1.2"]) {
      expect(regex.test(bad), bad).toBe(false);
    }
  });

  test.skipIf(process.platform === "win32")("the version step ties the tag core to APOLLO_VERSION and makes dispatch a dry run", () => {
    const push = (tag: string) => ({ GITHUB_EVENT_NAME: "push", GITHUB_REF_NAME: tag });
    expect(versionStep(push("apollo-v0.1.0")).output).toBe("version=0.1.0\ntag=apollo-v0.1.0\ndry_run=false\n");
    expect(versionStep(push("apollo-v0.1.0-preview.1")).output).toBe(
      "version=0.1.0-preview.1\ntag=apollo-v0.1.0-preview.1\ndry_run=false\n",
    );
    for (const bad of ["apollo-v0.1", "v0.1.0", "apollo-v0.1.0-rc.1", "apollo-v0.1.1", "apollo-v0.2.0-preview.1"]) {
      expect(versionStep(push(bad)).ok, bad).toBe(false);
    }
    expect(versionStep(push("apollo-v0.2.0"), "0.2.0").ok).toBe(true);
    const short = { ...push("v0.1.2"), GITHUB_REPOSITORY: "ForYouzi/apollo-tui" };
    expect(versionStep(short, "0.1.2").output).toBe("version=0.1.2\ntag=v0.1.2\ndry_run=false\n");
    expect(versionStep(short, "0.1.3").ok).toBe(false);
    expect(versionStep({ ...short, GITHUB_REPOSITORY: "herdrdev/herdr" }, "0.1.2").ok).toBe(false);
    expect(versionStep({ ...short, GITHUB_REF_NAME: "v0.1.3" }, "0.1.3").ok).toBe(false);
    const dispatch = { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF_NAME: "master", DRY_RUN_INPUT: "true" };
    expect(versionStep(dispatch).output).toBe("version=0.1.0-dryrun\ntag=\ndry_run=true\n");
    // Real releases only come from a tag push.
    expect(versionStep({ ...dispatch, DRY_RUN_INPUT: "false" }).ok).toBe(false);
    for (const bad of ["0.1.1-dryrun", '0.1.1";\npub const APOLLO_VERSION: &str = "0.1.1', "../0.1.1", "0.1.x"]) expect(versionStep(dispatch, bad).ok, bad).toBe(false);
    expect(step("checks", "version").env).toEqual({ DRY_RUN_INPUT: "${{ inputs.dry_run }}" });
    expect(jobs.checks.outputs).toEqual({
      version: "${{ steps.version.outputs.version }}",
      tag: "${{ steps.version.outputs.tag }}",
      dry_run: "${{ steps.version.outputs.dry_run }}",
      body_b64: "${{ steps.release_notes.outputs.body_b64 }}",
    });
  });

  test("every job checks out the code, unless NO_CHECKOUT says why not", () => {
    for (const [name, job] of Object.entries<any>(jobs)) {
      const checkouts = job.steps.filter((s: any) => s.uses?.startsWith("actions/checkout@"));
      if (name in NO_CHECKOUT) {
        expect(checkouts, name).toEqual([]);
        // Without a tree, no step may read one.
        for (const s of job.steps.slice(1).filter((s: any) => s.run)) {
          expect(s.run, `${name}: ${s.name}`).not.toMatch(/\bsrc\/|Cargo\.|\.github\/|\bgit /);
        }
        continue;
      }
      expect(checkouts.length, name).toBe(1);
      expect(job.steps.indexOf(checkouts[0]), name).toBe(1);
      expect(checkouts[0].with["persist-credentials"], name).toBe(false);
    }
    const notesCheckout = jobs.publish.steps.find((s: any) => s.uses?.startsWith("actions/checkout@"));
    expect(notesCheckout.with.ref).toBe("${{ github.sha }}");
    expect(notesCheckout.with["sparse-checkout"]).toBe("/LICENSE");
    expect(notesCheckout.with["sparse-checkout-cone-mode"]).toBe(false);
    for (const name of Object.keys(NO_CHECKOUT)) expect(jobs[name], name).toBeDefined();
  });

  test("checks runs this workflow's bun test and the required docs gate", () => {
    const steps = jobs.checks.steps;
    const bunAt = steps.findIndex((s: any) => s.uses?.startsWith("oven-sh/setup-bun@"));
    const tests = step("checks", "workflow-tests");
    expect(tests.run.trim()).toBe("bun test scripts/apollo-release-workflow.test.ts");
    expect(steps.indexOf(tests)).toBeGreaterThan(bunAt);
    const docs = step("checks", "docs-gate");
    expect(docs.run.trim()).toBe("sh scripts/check-apollo-docs.sh");
    expect(docs.run).toContain("sh scripts/check-apollo-docs.sh");
    expect(docs.if).toBeUndefined();
    expect(tests.if).toBeUndefined();
  });

  test.skipIf(process.platform === "win32")("the docs gate fails when missing and propagates script failures", () => {
    const docs = step("checks", "docs-gate").run;
    withDir((dir) => {
      expect(run(docs, dir, {}).status).not.toBe(0);
      mkdirSync(join(dir, "scripts"));
      writeFileSync(join(dir, "scripts/check-apollo-docs.sh"), "echo docs-ran; exit 3\n");
      const result = run(docs, dir, {});
      expect(result.stdout).toContain("docs-ran");
      expect(result.status).not.toBe(0);
    });
  });

  test("checks requires the tag on origin/master, then runs the release gate", () => {
    const checkout = jobs.checks.steps.find((s: any) => s.uses?.startsWith("actions/checkout@"));
    expect(checkout.with["fetch-depth"]).toBe(0);
    const ancestry = step("checks", "ancestry");
    expect(ancestry.if).toBe("github.event_name == 'push'");
    expect(ancestry.run).toContain("git fetch --no-tags origin master:refs/remotes/origin/master");
    expect(ancestry.run).toContain('git merge-base --is-ancestor "$GITHUB_SHA" origin/master');
    expect(step("checks", "gate").run.trim().split("\n")).toEqual([
      "just lint",
      "cargo nextest run --locked",
      "cargo nextest run --locked --features apollo",
      "cargo build --release --locked --features apollo --bin apollo --bin apollo-server",
    ]);
  });

  test("every action is SHA-pinned, non-artifact pins match ci.yml, and Zig is 0.16.0", () => {
    const pins = new Set([...readFileSync(workflowPath("ci"), "utf8").matchAll(/uses: (\S+@[0-9a-f]{40})/g)].map((m) => m[1]));
    for (const [name, job] of Object.entries<any>(jobs)) for (const s of job.steps.filter((s: any) => s.uses)) {
      expect(s.uses, `${name}: ${s.uses}`).toMatch(/^[\w.-]+\/[\w./-]+@[0-9a-f]{40}$/);
      if (!/^actions\/(upload|download)-artifact@/.test(s.uses)) expect(pins.has(s.uses), `${name}: ${s.uses}`).toBe(true);
    }
    for (const name of ["checks", "build"]) {
      const zig = jobs[name].steps.find((s: any) => s.uses?.startsWith("vercel-labs/setup-zig@"));
      expect(zig.with.version, name).toBe("0.16.0");
      const rust = jobs[name].steps.find((s: any) => s.uses?.startsWith("dtolnay/rust-toolchain@"));
      expect(rust.with.toolchain, name).toBe("${{ env.RUST_TOOLCHAIN_VERSION }}");
    }
    expect(workflow.env.RUST_TOOLCHAIN_VERSION).toBe(load("ci").env.RUST_TOOLCHAIN_VERSION);
    const tools = jobs.checks.steps.find((s: any) => s.uses?.startsWith("taiki-e/install-action@"));
    expect(tools.with.tool).toBe("just,cargo-nextest");
  });

  test("ci.yml's contracts job runs this suite and the published catalog check", () => {
    const runs = load("ci").jobs.contracts.steps.map((s: any) => s.run).filter(Boolean);
    expect(runs).toContain("bun test scripts/apollo-release-workflow.test.ts");
    expect(runs).toContain("python3 scripts/agent_detection_manifest_check.py --require-published");
    expect(runs).toContain("bash scripts/test-publish-wiki.sh");
  });

  test("hosted CI lints, builds and tests both roles on all three OSes, including the stock control", () => {
    const ci = load("ci").jobs;
    for (const job of [ci.check, ci.apollo])
      expect(job.strategy.matrix.include.map((r: any) => r.os).sort()).toEqual(["macos-15-intel", "ubuntu-latest", "windows-2022"]);
    const cmds = ci.apollo.steps.map((s: any) => s.run ?? "").join("\n");
    for (const cmd of ["cargo clippy --all-targets --locked --features apollo -- -D warnings", "cargo build --locked --features apollo --bins", "cargo nextest run --locked --features apollo", 'target/debug/herdr$ext', 'apollo-server']) expect(cmds).toContain(cmd);
    expect(ci.apollo.env.APOLLO_BUILD_COMMIT_OVERRIDE).toBe("${{ github.sha }}");
    const compat = ci["apollo-compat"].steps;
    expect(compat.find((s: any) => s.name === "Build stock herdr v0.9.5").run).toContain(`"$RUNNER_TEMP/stock/target/release/herdr" --version | cmp - <(printf 'herdr 0.9.5\\n')`);
    const live = compat.find((s: any) => s.env?.APOLLO_STOCK_HERDR);
    expect(live.env.APOLLO_STOCK_HERDR).toBe("${{ runner.temp }}/stock/target/release/herdr");
    let last = -1;
    for (const cmd of ['APOLLO_BUILD_COMMIT_OVERRIDE="$(git rev-parse --short=12 HEAD^)" cargo build --locked --features apollo --bin apollo-server',
      'cp target/debug/apollo-server "$RUNNER_TEMP/apollo-server-other-build"', 'export APOLLO_COMPAT_PRIOR_SERVER="$RUNNER_TEMP/apollo-server-other-build"',
      'cargo build --locked --features apollo --bin apollo --bin apollo-server', "cargo nextest run --locked --features apollo -E 'binary(apollo_stock_server) | binary(apollo_cli)'",
      'scripts/apollo-accept.sh "$PWD/target/debug/apollo" "$APOLLO_STOCK_HERDR" --apollo-server "$PWD/target/debug/apollo-server"']) {
      const at = live.run.indexOf(cmd);
      expect(at, cmd).toBeGreaterThan(last);
      last = at;
    }
    const proof = compat.find((s: any) => s.id === "cold-evidence");
    expect(proof).toBeDefined();
    expect(compat.indexOf(proof)).toBeGreaterThan(compat.indexOf(live));
    expect(live.run).toContain('tee "$RUNNER_TEMP/apollo-accept.log"');
    expect(live.run).toContain('set -euo pipefail');
  });

  test.skipIf(process.platform === "win32")("compat CI fails without one successful cold observation for each runtime", () => {
    const verify = load("ci").jobs["apollo-compat"].steps.find((s: any) => s.id === "cold-evidence");
    expect(verify).toBeDefined();
    withDir((dir) => {
      const attempt = (rows: object[], commit = sha) => {
        writeFileSync(join(dir, "apollo-accept.log"), ["ok: other checks", ...rows.map(row => JSON.stringify(row))].join("\n"));
        return run(verify.run, dir, { RUNNER_TEMP: dir, GITHUB_SHA: commit }).status;
      };
      const stock = { check: "cold-agent-name", runtime: "stock", reader: "herdr 0.9.5", server: "herdr 0.9.5", writer: line("apollo"),
        pane: "w1:p1", server_pids: [10, 11, 12], before_stop: "reviewer", after_pi_report: null };
      const companion = { ...stock, runtime: "companion", server: line("apollo-server"), pane: "w0Z:pA1", server_pids: [13, 12, 10, 11],
        after_pi_report: "reviewer", after_clear_and_restart: null };
      for (const length of [7, 8, 11, 12]) {
        const stamp = (s: string) => s.replace(sha.slice(0, 12), sha.slice(0, length));
        expect(attempt([{ ...stock, writer: stamp(stock.writer) }, { ...companion, writer: stamp(companion.writer), server: stamp(companion.server) }])).toBe(0);
      }
      const rejected = (rows: object[], why: string) => expect(attempt(rows), why).not.toBe(0);
      rejected([{ ...stock, server: companion.server }, { ...companion, server: stock.server }], "swapped servers");
      rejected([stock, { ...companion, writer: companion.writer.replace(sha.slice(0, 12), sha.slice(0, 8)), server: companion.server.replace(sha.slice(0, 12), sha.slice(0, 8)) }], "different matching writer");
      for (const bad of ["unrelated", "herdr 0.9.5-extra", "apollo-server 0.1.3 (herdr 0.9.5 0123456789ab)"])
        rejected([{ ...stock, server: bad }, companion], "invalid stock runtime");
      for (const change of [["0.1.3", "0.1.x"], ["0.1.3", "0.1.3-preview.1"], ["0.9.5", "0.9.50"], ["apollo ", "xapollo "], [")", ")\n"],
        [sha.slice(0, 12), ""], [sha.slice(0, 12), sha.slice(0, 6)], [sha.slice(0, 12), sha.slice(0, 13)], [sha.slice(0, 12), "deadbeef"]]) {
        const writer = stock.writer.replace(change[0], change[1]);
        rejected([{ ...stock, writer }, { ...companion, writer, server: writer.replace("apollo ", "apollo-server ") }], writer);
      }
      for (const server of [stock.server, stock.writer, companion.server.replace("0.1.3", "0.1.0"), companion.server.replace("0.9.5", "0.9.6"), companion.server.replace(sha.slice(0, 12), "deadbeef")])
        rejected([stock, { ...companion, server }], "wrong companion identity");
      for (const [index, row] of [stock, companion].entries()) {
        const mutate = (fields: object) => rejected(index === 0 ? [{ ...stock, ...fields }, companion] : [stock, { ...companion, ...fields }], `${row.runtime}: ${JSON.stringify(fields)}`);
        for (const reader of [undefined, "apollo", "herdr 0.9.50"]) mutate({ reader });
        for (const pane of [undefined, "", "w1", "w:p1", "w1:p", "wI:pu", "w1:p1\n"]) mutate({ pane });
        const pids = row.server_pids, tail = pids.slice(1);
        for (const server_pids of [undefined, [], tail, [...pids, 14], [pids[1], ...tail], [-1, ...tail], [0, ...tail],
          [true, ...tail], ["1", ...tail], [2.5, ...tail], { length: pids.length }]) mutate({ server_pids });
      }
      for (const bad of [[], [stock], [companion], [stock, stock], [stock, companion, companion], [stock, { ...companion, after_pi_report: null }],
        [{ ...stock, after_pi_report: "reviewer" }, companion], [stock, { ...companion, after_clear_and_restart: "reviewer" }],
        [stock, { ...companion, before_stop: null }], [stock, { ...companion, check: "other" }]]) expect(attempt(bad)).not.toBe(0);
    });
  }, 30_000);

  test("run scripts never interpolate expressions", () => {
    for (const [name, job] of Object.entries<any>(jobs)) {
      for (const s of job.steps.filter((s: any) => s.run)) expect(s.run, `${name}: ${s.name}`).not.toContain("${{");
    }
  });

  test("build covers exactly four Unix targets and no Windows", () => {
    // macOS arm64 cross-compiles on Intel: arm64 runners are often never acquired.
    expect(jobs.build.strategy.matrix.include.map((row: any) => [row.os, row.name, row.target])).toEqual([
      ["macos-15-intel", "macos-aarch64", "aarch64-apple-darwin"],
      ["macos-15-intel", "macos-x86_64", "x86_64-apple-darwin"],
      ["ubuntu-latest", "linux-x86_64", "x86_64-unknown-linux-gnu"],
      ["ubuntu-24.04-arm", "linux-aarch64", "aarch64-unknown-linux-gnu"],
    ]);
    expect(text.toLowerCase()).not.toContain("windows");
    expect(text).not.toContain(".exe");
    expect(jobs.build.env).toEqual({
      APOLLO_BUILD_COMMIT_OVERRIDE: "${{ github.sha }}",
      VERSION: "${{ needs.checks.outputs.version }}",
      PLATFORM: "${{ matrix.name }}",
      TARGET: "${{ matrix.target }}",
    });
    expect(step("build", "build").run).toContain('cargo build --release --locked --features apollo --bin apollo --bin apollo-server --target "$TARGET"');
  });

  test.skipIf(process.platform === "win32")("native smoke requires both exact successful role/version lines from the real tree", () => {
    withDir((dir) => {
      mkdirSync(join(dir, "src"));
      for (const f of ["src/brand.rs", "Cargo.toml"]) writeFileSync(join(dir, f), readFileSync(join(repoRoot, f)));
      const attempt = (role: string, stdout: string, status = 0, commit = sha) => {
        for (const name of roles) writeFileSync(join(dir, name),
          `#!/bin/sh\n[ "$1" = --version ] || exit 2\nprintf '%s' '${name === role ? stdout : line(name) + "\n"}'\nexit ${name === role ? status : 0}\n`, { mode: 0o755 });
        return run(step("build", "smoke").run, dir, { TARGET: "x86_64-unknown-linux-gnu", GITHUB_SHA: commit }).status;
      };
      for (const role of roles) {
        const good = line(role) + "\n";
        expect(attempt(role, good)).toBe(0);
        for (const bad of [line(roles.find(r => r !== role)!) + "\n", good.replace("0.1.3", "0.1.0"), good.replace("0.9.5", "0.9.50"), good.replace(sha.slice(0, 12), "deadbeefdead"), good + "\n", "herdr 0.9.5\n"])
          expect(attempt(role, bad), role + ": " + bad).not.toBe(0);
        expect(attempt(role, good, 1)).not.toBe(0);
        expect(attempt(role, good, 0, sha.slice(0, 12))).not.toBe(0);
      }
    });
  });

  test("build validates its package with the same checks as publish before native smoke or upload", () => {
    const steps = jobs.build.steps;
    const contents = step("build", "contents");
    expect(contents.run).toBe(step("publish", "contents").run);
    const order = [step("build", "package"), contents, step("build", "smoke"), steps.find((s: any) => s.uses?.startsWith("actions/upload-artifact@"))];
    for (let i = 1; i < order.length; ++i) expect(steps.indexOf(order[i])).toBeGreaterThan(steps.indexOf(order[i-1]));
  });

  test.skipIf(process.platform === "win32")("only the two top-level role binaries are zipped", () => {
    withDir((dir) => {
      for (const bin of [...roles, "herdr"]) writeFileSync(join(dir, bin), "bin\n", { mode: 0o755 });
      const result = run(step("build", "package").run, dir, { VERSION: "0.1.2", PLATFORM: "linux-x86_64" });
      expect(result.status, result.stderr).toBe(0);
      const list = spawnSync("unzip", ["-Z1", join(dir, "apollo-0.1.2-linux-x86_64.zip")], { encoding: "utf8" });
      expect(list.stdout.trim().split("\n").sort()).toEqual(roles);
    });
    const upload = jobs.build.steps.find((s: any) => s.uses?.startsWith("actions/upload-artifact@"));
    expect(upload.with).toEqual({
      name: "apollo-${{ matrix.name }}",
      path: "apollo-${{ needs.checks.outputs.version }}-${{ matrix.name }}.zip",
      "if-no-files-found": "error",
    });
  });

  // Construct real ZIP entries (including duplicate names and Unix modes) with
  // identifiable thin ELF/Mach-O headers. No artifact binary is ever executed.
  const writeZip = (dir: string, version: string, platform: string, members: ReturnType<typeof pair>) => {
    const script = `import json, struct, sys, zipfile
with zipfile.ZipFile(sys.argv[1], 'w') as archive:
    for name, mode, arch, body in json.loads(sys.argv[2]):
        if arch.startswith('linux'):
            h = struct.pack('<16sHHIQQQIHHHHHH', b'\\x7fELF\\x02\\x01\\x01', 2, 62 if arch.endswith('x86_64') else 183, 1, 0x401000, 64, 0, 0, 64, 56, 1, 0, 0, 0)
            h += struct.pack('<IIQQQQQQ', 1, 5, 0, 0x400000, 0x400000, 192, 192, 0x1000)
        elif arch.startswith('macos'):
            h = struct.pack('<8I', 0xfeedfacf, 0x1000007 if arch.endswith('x86_64') else 0x100000c, 3 if arch.endswith('x86_64') else 0, 2, 0, 0, 0, 0)
        elif arch == 'universal':
            h = bytes.fromhex('cafebabe00000002')
        else:
            h = b'not a binary'
        entry = zipfile.ZipInfo(name)
        entry.create_system, entry.external_attr = 3, mode << 16
        archive.writestr(entry, h + b'payload' + body.encode())`;
    const result = spawnSync("python3", ["-I", "-c", script, join(dir, `apollo-${version}-${platform}.zip`), JSON.stringify(members)], { encoding: "utf8" });
    expect(result.status, result.stderr).toBe(0);
  };
  const pair = (platform: string): [string, number, string, string][] => roles.map(role => [role, 0o100755, platform, record(role)]);

  test.skipIf(process.platform === "win32")("both download paths validate every member, architecture and framed identity without executing it", () => {
    withDir((dir) => {
      const dist = join(dir, "dist");
      mkdirSync(dist);
      const version = "0.1.3-dryrun";
      const env = { VERSION: version, GITHUB_SHA: sha, BUNDLE_DIR: dist };
      const contents = step("publish", "contents").run;
      expect(contents).toBe(step("dry-run-bundle", "contents").run);
      for (const platform of platforms) writeZip(dist, version, platform, pair(platform));
      const check = (vars = env) => run(contents, dir, vars);
      const ok = check();
      expect(ok.status, ok.stderr).toBe(0);
      const unknown = "linux-riscv64";
      writeZip(dist, version, unknown, pair("linux-x86_64"));
      expect(run(contents, dir, { ...env, PLATFORM: unknown }).status).not.toBe(0);
      for (const bad of [sha.slice(0, 12), sha + "x", "g".repeat(40)])
        expect(check({ ...env, GITHUB_SHA: bad }).status).not.toBe(0);
      for (const platform of platforms) {
        const reject = (members: ReturnType<typeof pair>, why: string) => {
          writeZip(dist, version, platform, members);
          expect(check().status, `${platform} ${why}`).not.toBe(0);
        };
        const good = pair(platform);
        for (const i of [0, 1]) {
          const role = roles[i];
          const changed = (fields: Partial<Record<0|1|2|3, string | number>>, why: string) => {
            const copy = pair(platform);
            Object.assign(copy[i], fields);
            reject(copy, `${role}: ${why}`);
          };
          reject([good[1-i]], `missing ${role}`);
          reject([...good, good[i]], `duplicate ${role}`);
          changed({0: `sub/${role}`}, "nested");
          changed({1: 0o100644}, "not executable");
          changed({1: 0o120777}, "symlink");
          for (const arch of [...platforms.filter(p => p !== platform), "universal", "text"])
            changed({2: arch}, arch);
          for (const bad of [record(roles[1-i]), record(role).replace("0.1.3", "0.1.0"), record(role).replace("0.9.5", "0.9.50"), record(role).replace(sha.slice(0, 12), "deadbeefdead"), record(role) + record(role), record(role) + "APOLLO_IDENTITY=\0", record(role).slice(1), record(role).slice(0, -1), record(role).slice(0, -1) + "\nextra\0", line(role).split(" ").join("\0")])
            changed({3: bad}, JSON.stringify(bad));
        }
        reject([...good, ["extra", 0o100755, platform, ""]], "extra");
        writeZip(dist, version, platform, good);
      }
    });
  }, 90_000);

  test.skipIf(process.platform === "win32")("publish checks four zips and writes a verified SHA256SUMS", () => {
    const download = jobs.publish.steps.find((s: any) => s.uses?.startsWith("actions/download-artifact@"));
    expect(download.with).toEqual({ pattern: "apollo-*", "merge-multiple": true, path: "dist" });
    for (const id of ["names", "checksums"]) expect(step("publish", id)["working-directory"], id).toBe("dist");
    expect(step("publish", "checksums").run.trim().split("\n").at(-1)).toBe("shasum -a 256 *.zip > SHA256SUMS && shasum -a 256 -c SHA256SUMS");
    withDir((dir) => {
      for (const zip of zips("0.1.0")) writeFileSync(join(dir, zip), zip);
      expect(run(step("publish", "names").run, dir, { VERSION: "0.1.0" }).status).toBe(0);
      const sums = run(step("publish", "checksums").run, dir, {});
      expect(sums.status, sums.stderr).toBe(0);
      const lines = readFileSync(join(dir, "SHA256SUMS"), "utf8").trim().split("\n");
      expect(lines.map((line) => line.split(/\s+/)[1]).sort()).toEqual(zips("0.1.0").sort());
      writeFileSync(join(dir, zips("0.1.0")[0]), "corrupted after checksumming");
      expect(run("shasum -a 256 -c SHA256SUMS", dir, {}).status).not.toBe(0);
      rmSync(join(dir, "SHA256SUMS"));
      for (const extra of [".hidden", "rogue.zip"]) {
        writeFileSync(join(dir, extra), "");
        expect(run(step("publish", "names").run, dir, { VERSION: "0.1.0" }).status).not.toBe(0);
        rmSync(join(dir, extra));
      }
      rmSync(join(dir, zips("0.1.0")[3]));
      expect(run(step("publish", "names").run, dir, { VERSION: "0.1.0" }).status).not.toBe(0);
    });
  });

  test.skipIf(process.platform === "win32")("--prerelease is added only for -preview. tags", () => {
    const release = step("publish", "release");
    expect(release.env).toEqual({ GH_TOKEN: "${{ github.token }}", RELEASE_BODY_B64: "${{ needs.checks.outputs.body_b64 }}" });
    for (const [tag, version, prerelease] of [["apollo-v0.1.0-preview.1", "0.1.0-preview.1", true], ["apollo-v0.1.0", "0.1.0", false], ["v0.1.2", "0.1.2", false]] as const) withDir((dir) => {
        const fx = tagFixture(dir, tag, true);
        writeFileSync(join(dir, "gh"), `#!/bin/sh\nprintf '%s\\n' "$@" > "${dir}/args"\ncat > "${dir}/stdin"\n`, { mode: 0o755 });
        const result = spawnSync("bash", ["-c", `set -euo pipefail\n${release.run}`], {
          cwd: fx.dist,
          env: { ...fx.env, PATH: `${dir}:${process.env.PATH}`, TAG: tag, VERSION: version, GITHUB_SHA: fx.sha, GITHUB_REPOSITORY: "ForYouzi/apollo-tui", RUNNER_TEMP: dir, RELEASE_BODY_B64: Buffer.from("metadata fixture").toString("base64") },
          encoding: "utf8",
        });
        expect(result.status, result.stderr).toBe(0);
        const args = readFileSync(join(dir, "args"), "utf8").trim().split("\n");
        expect(args.slice(0, 3)).toEqual(["release", "create", tag]);
        expect(readFileSync(join(dir, "stdin"), "utf8")).toBe("metadata fixture");
        expect(args).toContain("--verify-tag");
        expect(args[args.indexOf("--title") + 1]).toBe(`apollo ${version}`);
        expect(args[args.indexOf("--notes-file") + 1]).toBe("-");
        expect(args[args.indexOf("--repo") + 1]).toBe("ForYouzi/apollo-tui");
        expect(args.includes("--prerelease"), version).toBe(prerelease);
        expect(args.filter((a) => a.endsWith(".zip") || a === "SHA256SUMS")).toEqual([...zips(version), "SHA256SUMS"]);
    });
  });

  test("the dry-run bundle never creates a release and uploads zips plus SHA256SUMS", () => {
    const bundle = jobs["dry-run-bundle"];
    expect(bundle.permissions).toEqual({ contents: "read" });
    // Only publish may write contents or call gh beyond the admin gate.
    for (const [name, job] of Object.entries<any>(jobs)) {
      if (name !== "publish") expect(job.permissions?.contents, name).not.toBe("write");
      if (name === "publish") continue;
      for (const s of job.steps.slice(1)) {
        expect(s.run ?? "", `${name}: ${s.name}`).not.toMatch(/\bgh /);
        if (name === "checks" && s.id === "release_notes") {
          expect(s.env.GH_TOKEN).toBe("${{ github.token }}");
        } else {
          expect(s.env?.GH_TOKEN, `${name}: ${s.name}`).toBeUndefined();
        }
      }
    }
    const creators = Object.entries<any>(jobs).flatMap(([name, job]) =>
      job.steps.filter((s: any) => s.run?.includes("gh release")).map((s: any) => `${name}/${s.id}`),
    );
    expect(creators).toEqual(["publish/release"]);
    const upload = step("dry-run-bundle", "dry-run-upload");
    expect(upload.uses.startsWith("actions/upload-artifact@")).toBe(true);
    expect(upload.with.path.trim().split("\n")).toEqual(["dist/*.zip", "dist/SHA256SUMS"]);
    expect(upload.with["if-no-files-found"]).toBe("error");
    expect(upload.with.name).toBe("dryrun-apollo-${{ needs.checks.outputs.version }}");
    // The job-level `if` chooses the path; no step is conditional.
    for (const name of ["dry-run-bundle", "publish"]) {
      for (const s of jobs[name].steps) expect(s.if, `${name}: ${s.name}`).toBeUndefined();
    }
    expect(bundle.env).toEqual({ VERSION: "${{ needs.checks.outputs.version }}" });
    expect(jobs.publish.env).toEqual({
      VERSION: "${{ needs.checks.outputs.version }}",
      TAG: "${{ needs.checks.outputs.tag }}",
    });
  });

  test("the dry-run bundle and publish share identical download and check steps", () => {
    for (const id of SHARED_BUNDLE_STEPS) {
      expect(step("dry-run-bundle", id), id).toEqual(step("publish", id));
    }
    const ids = (name: string) => jobs[name].steps.map((s: any) => s.id).filter(Boolean);
    expect(ids("dry-run-bundle")).toEqual([...SHARED_BUNDLE_STEPS, "dry-run-upload"]);
    expect(ids("publish")).toEqual([...SHARED_BUNDLE_STEPS, "release"]);
  });

  test.skipIf(process.platform === "win32")("publish creates the release only while origin's tag names GITHUB_SHA", () => {
    const release = step("publish", "release").run;
    const lines = release.split("\n");
    const check = lines.findIndex((line: string) => line.includes('git ls-remote origin "refs/tags/$TAG^{}"'));
    const create = lines.findIndex((line: string) => line.includes("gh release create"));
    expect(check).toBeGreaterThanOrEqual(0);
    expect(create).toBeGreaterThan(check);
    for (const annotated of [true, false]) {
      withDir((dir) => {
        const tag = "apollo-v0.1.0";
        const fx = tagFixture(dir, tag, annotated);
        writeFileSync(join(dir, "gh"), `#!/bin/sh\nprintf '%s\\n' "$@" > "${dir}/args"\ncat > "${dir}/stdin"\n`, { mode: 0o755 });
        const body = "resolved issue and merged PR\n".repeat(1800);
        const attempt = (sha: string, releaseTag = tag) => {
          rmSync(join(dir, "args"), { force: true });
          rmSync(join(dir, "stdin"), { force: true });
          const env = { ...fx.env, TAG: releaseTag, VERSION: "0.1.0", GITHUB_SHA: sha, GITHUB_REPOSITORY: "ForYouzi/apollo-tui", RUNNER_TEMP: dir, RELEASE_BODY_B64: Buffer.from(body).toString("base64") };
          const result = spawnSync("bash", ["-c", `set -euo pipefail\n${release}`], {
            cwd: fx.dist,
            env: { ...env, PATH: `${dir}:${process.env.PATH}` },
            encoding: "utf8",
          });
          let created = false;
          try {
            created = readFileSync(join(dir, "args"), "utf8").startsWith("release\ncreate\n");
          } catch {}
          return { ok: result.status === 0, created, stderr: result.stderr };
        };
        const kind = annotated ? "annotated" : "lightweight";
        const good = attempt(fx.sha);
        expect(good.ok && good.created, `${kind}: ${good.stderr}`).toBe(true);
        expect(readFileSync(join(dir, "stdin"), "utf8")).toBe(body);
        const upstream = spawnSync("bash", ["-ec", release], {
          cwd: fx.dist, env: { ...fx.env, PATH: `${dir}:${process.env.PATH}`, TAG: tag, VERSION: "0.1.0", GITHUB_SHA: fx.sha, GITHUB_REPOSITORY: "herdrdev/herdr", RUNNER_TEMP: dir, RELEASE_BODY_B64: Buffer.from(body).toString("base64") },
        });
        expect(upstream.status).not.toBe(0);
        const moved = attempt("0".repeat(40));
        expect(moved.ok || moved.created, `${kind} moved`).toBe(false);
        expect(moved.stderr, kind).toContain("error:");
        const missing = attempt(fx.sha, "apollo-v9.9.9");
        expect(missing.ok || missing.created, `${kind} missing`).toBe(false);
      });
    }
  });

  test.skipIf(process.platform === "win32")("release metadata fixtures cover exact ancestry, previews and completed references", () => {
    const result = spawnSync("python3", ["-I", "-B", "scripts/test_apollo_release_notes.py"], { cwd: repoRoot, encoding: "utf8" });
    expect(result.status, result.stderr).toBe(0);
  });

  test("no release-note document or generated asset is stored", () => {
    expect(existsSync(new URL("../.github/apollo-release-notes.md", import.meta.url))).toBe(false);
    expect(step("publish", "release").run).toContain('--notes-file -');
    expect(step("checks", "release_notes").run).toContain('scripts/apollo_release_notes.py');
    expect(step("dry-run-bundle", "dry-run-upload").with.path.trim().split("\n")).toEqual(["dist/*.zip", "dist/SHA256SUMS"]);
  });
});
