import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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
  test("fires on apollo-v* tags and a dry-run dispatch; upstream release cannot fire on them", () => {
    expect(Object.keys(workflow.on).sort()).toEqual(["push", "workflow_dispatch"]);
    expect(workflow.on.push).toEqual({ tags: ["apollo-v*"] });
    const dryRun = workflow.on.workflow_dispatch.inputs.dry_run;
    expect(dryRun.type).toBe("boolean");
    expect(dryRun.default).toBe(true);
    // Upstream's release.yml is `v*` (a prefix glob) and guarded to herdrdev/herdr.
    const release = load("release");
    expect(release.on).toEqual({ push: { tags: ["v*"] } });
    expect("apollo-v0.1.0".startsWith("v")).toBe(false);
    expect(release.jobs["validate-release-source"].if).toContain("github.repository == 'herdrdev/herdr'");
    expect(load("preview").on).toEqual({ push: { tags: ["preview-*"] } });
  });

  test("jobs are checks, build, publish with least-privilege permissions", () => {
    expect(Object.keys(jobs).sort()).toEqual(["build", "checks", "publish"]);
    expect(workflow.permissions).toEqual({ contents: "read" });
    expect(jobs.checks.permissions).toBeUndefined();
    expect(jobs.build.permissions).toBeUndefined();
    expect(jobs.publish.permissions).toEqual({ contents: "write" });
    expect(jobs.build.needs).toBe("checks");
    expect(jobs.publish.needs).toEqual(["checks", "build"]);
    expect(workflow.concurrency).toEqual({ group: "apollo-release-${{ github.ref }}", "cancel-in-progress": false });
  });

  test("the admin gate is the first step of all three jobs", () => {
    const upstream = load("release").jobs["validate-release-source"].steps[0];
    for (const name of ["checks", "build", "publish"]) {
      const gate = jobs[name].steps[0];
      expect(gate, name).toEqual(upstream);
      expect(gate.env, name).toEqual({ GH_TOKEN: "${{ github.token }}" });
      expect(gate.run, name).toContain('gh api "repos/$GITHUB_REPOSITORY/collaborators/$actor/permission" --jq .permission');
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

  test("every job reuses ci.yml's action pins and Zig 0.16.0", () => {
    const pins = new Set([...readFileSync(workflowPath("ci"), "utf8").matchAll(/uses: (\S+@[0-9a-f]{40})/g)].map((m) => m[1]));
    for (const p of readFileSync(workflowPath("release"), "utf8").matchAll(/uses: (actions\/\S+-artifact@[0-9a-f]{40})/g)) {
      pins.add(p[1]);
    }
    for (const [name, job] of Object.entries<any>(jobs)) {
      for (const s of job.steps.filter((s: any) => s.uses)) expect(pins.has(s.uses), `${name}: ${s.uses}`).toBe(true);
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

  test("run scripts never interpolate expressions", () => {
    for (const [name, job] of Object.entries<any>(jobs)) {
      for (const s of job.steps.filter((s: any) => s.run)) expect(s.run, `${name}: ${s.name}`).not.toContain("${{");
    }
  });

  test("build covers exactly four Unix targets and no Windows", () => {
    expect(jobs.build.strategy.matrix.include.map((row: any) => [row.os, row.name])).toEqual([
      ["macos-15", "macos-aarch64"],
      ["macos-15-intel", "macos-x86_64"],
      ["ubuntu-latest", "linux-x86_64"],
      ["ubuntu-24.04-arm", "linux-aarch64"],
    ]);
    expect(text.toLowerCase()).not.toContain("windows");
    expect(text).not.toContain(".exe");
    expect(jobs.build.env).toEqual({
      APOLLO_BUILD_COMMIT_OVERRIDE: "${{ github.sha }}",
      VERSION: "${{ needs.checks.outputs.version }}",
      PLATFORM: "${{ matrix.name }}",
    });
    expect(step("build", "build").run.trim()).toBe("cargo build --release --locked --features apollo --bin apollo");
  });

  test.skipIf(process.platform === "win32")("the smoke check wants apollo 0.1.0 (herdr 0.9.5 <sha12>)", () => {
    const smoke = step("build", "smoke").run;
    const sha = "0123456789abcdef0123456789abcdef01234567";
    const attempt = (line: string, tree: (dir: string) => void = (dir) => writeTree(dir)) =>
      withDir((dir) => {
        tree(dir);
        mkdirSync(join(dir, "target/release"), { recursive: true });
        writeFileSync(join(dir, "target/release/apollo"), `#!/bin/sh\necho '${line}'\n`, { mode: 0o755 });
        return run(smoke, dir, { GITHUB_SHA: sha }).status === 0;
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

  test.skipIf(process.platform === "win32")("only the apollo binary is zipped", () => {
    withDir((dir) => {
      mkdirSync(join(dir, "target/release"), { recursive: true });
      for (const bin of ["apollo", "herdr"]) writeFileSync(join(dir, "target/release", bin), "bin\n", { mode: 0o755 });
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
    withDir((dir) => {
      writeFileSync(join(dir, "gh"), `#!/bin/sh\nprintf '%s\\n' "$@" > "${dir}/args"\n`, { mode: 0o755 });
      for (const [version, prerelease] of [["0.1.0-preview.1", true], ["0.1.0", false]] as const) {
        const tag = `apollo-v${version}`;
        const result = run(release.run, dir, { TAG: tag, VERSION: version, GITHUB_REPOSITORY: "ForYouzi/apollo-tui", RUNNER_TEMP: dir }, dir);
        expect(result.status, result.stderr).toBe(0);
        const args = readFileSync(join(dir, "args"), "utf8").trim().split("\n");
        expect(args.slice(0, 3)).toEqual(["release", "create", tag]);
        expect(args).toContain("--verify-tag");
        expect(args[args.indexOf("--title") + 1]).toBe(`apollo ${version}`);
        expect(args[args.indexOf("--notes-file") + 1]).toBe(`${dir}/apollo-release-notes.md`);
        expect(args[args.indexOf("--repo") + 1]).toBe("ForYouzi/apollo-tui");
        expect(args.includes("--prerelease"), version).toBe(prerelease);
        expect(args.filter((a) => a.endsWith(".zip") || a === "SHA256SUMS")).toEqual([...zips(version), "SHA256SUMS"]);
      }
    });
  });

  test("a dry run skips release create and uploads zips plus SHA256SUMS", () => {
    const steps = jobs.publish.steps;
    const creators = steps.filter((s: any) => s.run?.includes("gh release"));
    expect(creators.map((s: any) => s.id)).toEqual(["release"]);
    expect(step("publish", "release").if).toBe("needs.checks.outputs.dry_run == 'false'");
    const upload = step("publish", "dry-run-upload");
    expect(upload.if).toBe("needs.checks.outputs.dry_run == 'true'");
    expect(upload.uses.startsWith("actions/upload-artifact@")).toBe(true);
    expect(upload.with.path.trim().split("\n")).toEqual(["dist/*.zip", "dist/SHA256SUMS"]);
    expect(upload.with["if-no-files-found"]).toBe("error");
    // Everything else runs on both paths.
    for (const s of steps) if (!["release", "dry-run-upload"].includes(s.id)) expect(s.if, s.name).toBeUndefined();
    expect(jobs.publish.env).toEqual({
      VERSION: "${{ needs.checks.outputs.version }}",
      TAG: "${{ needs.checks.outputs.tag }}",
    });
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
