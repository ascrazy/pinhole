//! Answers of the mapper's own AI, from when they arrive until the server has their results. Each one
//! counted against the mapper's plan, so none is asked for twice, also if the app is stopped in between.
//!
//! `<folder>/<task ID>.json`. Each mapper has a folder of their own.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{cache, session};

/// By then, nobody needs them any more, for example because another phone was faster.
const OLD: Duration = Duration::from_secs(14 * 24 * 60 * 60);

#[derive(Clone)]
pub struct Answers(PathBuf);

#[derive(Serialize, Deserialize)]
struct Saved {
    /// What exactly was asked. An update of the app or new places on the map change the question.
    question: String,
    answer: String,
}

impl Answers {
    pub fn new(files: &Path, osm_id: i64) -> Self {
        Self(files.join(session::folder(osm_id)).join("answers"))
    }

    /// None if the ID is not one of our server's, so that it cannot lead to another folder.
    fn file(&self, task: &str) -> Option<PathBuf> {
        let id = Uuid::parse_str(task).ok()?;
        Some(self.0.join(format!("{id}.json")))
    }

    pub fn save(&self, task: &str, question: &str, answer: &str) {
        if let Some(file) = self.file(task) {
            let (question, answer) = (question.to_owned(), answer.to_owned());
            cache::write_json(&file, &Saved { question, answer });
        }
    }

    pub fn is_there(&self, task: &str) -> bool {
        self.file(task).is_some_and(|file| file.exists())
    }

    /// The answer to exactly this question. One to another question is of no use, and is deleted.
    pub fn get(&self, task: &str, question: &str) -> Option<String> {
        let bytes = fs::read(self.file(task)?).ok()?;
        let saved = serde_json::from_slice::<Saved>(&bytes).ok();
        let answer = saved.filter(|saved| saved.question == question);
        if answer.is_none() {
            self.forget(task);
        }
        answer.map(|saved| saved.answer)
    }

    pub fn forget(&self, task: &str) {
        if let Some(file) = self.file(task) {
            #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
            let _ = fs::remove_file(file);
        }
    }

    /// Removes what nobody has asked for in a long time.
    pub fn tidy(&self) {
        for file in fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let age = file.metadata().and_then(|about| about.modified());
            if age.is_ok_and(|saved| saved.elapsed().is_ok_and(|age| age > OLD)) {
                #[expect(clippy::let_underscore_must_use, reason = "it only takes up space")]
                let _ = fs::remove_file(file.path());
            }
        }
    }

    /// Deletes everything, together with the account.
    pub fn delete(&self) {
        #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_only_for_its_question_and_its_mapper() {
        let folder = tempfile::tempdir().unwrap();
        let (mine, hers) = (
            Answers::new(folder.path(), 1),
            Answers::new(folder.path(), 2),
        );
        let task = Uuid::new_v4().to_string();
        mine.save(&task, "q", "a");
        assert_eq!(hers.get(&task, "q"), None);
        assert_eq!(mine.get(&task, "q").as_deref(), Some("a"));
        assert_eq!(mine.get(&task, "another"), None);
        assert!(!mine.is_there(&task));
        mine.save("../../evil", "q", "a");
        assert!(!mine.is_there("../../evil"));
        mine.save(&task, "q", "a");
        mine.tidy();
        assert!(mine.is_there(&task));
        mine.delete();
        assert!(!mine.is_there(&task));
    }
}
