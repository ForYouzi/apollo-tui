//! Plays the scenes and stores or compares what they show.

use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::allowed;
use crate::frame;
use crate::scenes::{self, Play};

/// Scenes wait for programs most of the time, so several run side by side.
const AT_ONCE: usize = 12;

/// Beside the folder of v0.5.8: what that version does not have.
const NEW: &str = "v1.0.0";

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode @ ("record" | "check"), apollo, folder, only @ ..] =
        &args.iter().map(String::as_str).collect::<Vec<_>>()[..]
    else {
        eprintln!("usage: apollo-frames record|check <apollo> <folder> [scene…]");
        return ExitCode::from(2);
    };
    let apollo = match fs::canonicalize(apollo) {
        Ok(apollo) => apollo,
        Err(error) => {
            eprintln!("{apollo}: {error}");
            return ExitCode::from(2);
        }
    };
    // The new ones are stored beside those of v0.5.8.
    let (folder, new) = (Path::new(folder), Path::new(folder).with_file_name(NEW));
    let scenes: Vec<_> = scenes::SCENES
        .iter()
        .map(|scene| (scene, folder))
        .chain(scenes::NEW.iter().map(|scene| (scene, new.as_path())))
        .filter(|((name, _), _)| only.is_empty() || only.contains(name))
        .collect();
    if scenes.is_empty() || scenes.len() < only.len() {
        eprintln!("no such scene");
        return ExitCode::from(2);
    }
    let (next, wrong) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE {
            scope.spawn(|| {
                while let Some(((name, scene), folder)) =
                    scenes.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let (report, bad) = play(name, *scene, &apollo, folder, mode);
                    wrong.fetch_add(bad, Ordering::Relaxed);
                    print!("{report}");
                }
            });
        }
    });
    match wrong.into_inner() {
        0 => ExitCode::SUCCESS,
        wrong => {
            println!("{wrong} wrong");
            ExitCode::FAILURE
        }
    }
}

/// Some messages stay for two seconds only, and a busy computer needs longer for the next step.
/// So a scene that is not as stored is played again. The report says so.
const TRIES: usize = 3;

/// Plays one scene, and gives what to print and how much is wrong.
fn play(name: &str, scene: Play, apollo: &Path, folder: &Path, mode: &str) -> (String, usize) {
    let mut played = play_once(name, scene, apollo, folder, mode);
    for again in 2..=TRIES {
        if mode != "check" || played.1 == 0 {
            break;
        }
        let (report, wrong) = play_once(name, scene, apollo, folder, mode);
        if wrong == 0 {
            played = (format!("{report}{name}: equal in try {again}\n"), 0);
        }
    }
    played
}

fn play_once(name: &str, scene: Play, apollo: &Path, folder: &Path, mode: &str) -> (String, usize) {
    let frames = match scene(apollo) {
        Ok(stage) => stage.finish(),
        Err(error) => return (format!("{name}: {error}\n"), 1),
    };
    let (mut report, mut notes) = (Vec::new(), Vec::new());
    if mode == "record" {
        let folder = folder.join(name);
        if let Err(error) = record(&folder, &frames) {
            report.push(format!("{}: {error}", folder.display()));
        }
    } else {
        (report, notes) = check(folder, name, &frames);
    }
    let wrong = report.len();
    report.append(&mut notes);
    report.push(format!("{name}: {} frames", frames.len()));
    (report.join("\n") + "\n", wrong)
}

fn file(index: usize, name: &str) -> String {
    format!("{index:02}-{name}.txt")
}

fn record(folder: &Path, frames: &[(String, String)]) -> std::io::Result<()> {
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    fs::create_dir_all(folder)?;
    frames
        .iter()
        .enumerate()
        .try_for_each(|(index, (name, content))| fs::write(folder.join(file(index, name)), content))
}

/// One entry for each file that is not as stored, and one for each allowed difference.
fn check(folder: &Path, scene: &str, frames: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let (mut wrong, mut notes) = (Vec::new(), Vec::new());
    let stored = fs::read_dir(folder.join(scene)).map_or(0, Iterator::count);
    if stored != frames.len() {
        wrong.push(format!(
            "{}: {stored} frames stored, {} seen",
            folder.join(scene).display(),
            frames.len()
        ));
    }
    for (index, (name, got)) in frames.iter().enumerate() {
        let frame = format!("{scene}/{}", file(index, name));
        let mut path = folder.join(&frame);
        if let Some(why) = allowed::grown(&frame) {
            path = folder.with_file_name(NEW).join(&frame);
            notes.push(format!("{frame}: as in {NEW}: {why}"));
        }
        let want = fs::read_to_string(&path).unwrap_or_default();
        let (want, mut allowed) = allowed::apply(&frame, &want, got);
        notes.append(&mut allowed);
        if want != *got {
            wrong.push(format!(
                "{} differs:\n  {}",
                path.display(),
                frame::differences(&want, got, 40).join("\n  ")
            ));
        }
    }
    (wrong, notes)
}
