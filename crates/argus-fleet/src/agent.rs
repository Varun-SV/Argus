//! Reports the tests of this PC to the Argus that it joined.
//!
//! It only ever calls the other PC, and nothing that comes back starts, stops or changes
//! something here. A lost connection doesn't touch a test: the evidence stays on this PC, and
//! the other one gets what is missing later.

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use argus_ates::RunId;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::error::{FleetError, Trouble};
use crate::feed::{self, Told};
use crate::files::Lease;
use crate::identity::random;
use crate::local::{End, LocalRun, LocalRuns};
use crate::member::{Link, Membership};
use crate::messages::{Capacity, ClockAnswer, ClockProbe, Heartbeat, SyncStatus, new_id};
use crate::pc;
use crate::runs::{Announcement, MOST_EVENTS, Profile};
use crate::store::now;

const LOOK: Duration = Duration::from_secs(1);
const HEARTBEAT: Duration = Duration::from_secs(10);
const CLOCK: Duration = Duration::from_secs(60);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// Text of events in one message.
const BATCH: usize = 1024 * 1024;
/// So often a run is tried that the other PC doesn't take.
const TRIES: u32 = 5;

/// Reporting in the background.
#[derive(Debug)]
pub struct Agent {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Agent {
    /// Report until it is stopped, or until this PC doesn't belong to the Fleet any more.
    /// `None` if another program reports already. Call it inside a tokio runtime.
    ///
    /// # Errors
    /// The files of the membership can't be used.
    pub async fn start(root: PathBuf) -> Result<Option<Self>, FleetError> {
        let Some(member) = Membership::load(&root).filter(Membership::is_active) else {
            return Err(FleetError::here(
                "This PC doesn't report to another Argus yet. Join one first.",
            ));
        };
        let waiting = member.clone();
        let lease = tokio::task::spawn_blocking(move || waiting.lease());
        let lease = lease
            .await
            .map_err(|_| FleetError::here("reporting can't begin"))??;
        let Some(lease) = lease else {
            return Ok(None);
        };
        let reporter = Reporter::new(root, member)?;
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(reporter.work(stopped, lease));
        Ok(Some(Self { stop, task }))
    }

    /// Whether it has ended by itself, because this PC was removed or has left.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.task.is_finished()
    }

    /// Wait until it ends by itself.
    pub async fn ended(&mut self) {
        let _ = (&mut self.task).await;
    }

    /// Stop it, and wait until it has ended.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        // A message that is on the way may come again the next time.
        let _ = tokio::time::timeout(Duration::from_secs(5), self.task).await;
    }
}

/// Why reporting ends.
enum Over {
    Removed,
    Left,
}

struct Reporter {
    root: PathBuf,
    member: Membership,
    link: Link,
    is_open: bool,
    runs: LocalRuns,
    sequence: u64,
    next_heartbeat: Instant,
    next_clock: Instant,
    profile: Option<Profile>,
    system: String,
    capacity: Found,
    /// The look at this PC that hasn't ended yet.
    looking: Option<oneshot::Receiver<Found>>,
    /// Nobody sets this one.
    began: Instant,
    pause: Duration,
    /// What the status file says.
    told: Option<(String, String)>,
}

/// What a PC has left, and what doesn't work as it should.
type Found = (Capacity, Vec<String>);

#[derive(Deserialize)]
struct Committed {
    committed_sequence: u64,
}

impl Reporter {
    fn new(root: PathBuf, member: Membership) -> Result<Self, FleetError> {
        Ok(Self {
            link: Link::new(&member)?,
            runs: LocalRuns::new(&member.folder),
            root,
            member,
            is_open: false,
            sequence: 0,
            next_heartbeat: Instant::now(),
            next_clock: Instant::now(),
            profile: None,
            system: pc::system(),
            capacity: (pc::UNKNOWN, Vec::new()),
            looking: None,
            began: Instant::now(),
            pause: LOOK,
            told: None,
        })
    }

    async fn work(mut self, mut stop: watch::Receiver<bool>, lease: Lease) {
        let over = loop {
            let round = tokio::select! {
                round = self.round() => round,
                _ = stop.wait_for(|stop| *stop) => break None,
            };
            let pause = match round {
                Ok(pause) => pause,
                Err(over) => break Some(over),
            };
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                _ = stop.wait_for(|stop| *stop) => break None,
            }
        };
        match over {
            None => self.tell("stopped", ""),
            Some(Over::Removed) => {
                self.tell("removed", "This PC was removed from that Argus.");
            }
            Some(Over::Left) => {}
        }
        drop(lease);
    }

    /// Report what is new. Returns how long to wait before the next time.
    async fn round(&mut self) -> Result<Duration, Over> {
        // Another program may have left this Fleet, or joined another one.
        let current = Membership::load(&self.root);
        let current = current.filter(|now| now.record.node_id == self.member.record.node_id);
        let current = current.ok_or(Over::Left)?;
        let reported = if current.record == self.member.record {
            self.report().await
        } else {
            // This PC has joined again with a newer code, because the other one has moved.
            self.move_to(current).await
        };
        let Err(error) = reported else {
            self.pause = LOOK;
            self.tell("connected", "");
            return Ok(LOOK);
        };
        self.is_open = false;
        match (error.trouble, error.code()) {
            (_, "removed") => return Err(Over::Removed),
            (Trouble::Impostor, _) => self.tell("blocked", &error.to_string()),
            (_, "malformed") => self.tell(
                "connecting",
                "The two PCs run different versions of Argus. Update both.",
            ),
            _ => self.tell("connecting", &error.to_string()),
        }
        // Several PCs that lost the same one don't come back all at once.
        let part = random::<1>().map_or(0.5, |[byte]| f64::from(byte) / 255.0);
        let pause = self.pause.mul_f64(0.7 + 0.3 * part);
        self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        Ok(pause)
    }

    /// Go on at the addresses that the membership has now.
    async fn move_to(&mut self, member: Membership) -> Result<(), FleetError> {
        self.link.client = member.client()?;
        self.member = member;
        self.is_open = false;
        self.pause = LOOK;
        self.report().await
    }

    fn tell(&mut self, state: &str, detail: &str) {
        let news = (state.to_owned(), detail.to_owned());
        if self.told.as_ref() != Some(&news) {
            self.member.write_status(state, detail);
            self.told = Some(news);
        }
    }

    async fn report(&mut self) -> Result<(), FleetError> {
        if !self.is_open {
            self.link.open(&self.member).await?;
            self.is_open = true;
            self.next_heartbeat = Instant::now();
            self.next_clock = Instant::now();
            self.profile = None;
            for run in self.runs.runs.values_mut() {
                run.committed = None;
            }
        }
        let no = feed::taken_back(&self.member.folder);
        let profile = self.member.profile(self.system.clone());
        if let Some(no) = no {
            let silent = Profile {
                shares_details: false,
                ..profile.clone()
            };
            let _: Value = self.link.client.post("profile", &silent).await?;
            feed::was_heard(&self.member.folder, &no);
            self.profile = Some(silent);
            // With a new yes, later runs may have said something already. That is gone too.
            for run in self.runs.runs.values_mut() {
                run.sent_details = None;
                run.sent_picture.clear();
            }
        }
        if self.profile.as_ref() != Some(&profile) {
            let _: Value = self.link.client.post("profile", &profile).await?;
            self.profile = Some(profile);
        }
        self.heartbeat().await?;
        if Instant::now() >= self.next_clock {
            self.answer_clock().await?;
            self.next_clock = Instant::now() + CLOCK;
        }
        self.runs.look();
        let ids: Vec<RunId> = self.runs.runs.keys().cloned().collect();
        for id in ids {
            self.follow(&id).await?;
            self.heartbeat().await?;
        }
        Ok(())
    }

    /// Find out what this PC has left. A drive in the network can make that wait for long, and
    /// then the last answer must do.
    async fn look_at_pc(&mut self) {
        let mut look = self.looking.take().unwrap_or_else(|| {
            let folder = self.member.folder.clone();
            let (tell, told) = oneshot::channel();
            // Nobody waits for this thread when the program ends.
            thread::spawn(move || tell.send(pc::capacity(&folder)));
            told
        });
        match tokio::time::timeout(Duration::from_secs(3), &mut look).await {
            Ok(Ok(found)) => self.capacity = found,
            Ok(Err(_)) => {}
            Err(_) => {
                self.capacity.1 = vec!["a disk does not answer".to_owned()];
                self.looking = Some(look);
            }
        }
    }

    /// Say that this PC is there, if it is time.
    async fn heartbeat(&mut self) -> Result<(), FleetError> {
        if Instant::now() < self.next_heartbeat {
            return Ok(());
        }
        self.sequence += 1;
        self.look_at_pc().await;
        let (capacity, degraded_conditions) = self.capacity.clone();
        let heartbeat = Heartbeat {
            heartbeat_id: new_id("HEARTBEAT")?,
            node_id: self.member.record.node_id.clone(),
            boot_id: self.link.boot.clone(),
            sequence: self.sequence,
            control_center_id: self.member.record.control_center_id.clone(),
            agent_version: env!("CARGO_PKG_VERSION").to_owned(),
            host_os: std::env::consts::OS.to_owned(),
            provider: "local".to_owned(),
            capacity,
            images: Vec::new(),
            active_session_ids: Vec::new(),
            degraded_conditions,
            sync_status: SyncStatus::Unknown,
            node_time: now(),
            monotonic_seconds: self.began.elapsed().as_secs_f64(),
            public_key_b64: String::new(),
            proof_signature: String::new(),
            previous_boot_id: self.link.previous_boot.clone(),
        };
        let heartbeat = heartbeat.signed_by(&self.link.key)?;
        let _: Value = self
            .link
            .client
            .post("heartbeat", &heartbeat.on_the_wire())
            .await?;
        self.next_heartbeat = Instant::now() + HEARTBEAT;
        Ok(())
    }

    async fn answer_clock(&mut self) -> Result<(), FleetError> {
        #[derive(Deserialize)]
        struct Probe {
            probe_id: String,
            control_sent_at: f64,
        }
        let probe: Probe = self.link.client.post("clock/probe", &json!({})).await?;
        let received_at = now();
        let record = &self.member.record;
        let probe = ClockProbe {
            probe_id: probe.probe_id,
            node_id: record.node_id.clone(),
            control_center_id: record.control_center_id.clone(),
            control_sent_at: probe.control_sent_at,
        };
        let answer = ClockAnswer {
            probe_id: probe.probe_id,
            node_id: probe.node_id,
            control_center_id: probe.control_center_id,
            boot_id: self.link.boot.clone(),
            node_received_at: received_at,
            node_sent_at: received_at.max(now()),
            node_monotonic_seconds: self.began.elapsed().as_secs_f64(),
            public_key_b64: String::new(),
            proof_signature: String::new(),
        };
        let answer = answer.signed_by(&self.link.key)?;
        let told = self.link.client.post::<Value>("clock/answer", &answer);
        match told.await {
            // Somebody set a clock in the middle of it. The next one takes its place.
            Err(error) if error.code() == "rejected" => Ok(()),
            told => told.map(drop),
        }
    }

    /// Report what is new about a run. What goes wrong with one run doesn't hold up the
    /// others.
    async fn follow(&mut self, id: &RunId) -> Result<(), FleetError> {
        let Some(mut run) = self.runs.runs.remove(id) else {
            return Ok(());
        };
        let result = self.send(&mut run).await;
        let is_done = matches!(result, Ok(true));
        let is_bad = match &result {
            Ok(_) => {
                run.failures = 0;
                false
            }
            // This run's files can't be read now, or the other PC doesn't take it.
            Err(error) => {
                error.trouble == Trouble::Here
                    || ["rejected", "conflict", "too_large", "internal"].contains(&error.code())
            }
        };
        if is_bad {
            run.failures += 1;
            run.committed = None;
        }
        // One that goes on may get better.
        let goes_on = run.told.as_ref().is_some_and(Told::is_alive);
        let gives_up = run.failures >= TRIES && !goes_on;
        if gives_up && !run.is_closed {
            // So that it doesn't seem to go on for good.
            let name = run.told.as_ref().map_or("", |told| &told.name);
            let _ = self.announce(id, name, None, Some(None)).await;
        }
        self.runs.runs.insert(id.clone(), run);
        if is_done || gives_up {
            self.runs.finish(id);
        }
        match result {
            Err(error) if !is_bad => Err(error),
            _ => Ok(()),
        }
    }

    /// Returns whether everything about the run was said.
    async fn send(&mut self, run: &mut LocalRun) -> Result<bool, FleetError> {
        let unreadable = |error| FleetError::here(format!("{error}"));
        // This comes before its files are read.
        let is_alive = run.told.as_ref().is_some_and(Told::is_alive);
        let told = run.told.as_ref().filter(|_| self.member.shares_details());
        let details = told.and_then(Told::details);
        if run.committed.is_none() || details != run.sent_details {
            let name = run.told.as_ref().map_or("", |told| &told.name);
            let committed = self.announce(&run.id, name, details.clone(), None).await?;
            run.sent_details.clone_from(&details);
            if run.committed.is_none() {
                run.go_on_after(committed).map_err(unreadable)?;
            }
        }
        loop {
            run.read().map_err(unreadable)?;
            let mut body = b"{\"events\":[".to_vec();
            let mut count = 0;
            for (_, line) in run.pending.iter().take(MOST_EVENTS) {
                if count > 0 {
                    if body.len() + line.len() > BATCH {
                        break;
                    }
                    body.push(b',');
                }
                body.extend_from_slice(line);
                count += 1;
            }
            if count == 0 {
                break;
            }
            body.extend_from_slice(b"]}");
            let call = format!("runs/{}/events", run.id);
            let answer = self.link.client.post_text::<Committed>(&call, body).await;
            let committed = match answer {
                Ok(answer) => answer.committed_sequence,
                // The other PC has fewer than this one thought.
                Err(error) => match (error.code(), error.committed_sequence) {
                    ("gap", Some(committed)) => committed,
                    _ => return Err(error),
                },
            };
            run.go_on_after(committed).map_err(unreadable)?;
            self.heartbeat().await?;
        }
        if let Some(told) = &run.told {
            if is_alive {
                let call = format!("runs/{}/frame", run.id);
                if self.member.shares_details()
                    && let Some((jpeg, taken)) = told.picture(&run.sent_picture)
                {
                    self.link.client.post_picture(&call, &jpeg, &taken).await?;
                    run.sent_picture = taken.sha256;
                }
                return Ok(false);
            }
            let ended = Some(told.outcome());
            self.announce(&run.id, &told.name, details, ended).await?;
            return Ok(true);
        }
        match run.end() {
            Some(End::Certain) => {
                let Some(name) = run.name() else {
                    return Ok(false);
                };
                self.announce(&run.id, &name, None, Some(None)).await?;
                Ok(true)
            }
            Some(End::Likely) if !run.is_closed => {
                self.announce(&run.id, "", None, Some(None)).await?;
                run.is_closed = true;
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    /// Tell the other PC about a run. `ended` says that it is over, and how it ended if
    /// somebody knows. Returns the last event that the other PC has.
    async fn announce(
        &mut self,
        id: &RunId,
        name: &str,
        details: Option<Value>,
        ended: Option<Option<String>>,
    ) -> Result<u64, FleetError> {
        let told = Announcement {
            name: name.to_owned(),
            details,
            ended: ended.is_some(),
            outcome: ended.flatten(),
        };
        let call = format!("runs/{id}");
        let answer: Committed = self.link.client.post(&call, &told).await?;
        Ok(answer.committed_sequence)
    }
}
