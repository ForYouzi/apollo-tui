use std::collections::BTreeMap;

use super::{Files, Machine, Plan, Step};
use crate::agent::Os;

impl Machine {
    /// A path below a folder there. The parts of `rest` have `/` between them.
    pub(super) fn join(&self, folder: &str, rest: &str) -> String {
        let (separator, ends) = match self.os {
            Os::Windows => ("\\", folder.ends_with(['/', '\\'])),
            _ => ("/", folder.ends_with('/')),
        };
        let rest = rest.replace('/', separator);
        if ends {
            format!("{folder}{rest}")
        } else {
            format!("{folder}{separator}{rest}")
        }
    }
}

/// The files of a machine as they will be when the plan is done.
pub(super) struct Draft<'a> {
    pub machine: &'a Machine,
    files: &'a dyn Files,
    changed: BTreeMap<String, Option<Vec<u8>>>,
    plan: Plan,
}

impl<'a> Draft<'a> {
    pub fn new(machine: &'a Machine, files: &'a dyn Files) -> Self {
        Self {
            machine,
            files,
            changed: BTreeMap::new(),
            plan: Plan::default(),
        }
    }

    pub fn is_folder(&self, path: &str) -> Result<bool, String> {
        self.files.is_folder(path)
    }

    pub fn exists(&self, path: &str) -> Result<bool, String> {
        Ok(self.bytes(path)?.is_some())
    }

    fn bytes(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        match self.changed.get(path) {
            Some(bytes) => Ok(bytes.clone()),
            None => self.files.read(path),
        }
    }

    pub fn text(&self, path: &str) -> Result<Option<String>, String> {
        self.bytes(path)?
            .map(String::from_utf8)
            .transpose()
            .map_err(|_| format!("{path} is not UTF-8"))
    }

    /// Writes a file that is ours.
    pub fn put(&mut self, path: &str, text: &str, program: bool) {
        self.changed.insert(path.to_owned(), Some(text.into()));
        self.plan.steps.push(Step::Put {
            path: path.to_owned(),
            bytes: text.into(),
            program,
        });
    }

    /// Changes a file of the person, unless it has this text already.
    pub fn change(&mut self, path: &str, after: String) -> Result<bool, String> {
        let before = self.bytes(path)?;
        if before.as_deref() == Some(after.as_bytes()) {
            return Ok(false);
        }
        self.changed
            .insert(path.to_owned(), Some(after.clone().into()));
        self.plan.steps.push(Step::Change {
            path: path.to_owned(),
            before,
            after: after.into(),
        });
        Ok(true)
    }

    /// Whether there was one.
    pub fn remove(&mut self, path: &str) -> Result<bool, String> {
        let there = self.exists(path)?;
        if there {
            self.changed.insert(path.to_owned(), None);
            self.plan.steps.push(Step::Remove {
                path: path.to_owned(),
            });
        }
        Ok(there)
    }

    pub fn remove_folder(&mut self, path: &str) {
        self.plan.steps.push(Step::RemoveFolder {
            path: path.to_owned(),
        });
    }

    pub fn say(&mut self, line: String) {
        self.plan.say.push(line);
    }

    pub fn trouble(&mut self, why: String) {
        self.plan.trouble.push(why);
    }

    pub fn done(self) -> Plan {
        self.plan
    }
}
