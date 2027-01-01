//! Lets another PC follow the runs of this one, if it joined a Fleet.

use std::collections::BTreeMap;
use std::path::PathBuf;

use argus_engine::{Begun, Ended, Finding, Follower, Status};
use argus_fleet::{Feed, NewRun, Note};

/// Passes on what the engine says.
pub(crate) struct Followed {
    /// The folder of the Fleet.
    root: Option<PathBuf>,
    feed: Option<Feed>,
}

impl Followed {
    pub(crate) fn new() -> Self {
        Self {
            root: crate::fleet::root(),
            feed: None,
        }
    }
}

impl Follower for Followed {
    fn begins(&mut self, run: &Begun<'_>) {
        let new = NewRun {
            run: run.run,
            folder: run.folder,
            kind: run.kind,
            name: run.name,
            target: run.target,
            steps: &run.steps,
        };
        self.feed = self
            .root
            .as_deref()
            .and_then(|root| Feed::begin(root, &new));
    }

    fn wants_picture(&mut self) -> bool {
        self.feed.as_ref().is_some_and(Feed::wants_picture)
    }

    fn sees(&mut self, picture: &[u8], observation: &str) {
        if let Some(feed) = &mut self.feed {
            feed.picture(picture, observation);
        }
    }

    fn finds(&mut self, name: &str, finding: &Finding) {
        let Some(feed) = &mut self.feed else {
            return;
        };
        let parts = [
            ("Expected: ", &finding.expected),
            ("Got: ", &finding.actual),
            ("", &finding.detail),
        ];
        let parts = parts.iter().filter(|(_, text)| !text.is_empty());
        let parts: Vec<String> = parts.map(|(name, text)| format!("{name}{text}")).collect();
        feed.finding(name, &finding.title, &parts.join(" · "));
    }

    fn ends(&mut self, run: &Ended<'_>) {
        let Some(feed) = self.feed.take() else {
            return;
        };
        let wrong = run.steps.iter().filter(|step| step.status != Status::Pass);
        let text = |text: &Option<String>| text.clone().unwrap_or_default();
        let notes: BTreeMap<usize, Note> = wrong
            .map(|step| {
                let note = Note {
                    expected: text(&step.expected),
                    actual: text(&step.actual),
                    note: text(&step.note),
                };
                (step.index, note)
            })
            .collect();
        feed.end(run.status, run.error.unwrap_or_default(), notes);
    }
}
