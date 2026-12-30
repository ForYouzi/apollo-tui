//! What git says about folders of another machine.
//!
//! On this computer the files of a repository are read, which is quick. There one call of git
//! answers all questions about all folders, on a thread that may wait: [`ask`]. Everything else
//! only looks at the last answers.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::discovery::GitWorktreeInfo;
use crate::git_process::too_late;
use crate::place::{place, Place, Run};

/// What git said about a folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Answer {
    /// `None` when the folder is in no repository, or isn't there.
    pub(super) info: Option<GitWorktreeInfo>,
    pub(super) branch: Option<String>,
    pub(super) ahead_behind: Option<(usize, usize)>,
}

static ANSWERS: Mutex<BTreeMap<PathBuf, Answer>> = Mutex::new(BTreeMap::new());

fn answers() -> MutexGuard<'static, BTreeMap<PathBuf, Answer>> {
    ANSWERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An alias of git, as git brings a shell to every system. The names of the lines are those that
/// `read` knows. A line about a folder comes first, so a silent one is known.
const SCRIPT: &str = concat!(
    "alias.apollo=!f() { unset GIT_DIR GIT_WORK_TREE GIT_PREFIX GIT_INDEX_FILE; ",
    "for folder do ",
    "echo folder; ",
    "cd \"$folder\" 2>/dev/null || continue; ",
    "common=$(git rev-parse --git-common-dir 2>/dev/null) || continue; ",
    "printf 'top %s\\n' \"$(git rev-parse --show-toplevel 2>/dev/null)\"; ",
    "printf 'own %s\\n' \"$(git rev-parse --absolute-git-dir)\"; ",
    "printf 'common %s\\n' \"$(git -C \"$common\" rev-parse --absolute-git-dir)\"; ",
    "printf 'branch %s\\n' \"$(git symbolic-ref --quiet --short HEAD)\"; ",
    "printf 'counts %s\\n' ",
    "\"$(git rev-list --left-right --count 'HEAD...@{upstream}' 2>/dev/null)\"; ",
    "done; }; f"
);

/// Whether nobody asked about this folder yet.
pub(crate) fn is_unknown(folder: &Path) -> bool {
    is_asked() && known(folder).is_none()
}

/// How often to look for something new. Each time costs a trip to another machine.
pub(crate) fn refresh_every() -> Duration {
    Duration::from_millis(if is_asked() { 10_000 } else { 1_500 })
}

/// A checkout by the path that git knows. On this computer all paths of it are compared instead.
pub(crate) fn checkout_root(path: &Path) -> PathBuf {
    let info = is_asked().then(|| known(path)?.info).flatten();
    info.map_or_else(|| path.to_path_buf(), |info| info.repo_root)
}

/// Whether git is asked at this place. On this computer its files are read.
pub(super) fn is_asked() -> bool {
    !place().is_here()
}

/// The last answer about a folder, or about the repository that starts there.
pub(super) fn known(folder: &Path) -> Option<Answer> {
    let answers = answers();
    let of_repository = || {
        let mut all = answers.values();
        all.find(|answer| {
            let info = answer.info.as_ref();
            info.is_some_and(|info| info.repo_root == folder)
        })
    };
    answers.get(folder).or_else(of_repository).cloned()
}

/// Asks about folders where git has to be asked. Never call it on the thread that draws. An error
/// means that a folder does not answer in time; what the others said is there.
pub(crate) fn ask(folders: &[PathBuf], limit: Duration) -> io::Result<()> {
    if !is_asked() || folders.is_empty() {
        return Ok(());
    }
    let mut silent = None;
    for (folder, answer) in ask_at(place(), folders, limit)? {
        match answer {
            Some(answer) => {
                answers().insert(folder, answer);
            }
            None => {
                answers().remove(&folder);
                silent = Some(too_late(limit));
            }
        }
    }
    silent.map_or(Ok(()), Err)
}

/// Each folder with its answer, or without one when it stays silent.
fn ask_at(
    place: &Place,
    folders: &[PathBuf],
    limit: Duration,
) -> io::Result<Vec<(PathBuf, Option<Answer>)>> {
    let mut told = Vec::new();
    while told.len() < folders.len() {
        let left: Vec<String> = folders[told.len()..]
            .iter()
            .map(|folder| folder.display().to_string())
            .collect();
        // The files that say the same here are read whoever owns them.
        let mut argv = vec!["git", "-c", "safe.directory=*", "-c", SCRIPT, "apollo"];
        argv.extend(left.iter().map(String::as_str));
        let ended = place.run(&Run {
            argv: &argv,
            env: &[("LC_ALL", "C")],
            limit,
            ..Run::default()
        })?;
        if !ended.succeeded() && !ended.timed_out {
            return Err(io::Error::other(ended.failure("git")));
        }
        let mut answers: Vec<_> = read(&ended.stdout, place.facts().is_windows())
            .into_iter()
            .map(Some)
            .collect();
        if ended.timed_out {
            // The last one was not done. The machine itself was silent when there is none.
            answers.pop();
            answers.push(None);
        }
        let done = told.len();
        told.extend(folders[done..].iter().cloned().zip(answers));
        if told.len() == done {
            return Err(io::Error::other("git gave no answer"));
        }
    }
    Ok(told)
}

/// Reads what [`SCRIPT`] wrote: an answer for every folder that it began with.
fn read(said: &[u8], windows: bool) -> Vec<Answer> {
    let path = |text: &str| {
        // Git writes `C:/work`, the system `C:\work`.
        PathBuf::from(if windows { text.replace('/', "\\") } else { text.to_owned() })
    };
    let mut answers: Vec<Answer> = Vec::new();
    for line in String::from_utf8_lossy(said).lines() {
        let (what, text) = line.split_once(' ').unwrap_or((line, ""));
        if what == "folder" {
            answers.push(Answer::default());
            continue;
        }
        let Some(answer) = answers.last_mut() else {
            continue;
        };
        if what == "top" {
            answer.info = Some(GitWorktreeInfo {
                repo_root: path(text),
                git_dir: PathBuf::new(),
                git_common_dir: PathBuf::new(),
                is_bare: text.is_empty(),
                is_linked_worktree: false,
            });
        }
        let Some(info) = &mut answer.info else {
            continue;
        };
        match what {
            "own" => {
                info.git_dir = path(text);
                if info.is_bare {
                    info.repo_root = path(text);
                }
            }
            "common" => {
                info.git_common_dir = path(text);
                info.is_linked_worktree = info.git_dir != info.git_common_dir;
            }
            "branch" => answer.branch = Some(text.to_owned()).filter(|name| !name.is_empty()),
            "counts" => answer.ahead_behind = super::status::parse_git_ahead_behind_output(text),
            _ => {}
        }
    }
    answers
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::{discovery, test_support::temp_test_dir};
    use super::*;

    #[test]
    fn git_says_what_its_files_say() {
        let root = temp_test_dir("asked").canonicalize().unwrap();
        let main = root.join("it's a \"repo\"");
        let git = |folder: &Path, args: &[&str]| {
            let done = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-C"])
                .arg(folder)
                .args(args)
                .output()
                .unwrap();
            assert!(done.status.success(), "{args:?}: {done:?}");
        };
        std::fs::create_dir_all(main.join("deep/er")).unwrap();
        git(&main, &["init", "--quiet", "--initial-branch=main"]);
        git(&main, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
        git(&main, &["branch", "base"]);
        git(&main, &["commit", "--quiet", "--allow-empty", "-m", "two"]);
        git(&main, &["branch", "--quiet", "--set-upstream-to=base"]);
        git(&main, &["worktree", "add", "--quiet", "../side"]);
        git(&root, &["clone", "--quiet", "--bare", "side", "bare.git"]);
        git(&main, &["worktree", "add", "--quiet", "--detach", "../loose"]);

        let folders = ["it's a \"repo\"", "it's a \"repo\"/deep/er", "side", "loose", "bare.git"];
        let mut folders: Vec<PathBuf> = folders.map(|name| root.join(name)).into();
        folders.extend([root.join("nothing"), "/".into()]);
        let told = ask_at(&Place::here(), &folders, Duration::from_secs(60)).unwrap();
        let names: Vec<_> = told.iter().map(|(folder, _)| folder.clone()).collect();
        assert_eq!(names, folders);
        for (folder, answer) in told {
            let answer = answer.unwrap();
            let read = discovery::git_worktree_info(&folder).map(|mut info| {
                info.repo_root = info.repo_root.canonicalize().unwrap();
                info
            });
            assert_eq!(answer.info, read, "{folder:?}");
            assert_eq!(answer.branch, discovery::git_branch(&folder), "{folder:?}");
            let ahead = folder.starts_with(&main).then_some((1, 0));
            assert_eq!(answer.ahead_behind, ahead, "{folder:?}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_path_of_windows_is_written_as_windows_does() {
        let said = b"folder\nfolder\ntop C:/work/a b\nown C:/work/a b/.git\ncommon C:/work/a b/.git\n\
                     branch topic\ncounts 2\t3\n";
        let answers = read(said, true);
        assert_eq!(answers[0], Answer::default());
        let info = answers[1].info.as_ref().unwrap();
        assert_eq!(info.repo_root, Path::new(r"C:\work\a b"));
        assert_eq!(info.git_dir, Path::new(r"C:\work\a b\.git"));
        assert!(!info.is_linked_worktree && !info.is_bare);
        assert_eq!(answers[1].branch.as_deref(), Some("topic"));
        assert_eq!(answers[1].ahead_behind, Some((2, 3)));
    }
}
