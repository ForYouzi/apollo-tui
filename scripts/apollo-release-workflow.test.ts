import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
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
  test("fires on apollo-v* tags and a dry-run dispatch; no other workflow fires on a tag", () => {
    expect(Object.keys(workflow.on).sort()).toEqual(["push", "workflow_dispatch"]);
    expect(workflow.on.push).toEqual({ tags: ["apollo-v*"] });
    const dryRun = workflow.on.workflow_dispatch.inputs.dry_run;
    expect([dryRun.type, dryRun.default]).toEqual(["boolean", true]);
    const tagged = readdirSync(new URL("../.github/workflows/", import.meta.url))
      .filter((f) => f.endsWith(".yml") && f !== "apollo-release.yml" && load(f.slice(0, -4)).on?.push?.tags);
    expect(tagged).toEqual([]);
  });

  test("jobs are checks, build, dry-run-bundle, publish with least-privilege permissions", () => {
    expect(Object.keys(jobs).sort()).toEqual(["build", "checks", "dry-run-bundle", "publish"]);
    expect(workflow.permissions).toEqual({ contents: "read" });
    expect(jobs.checks.permissions).toBeUndefined();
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

  test("the tag regex accepts apollo-vX.Y.Z and -preview.N only", () => {
    const script = step("checks", "version").run;
    const match = script.match(/=~ (\S+)/);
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
    const dispatch = { GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REF_NAME: "master", DRY_RUN_INPUT: "true" };
    expect(versionStep(dispatch).output).toBe("version=0.1.0-dryrun\ntag=\ndry_run=true\n");
    // Real releases only come from a tag push.
    expect(versionStep({ ...dispatch, DRY_RUN_INPUT: "false" }).ok).toBe(false);
    expect(step("checks", "version").env).toEqual({ DRY_RUN_INPUT: "${{ inputs.dry_run }}" });
    expect(jobs.checks.outputs).toEqual({
      version: "${{ steps.version.outputs.version }}",
      tag: "${{ steps.version.outputs.tag }}",
      dry_run: "${{ steps.version.outputs.dry_run }}",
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
    for (const name of Object.keys(NO_CHECKOUT)) expect(jobs[name], name).toBeDefined();
  });

  test("checks runs this workflow's bun test and the docs gate when present", () => {
    const steps = jobs.checks.steps;
    const bunAt = steps.findIndex((s: any) => s.uses?.startsWith("oven-sh/setup-bun@"));
    const tests = step("checks", "workflow-tests");
    expect(tests.run.trim()).toBe("bun test scripts/apollo-release-workflow.test.ts");
    expect(steps.indexOf(tests)).toBeGreaterThan(bunAt);
    const docs = step("checks", "docs-gate");
    expect(docs.run).toContain("if [ -f scripts/check-apollo-docs.sh ]; then");
    expect(docs.run).toContain("sh scripts/check-apollo-docs.sh");
    expect(docs.if).toBeUndefined();
    expect(tests.if).toBeUndefined();
  });

  test.skipIf(process.platform === "win32")("the docs gate runs the script only when it exists", () => {
    const docs = step("checks", "docs-gate").run;
    withDir((dir) => {
      expect(run(docs, dir, {}).status).toBe(0);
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
      "cargo build --release --locked --features apollo --bin apollo",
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
    expect(step("build", "build").run.trim()).toBe(
      'cargo build --release --locked --features apollo --bin apollo --target "$TARGET"\ncp "target/$TARGET/release/apollo" apollo',
    );
  });

  test.skipIf(process.platform === "win32")("the smoke check wants apollo 0.1.0 (herdr 0.9.5 <sha12>)", () => {
    const smoke = step("build", "smoke").run;
    const sha = "0123456789abcdef0123456789abcdef01234567";
    const attempt = (line: string, tree: (dir: string) => void = (dir) => writeTree(dir)) =>
      withDir((dir) => {
        tree(dir);
        writeFileSync(join(dir, "apollo"), `#!/bin/sh\necho '${line}'\n`, { mode: 0o755 });
        return run(smoke, dir, { GITHUB_SHA: sha, TARGET: "x86_64-unknown-linux-gnu" }).status === 0;
      });
    expect(attempt("apollo 0.1.0 (herdr 0.9.5 0123456789ab)")).toBe(true);
    expect(attempt("apollo 0.1.0 (herdr 0.9.5 deadbeef)")).toBe(false);
    expect(attempt("herdr 0.9.5")).toBe(false);
    // The real tree yields the expected prefix.
    const real = (dir: string) => {
      mkdirSync(join(dir, "src"));
      writeFileSync(join(dir, "src/brand.rs"), readFileSync(join(repoRoot, "src/brand.rs")));
      writeFileSync(join(dir, "Cargo.toml"), readFileSync(join(repoRoot, "Cargo.toml")));
    };
    expect(attempt("apollo 0.1.0 (herdr 0.9.5 0123456789ab)", real)).toBe(true);
  });

  test.skipIf(process.platform === "win32")("a cross-built arm64 apollo is checked by its embedded version", () => {
    const smoke = step("build", "smoke").run;
    const sha = "0123456789abcdef0123456789abcdef01234567";
    // A stub uname makes every host look like the Intel builder, so this
    // path runs even on an arm64 machine.
    const attempt = (bytes: string) =>
      withDir((dir) => {
        writeTree(dir);
        const stubs = join(dir, "stubs");
        mkdirSync(stubs);
        writeFileSync(join(stubs, "uname"), "#!/bin/sh\necho x86_64\n", { mode: 0o755 });
        writeFileSync(join(dir, "apollo"), bytes);
        return run(smoke, dir, { GITHUB_SHA: sha, TARGET: "aarch64-apple-darwin" }, stubs).status === 0;
      });
    const id = (line: string) => `bin\0APOLLO_IDENTITY=${line}\0bin`;
    expect(attempt(id("apollo 0.1.0 (herdr 0.9.5 0123456789ab)"))).toBe(true);
    // Each piece present but a version wrong, or only a prefix: rejected.
    expect(attempt(id("apollo 0.1.0-preview.1 (herdr 0.9.50 0123456789ab)"))).toBe(false);
    expect(attempt(id("apollo 0.1.0 (herdr 0.9.5 deadbeefdead)"))).toBe(false);
    expect(attempt("\0apollo \0" + "0.1.0\0 (herdr \0" + "0.9.5\0 0123456789ab)\0")).toBe(false);
    // The field must end at its NUL: trailing text after a newline, or a
    // second identity, is not the expected line.
    expect(attempt(id("apollo 0.1.0 (herdr 0.9.5 0123456789ab)\nextra"))).toBe(false);
    expect(attempt(id("apollo 0.1.0 (herdr 0.9.5 0123456789ab)") + id("apollo 0.1.0 (herdr 0.9.5 0123456789ab)"))).toBe(false);
    // A second, empty identity record makes two.
    expect(attempt(id("apollo 0.1.0 (herdr 0.9.5 0123456789ab)") + "\0APOLLO_IDENTITY=\0")).toBe(false);
    // A field with no closing NUL (end-of-file ends it) is incomplete.
    expect(attempt("bin\0APOLLO_IDENTITY=apollo 0.1.0 (herdr 0.9.5 0123456789ab)")).toBe(false);
    // A complete field as the very last bytes still counts.
    expect(attempt("bin\0APOLLO_IDENTITY=apollo 0.1.0 (herdr 0.9.5 0123456789ab)\0")).toBe(true);
  });

  test.skipIf(process.platform === "win32")("a binary of the wrong arch fails the arch check on every target", () => {
    const arch = step("build", "arch").run;
    // Stub lipo/file report what the binary claims to be; its identity is always right.
    const reports: Record<string, { lipo: string; file: string }> = {
      "aarch64-apple-darwin": { lipo: "arm64", file: "" },
      "x86_64-apple-darwin": { lipo: "x86_64", file: "" },
      "x86_64-unknown-linux-gnu": { lipo: "", file: "apollo: ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV)" },
      "aarch64-unknown-linux-gnu": { lipo: "", file: "apollo: ELF 64-bit LSB pie executable, ARM aarch64, version 1 (SYSV)" },
    };
    const targets = Object.keys(reports);
    const attempt = (target: string, claims: string) =>
      withDir((dir) => {
        const stubs = join(dir, "stubs");
        mkdirSync(stubs);
        writeFileSync(join(stubs, "lipo"), `#!/bin/sh\necho '${reports[claims].lipo || "x86_64 arm64"}'\n`, { mode: 0o755 });
        writeFileSync(join(stubs, "file"), `#!/bin/sh\necho '${reports[claims].file || "apollo: Mach-O 64-bit executable"}'\n`, { mode: 0o755 });
        writeFileSync(join(dir, "apollo"), "bin\0APOLLO_IDENTITY=apollo 0.1.0 (herdr 0.9.5 0123456789ab)\0bin");
        return run(arch, dir, { TARGET: target }, stubs).status === 0;
      });
    for (const target of targets) {
      for (const claims of targets) expect(attempt(target, claims), `${target} built as ${claims}`).toBe(target === claims);
    }
    // A universal binary is not an arm64 binary.
    expect(attempt("aarch64-apple-darwin", "x86_64-unknown-linux-gnu")).toBe(false);
    // A target with no arch rule fails closed.
    expect(attempt("riscv64gc-unknown-linux-gnu", "x86_64-unknown-linux-gnu")).toBe(false);
  });

  test.skipIf(process.platform === "win32")("only the apollo binary is zipped", () => {
    withDir((dir) => {
      for (const bin of ["apollo", "herdr"]) writeFileSync(join(dir, bin), "bin\n", { mode: 0o755 });
      const result = run(step("build", "package").run, dir, { VERSION: "0.1.0", PLATFORM: "linux-x86_64" });
      expect(result.status, result.stderr).toBe(0);
      const list = spawnSync("unzip", ["-Z1", join(dir, "apollo-0.1.0-linux-x86_64.zip")], { encoding: "utf8" });
      expect(list.stdout.trim()).toBe("apollo");
    });
    const upload = jobs.build.steps.find((s: any) => s.uses?.startsWith("actions/upload-artifact@"));
    expect(upload.with).toEqual({
      name: "apollo-${{ matrix.name }}",
      path: "apollo-${{ needs.checks.outputs.version }}-${{ matrix.name }}.zip",
      "if-no-files-found": "error",
    });
  });

  test.skipIf(process.platform === "win32")("publish checks four zips and writes a verified SHA256SUMS", () => {
    const download = jobs.publish.steps.find((s: any) => s.uses?.startsWith("actions/download-artifact@"));
    expect(download.with).toEqual({ pattern: "apollo-*", "merge-multiple": true, path: "dist" });
    for (const id of ["names", "checksums", "contents"]) expect(step("publish", id)["working-directory"], id).toBe("dist");
    expect(step("publish", "checksums").run.trim().split("\n").at(-1)).toBe("shasum -a 256 *.zip > SHA256SUMS && shasum -a 256 -c SHA256SUMS");
    withDir((dir) => {
      for (const zip of zips("0.1.0")) writeFileSync(join(dir, zip), zip);
      expect(run(step("publish", "names").run, dir, { VERSION: "0.1.0" }).status).toBe(0);
      const sums = run(step("publish", "checksums").run, dir, {});
      expect(sums.status, sums.stderr).toBe(0);
      const lines = readFileSync(join(dir, "SHA256SUMS"), "utf8").trim().split("\n");
      expect(lines.map((line) => line.split(/\s+/)[1]).sort()).toEqual(zips("0.1.0").sort());
      rmSync(join(dir, "SHA256SUMS"));
      rmSync(join(dir, zips("0.1.0")[3]));
      expect(run(step("publish", "names").run, dir, { VERSION: "0.1.0" }).status).not.toBe(0);
    });
  });

  test.skipIf(process.platform === "win32")("--prerelease is added only for -preview. tags", () => {
    const release = step("publish", "release");
    expect(release.env).toEqual({ GH_TOKEN: "${{ github.token }}" });
    for (const [version, prerelease] of [["0.1.0-preview.1", true], ["0.1.0", false]] as const) withDir((dir) => {
        const tag = `apollo-v${version}`;
        const fx = tagFixture(dir, tag, true);
        writeFileSync(join(dir, "gh"), `#!/bin/sh\nprintf '%s\\n' "$@" > "${dir}/args"\n`, { mode: 0o755 });
        const result = spawnSync("bash", ["-c", `set -euo pipefail\n${release.run}`], {
          cwd: fx.dist,
          env: { ...fx.env, PATH: `${dir}:${process.env.PATH}`, TAG: tag, VERSION: version, GITHUB_SHA: fx.sha, GITHUB_REPOSITORY: "ForYouzi/apollo-tui", RUNNER_TEMP: dir },
          encoding: "utf8",
        });
        expect(result.status, result.stderr).toBe(0);
        const args = readFileSync(join(dir, "args"), "utf8").trim().split("\n");
        expect(args.slice(0, 3)).toEqual(["release", "create", tag]);
        expect(args).toContain("--verify-tag");
        expect(args[args.indexOf("--title") + 1]).toBe(`apollo ${version}`);
        expect(args[args.indexOf("--notes-file") + 1]).toBe(`${dir}/apollo-release-notes.md`);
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
        expect(s.env?.GH_TOKEN, `${name}: ${s.name}`).toBeUndefined();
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
    expect(ids("publish")).toEqual([...SHARED_BUNDLE_STEPS, "notes", "release"]);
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
        writeFileSync(join(dir, "gh"), `#!/bin/sh\nprintf '%s\\n' "$@" > "${dir}/args"\n`, { mode: 0o755 });
        const attempt = (sha: string, releaseTag = tag) => {
          rmSync(join(dir, "args"), { force: true });
          const env = { ...fx.env, TAG: releaseTag, VERSION: "0.1.0", GITHUB_SHA: sha, GITHUB_REPOSITORY: "ForYouzi/apollo-tui", RUNNER_TEMP: dir };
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
        const moved = attempt("0".repeat(40));
        expect(moved.ok || moved.created, `${kind} moved`).toBe(false);
        expect(moved.stderr, kind).toContain("error:");
        const missing = attempt(fx.sha, "apollo-v9.9.9");
        expect(missing.ok || missing.created, `${kind} missing`).toBe(false);
      });
    }
  });

  test.skipIf(process.platform === "win32")("notes come from .github/apollo-release-notes.md, else a short default", () => {
    const notes = step("publish", "notes").run;
    withDir((dir) => {
      const result = run(notes, dir, { RUNNER_TEMP: dir, VERSION: "0.1.0" });
      expect(result.status, result.stderr).toBe(0);
      const fallback = readFileSync(join(dir, "apollo-release-notes.md"), "utf8");
      expect(fallback).toContain("apollo 0.1.0");
      mkdirSync(join(dir, ".github"));
      writeFileSync(join(dir, ".github/apollo-release-notes.md"), "Custom notes.\n");
      expect(run(notes, dir, { RUNNER_TEMP: dir, VERSION: "0.1.0" }).status).toBe(0);
      expect(readFileSync(join(dir, "apollo-release-notes.md"), "utf8")).toBe("Custom notes.\n");
    });
  });
});
