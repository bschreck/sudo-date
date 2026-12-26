// Implements 6:1:1c, 9:2:1a, 9:2:1b
use crate::{SIM_TICK_HZ, SimError, WorldInstance};
use dma_domain::{AgentId, Username};
use dma_proto::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum ReplayError {
    #[error("invalid replay encoding")]
    Encoding,
    #[error("unsupported replay version, tick rate, or inconsistent manifest")]
    Version,
    #[error("replay commands are unordered or identify a nonparticipant")]
    InvalidEvent,
    #[error(transparent)]
    Simulation(#[from] SimError),
}
// JSON values in extensible manifests cannot deserialize through postcard's
// deserialize_any. Store only those extensible records as JSON byte payloads.
#[derive(Serialize, Deserialize)]
struct BinaryReplay {
    version: u16,
    archive_json: Vec<u8>,
    usernames: [Username; 2],
    final_tick: u64,
    clocks: Vec<(u64, u64)>,
    media: Vec<ReplayMediaCue>,
}
/// Public speech metadata and audio offsets; contains no private agent telemetry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplayMediaCue {
    pub tick: u64,
    pub utterance_seq: u64,
    pub audio_stem_uri: Option<String>,
    pub audio_offset_ms: u64,
    pub duration_ms: u32,
}
#[derive(Clone)]
pub struct ReplayRecorder {
    archive: ReplayArchive,
    usernames: [Username; 2],
    final_tick: u64,
    clocks: Vec<(u64, u64)>,
    media: Vec<ReplayMediaCue>,
}
impl ReplayRecorder {
    /// Restore an appendable recorder after validating the complete checkpoint.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ReplayError> {
        let player = ReplayPlayer::from_bytes(bytes)?;
        Ok(Self {
            archive: player.archive,
            usernames: player.usernames,
            final_tick: player.final_tick,
            clocks: player.clocks,
            media: player.media,
        })
    }
    pub fn new(header: ReplayHeader, manifest: SettingManifest, usernames: [Username; 2]) -> Self {
        Self {
            archive: ReplayArchive {
                header,
                manifest,
                events: vec![],
            },
            usernames,
            final_tick: 0,
            clocks: vec![],
            media: vec![],
        }
    }
    /// Call only after apply_intent succeeds; tick is the world tick BEFORE stepping.
    pub fn record_intent(
        &mut self,
        tick: u64,
        actor: AgentId,
        mut command: AgentIntentCommand,
    ) -> Result<(), ReplayError> {
        if self.archive.events.last().is_some_and(|e| e.tick > tick)
            || (actor != self.archive.header.agent_a && actor != self.archive.header.agent_b)
        {
            return Err(ReplayError::InvalidEvent);
        }
        command.inner_monologue = None;
        self.archive.events.push(ReplayEvent {
            tick,
            actor,
            command,
        });
        self.final_tick = self.final_tick.max(tick + 1);
        Ok(())
    }
    pub fn record_tick(&mut self, snapshot: &WorldSnapshotDelta) {
        self.final_tick = self.final_tick.max(snapshot.tick);
        if snapshot.remaining_ms > 0 {
            let scheduled = snapshot
                .total_elapsed_ms
                .saturating_add(snapshot.remaining_ms);
            if self.clocks.last().map(|p| p.1).unwrap_or(300_000) != scheduled {
                self.clocks.push((snapshot.tick, scheduled));
            }
        }
    }
    pub fn record_media(&mut self, cue: ReplayMediaCue) {
        self.media.push(cue);
    }
    pub fn media(&self) -> &[ReplayMediaCue] {
        &self.media
    }
    pub fn archive(&self) -> &ReplayArchive {
        &self.archive
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>, ReplayError> {
        let archive_json = serde_json::to_vec(&self.archive).map_err(|_| ReplayError::Encoding)?;
        postcard::to_allocvec(&BinaryReplay {
            version: 1,
            archive_json,
            usernames: self.usernames.clone(),
            final_tick: self.final_tick,
            clocks: self.clocks.clone(),
            media: self.media.clone(),
        })
        .map_err(|_| ReplayError::Encoding)
    }
}
pub struct ReplayPlayer {
    archive: ReplayArchive,
    usernames: [Username; 2],
    world: WorldInstance,
    next: usize,
    final_tick: u64,
    clocks: Vec<(u64, u64)>,
    media: Vec<ReplayMediaCue>,
}
impl ReplayPlayer {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ReplayError> {
        let (bin, remainder) =
            postcard::take_from_bytes::<BinaryReplay>(bytes).map_err(|_| ReplayError::Encoding)?;
        if !remainder.is_empty() || bin.version != 1 {
            return Err(ReplayError::Version);
        }
        let archive: ReplayArchive =
            serde_json::from_slice(&bin.archive_json).map_err(|_| ReplayError::Encoding)?;
        if archive.header.version != 1
            || archive.header.tick_hz != SIM_TICK_HZ
            || archive.header.setting_slug != archive.manifest.slug
        {
            return Err(ReplayError::Version);
        }
        if archive.events.windows(2).any(|e| e[0].tick > e[1].tick)
            || archive.events.iter().any(|e| {
                e.tick >= bin.final_tick
                    || (e.actor != archive.header.agent_a && e.actor != archive.header.agent_b)
            })
        {
            return Err(ReplayError::InvalidEvent);
        }
        let world = Self::make_world(&archive, &bin.usernames);
        Ok(Self {
            archive,
            usernames: bin.usernames,
            world,
            next: 0,
            final_tick: bin.final_tick,
            clocks: bin.clocks,
            media: bin.media,
        })
    }
    fn make_world(a: &ReplayArchive, names: &[Username; 2]) -> WorldInstance {
        WorldInstance::new(
            a.header.date_id,
            a.header.agent_a,
            names[0].clone(),
            a.header.agent_b,
            names[1].clone(),
            a.manifest.clone(),
        )
    }
    pub fn world(&self) -> &WorldInstance {
        &self.world
    }
    pub fn record_media(&mut self, cue: ReplayMediaCue) {
        self.media.push(cue);
    }
    pub fn media(&self) -> &[ReplayMediaCue] {
        &self.media
    }
    pub fn archive(&self) -> &ReplayArchive {
        &self.archive
    }
    pub fn final_tick(&self) -> u64 {
        self.final_tick
    }
    pub fn step_tick(&mut self) -> Result<Option<WorldSnapshotDelta>, ReplayError> {
        if self.world.tick() >= self.final_tick {
            return Ok(None);
        }
        while let Some(event) = self.archive.events.get(self.next) {
            if event.tick != self.world.tick() {
                break;
            }
            self.world
                .apply_intent(event.actor, event.command.clone())?;
            self.next += 1;
        }
        if let Some((_, scheduled)) = self
            .clocks
            .iter()
            .rev()
            .find(|p| p.0 <= self.world.tick() + 1)
        {
            self.world.set_scheduled_duration_ms(*scheduled);
        }
        Ok(Some(self.world.step_tick()))
    }
    /// Deterministic seek reconstructs from the initial state, including cooldowns.
    pub fn seek(&mut self, tick: u64) -> Result<WorldSnapshotDelta, ReplayError> {
        self.world = Self::make_world(&self.archive, &self.usernames);
        self.next = 0;
        while self.world.tick() < tick.min(self.final_tick) {
            self.step_tick()?;
        }
        Ok(self.world.snapshot())
    }
}
