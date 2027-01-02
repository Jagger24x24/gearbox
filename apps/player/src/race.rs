use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use gearbox_engine::dyna::kinematic::KinematicConstraint;
use gearbox_engine::race::{RaceWaypoint, WaypointFlags};
use gearbox_engine::{Controls, Savestate, Session};
use gearbox_render::frame::Frame;
use gearbox_render::models::lerp_frame;
use gearbox_render::visual::mat4;
use gearbox_run::Run;
use glam::Mat4;

use crate::best::{self, Best, RESPAWN_ACTION, SAMPLE_TICKS};
use crate::events::{self, Event};

const TICK_SECONDS: f32 = 0.01;
/// How many laps a race has that never ends.
pub const ENDLESS_LAPS: u32 = u32::MAX;
const LONGEST_FRAME_SECONDS: f32 = 0.1;
/// How long the car may stay without a body after a respawn delay.
const BODY_RETURNS_MS: u32 = 100;
/// Drawing needs the last two ticks.
const HISTORY: usize = 2;
/// How long the car rolls on after the finish. The game's 8 seconds are only for races with a scores table.
const OUTRO_MS: i32 = 3000;
/// Half an hour. A longer run has no replay.
const LONGEST_RUN: usize = 30 * 60 * 100 / SAMPLE_TICKS;
// The replay fades to black before it starts over, and back.
const FADE_BEFORE_END_MS: f32 = 250.0;
const FADE_OUT_MS: f32 = 200.0;
const FADE_IN_MS: f32 = 500.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Driving,
    Finished {
        time_ms: u32,
    },
    /// The car left the world, or the engine stopped.
    Lost,
}

/// A live session stepped at 100 Hz, whatever the display's rate.
pub struct Race {
    start: Savestate,
    session: Session,
    frames: Vec<Frame>,
    /// Where the moving obstacles were at the last two ticks.
    obstacles: [Vec<Mat4>; 2],
    /// What happened since the last [`Race::take_events`], with the car as it was then.
    events: Vec<(Event, Frame)>,
    unsimulated: f32,
    pub status: Status,
    /// The fastest run so far.
    best: Option<Arc<Best>>,
    /// The time of the last run that finished.
    last_ms: Option<u32>,
    /// How often the car respawned in the finished run with the fewest respawns, now and before this run.
    fewest_respawns: Option<u32>,
    previous_respawns: Option<u32>,
    /// The best time when this run started.
    previous_ms: Option<u32>,
    /// The run of a replay that was chosen to race against.
    opponent: Option<Arc<Best>>,
    /// What this run is compared with: the opponent, or the fastest run when this one started.
    rival: Option<Arc<Best>>,
    /// Another run that only drives along.
    leader: Option<Arc<Best>>,
    /// The runs that scripts chose to drive along in place of those two, and their time if it isn't ours.
    companions: Option<Vec<Arc<Best>>>,
    companions_ms: Option<f32>,
    /// The run that is watched, if it isn't the recording.
    watched: Option<Arc<Best>>,
    /// What was pressed since the start.
    inputs: Run,
    recording: Recording,
    /// The time in the recording while it plays.
    replay_ms: Option<f32>,
    /// The server's times for lines that we measured ourselves, and ours before them.
    official: Vec<(u32, u32)>,
    /// What a test presses at each tick.
    #[cfg(test)]
    pub autopilot: Option<Vec<Controls>>,
}

/// The game steers in 127 steps to each side, which is also how its replays keep it.
fn whole_steer(steer: f32) -> f32 {
    const STEPS: f32 = 127.0;
    (steer * STEPS).round() / STEPS
}

/// The car and the moving obstacles since the start, to watch the run again.
#[derive(Default)]
struct Recording {
    run: Vec<Frame>,
    obstacles: Vec<Vec<Mat4>>,
    ticks: usize,
}

impl Recording {
    fn new(frame: Frame, obstacles: &[Mat4]) -> Self {
        Self { run: vec![frame], obstacles: vec![obstacles.to_vec()], ticks: 0 }
    }

    fn add(&mut self, frame: Frame, obstacles: &[Mat4]) {
        self.ticks += 1;
        if self.ticks.is_multiple_of(SAMPLE_TICKS) && self.run.len() < LONGEST_RUN {
            self.run.push(frame);
            self.obstacles.push(obstacles.to_vec());
        }
    }

    fn obstacles(&self, race_ms: f32) -> Vec<Mat4> {
        let last = self.obstacles.len() - 1;
        let sample = (race_ms - self.run[0].race_ms as f32) / (SAMPLE_TICKS as f32 * 10.0);
        let before = (sample.max(0.0) as usize).min(last);
        let after = (before + 1).min(last);
        lerp_poses(&self.obstacles[before], &self.obstacles[after], sample.fract())
    }
}

impl Race {
    /// Race against an opponent, or else against the best run.
    pub fn new(mut session: Session, best: Option<Best>, opponent: Option<Best>) -> Self {
        session.track_respawns();
        let [best, opponent] = [best, opponent].map(|best| best.map(Arc::new));
        let frames = vec![Frame::read(&session, Controls::default())];
        let poses = obstacle_poses(&session);
        Self {
            start: session.save(),
            inputs: Run::blank(session.race_ms()),
            recording: Recording::new(frames[0], &poses),
            session,
            frames,
            obstacles: [poses.clone(), poses],
            events: Vec::new(),
            unsimulated: 0.0,
            status: Status::Driving,
            last_ms: None,
            fewest_respawns: None,
            previous_respawns: None,
            #[cfg(test)]
            autopilot: None,
            previous_ms: best.as_ref().map(|best| best.time_ms),
            rival: opponent.clone().or_else(|| best.clone()),
            opponent,
            leader: None,
            companions: None,
            companions_ms: None,
            watched: None,
            best,
            replay_ms: None,
            official: Vec::new(),
        }
    }

    /// The same track for another driver, without any run so far.
    pub fn another(&self) -> Self {
        Self::new(self.start_session(), None, None)
    }

    /// The car at the start, to drive another run from there.
    pub fn start_session(&self) -> Session {
        let mut session = self.session.clone();
        session.restore(&self.start);
        session
    }

    /// Race over one lap against other players' runs, and forget the best run.
    pub fn share(&mut self, [opponent, leader]: [Option<Arc<Best>>; 2]) {
        self.set_laps(1);
        (self.best, self.opponent, self.leader) = (None, opponent, leader);
        self.restart();
    }

    /// Race over so many laps from the next start on.
    pub fn set_laps(&mut self, laps: u32) {
        self.session.restore(&self.start);
        self.session.race.rules.laps = laps;
        self.start = self.session.save();
    }

    pub fn restart(&mut self) {
        self.session.restore(&self.start);
        self.frames = vec![Frame::read(&self.session, Controls::default())];
        let poses = obstacle_poses(&self.session);
        self.inputs = Run::blank(self.session.race_ms());
        self.recording = Recording::new(self.frames[0], &poses);
        self.previous_ms = self.best_ms();
        self.previous_respawns = self.fewest_respawns;
        self.rival = self.opponent.clone().or_else(|| self.best.clone());
        self.stop_watching();
        self.official.clear();
        self.obstacles = [poses.clone(), poses];
        self.events.clear();
        self.unsimulated = 0.0;
        self.status = Status::Driving;
    }

    /// Compare this run with none.
    pub fn race_alone(&mut self) {
        self.rival = None;
    }

    /// Go back to the last checkpoint. A second press during the delay makes it a standing start.
    pub fn respawn(&mut self) {
        let finished = matches!(self.status, Status::Finished { .. });
        if finished || self.session.race_ms() <= 0 || !self.session.respawn(false) {
            return;
        }
        self.status = Status::Driving;
        // The next tick is the one that respawns.
        let next = self.inputs.controls.len();
        self.inputs.actions.resize(next + 1, 0);
        self.inputs.actions[next] |= RESPAWN_ACTION;
    }

    pub fn advance(&mut self, seconds: f32, controls: Controls) {
        self.unsimulated += seconds.clamp(0.0, LONGEST_FRAME_SECONDS);
        while self.unsimulated >= TICK_SECONDS {
            self.unsimulated -= TICK_SECONDS;
            self.tick(controls);
        }
        if self.frames.len() > 4 * HISTORY {
            self.frames.drain(..self.frames.len() - HISTORY);
        }
    }

    /// Drive up to a time of the race that a server's clock gives, and show each tick to `seen`.
    pub fn pursue(&mut self, until_ms: f64, controls: Controls, mut seen: impl FnMut(&Session)) {
        const MOST_TICKS: usize = 100;
        for _ in 0..MOST_TICKS {
            if self.status == Status::Lost || f64::from(self.session.race_ms()) + 10.0 > until_ms {
                break;
            }
            self.tick(controls);
            seen(&self.session);
        }
        let ahead = (until_ms - f64::from(self.session.race_ms())) as f32 / 1000.0;
        self.unsimulated = ahead.clamp(0.0, TICK_SECONDS);
        if self.frames.len() > 4 * HISTORY {
            self.frames.drain(..self.frames.len() - HISTORY);
        }
    }

    /// For a server that puts the car elsewhere.
    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    /// Take over a time from the server for the line that we passed at nearly the same time.
    pub fn set_official(&mut self, told_ms: u32, nearly_ms: u32) {
        let Some(race) = self.session.race() else { return };
        let is_near = |own: &&u32| own.abs_diff(told_ms) <= nearly_ms;
        let Some(&own) = race.checkpoints.iter().filter(is_near).min_by_key(|own| own.abs_diff(told_ms))
        else {
            return;
        };
        if own == told_ms || self.official.iter().any(|(known, _)| *known == own) {
            return;
        }
        self.official.push((own, told_ms));
        if let Status::Finished { time_ms } = &mut self.status
            && *time_ms == own
        {
            *time_ms = told_ms;
            self.last_ms = Some(told_ms);
            if let Some(best) = self.best.as_mut().filter(|best| best.time_ms == own) {
                Arc::make_mut(best).time_ms = told_ms;
            }
        }
    }

    /// How many lines there are to pass until the race is over, with the finish.
    #[cfg_attr(target_arch = "wasm32", expect(dead_code))]
    pub fn lines_to_finish(&self) -> usize {
        let rules = &self.session.race.rules;
        let laps = if rules.lap_race { rules.laps.max(1) } else { 1 };
        ((rules.checkpoints_per_lap + 1) * laps) as usize
    }

    fn tick(&mut self, controls: Controls) {
        #[cfg(test)]
        let controls = self
            .autopilot
            .as_ref()
            .map_or(controls, |pilot| pilot.get(self.inputs.controls.len()).copied().unwrap_or_default());
        let controls = match self.status {
            Status::Driving => Controls { steer: whole_steer(controls.steer), ..controls },
            Status::Finished { .. } => Controls::default(),
            Status::Lost => return,
        };
        self.inputs.controls.push(controls);
        self.inputs.actions.resize(self.inputs.controls.len(), 0);
        let session = &mut self.session;
        let stepped = catch_unwind(AssertUnwindSafe(|| {
            session.step(controls);
            read_car(session, controls)
        }));
        let Ok(Some(mut frame)) = stepped else {
            self.status = Status::Lost;
            return;
        };
        if let (Status::Driving, Some(time_ms)) = (self.status, frame.finish) {
            self.status = Status::Finished { time_ms };
            self.last_ms = Some(time_ms);
            let respawns = self.respawn_count();
            self.fewest_respawns = Some(self.fewest_respawns.map_or(respawns, |fewest| fewest.min(respawns)));
            self.keep_if_best(time_ms);
        }
        if let Some(last) = self.frames.last() {
            frame.follow(last);
            self.events.extend(events::between(last, &frame).into_iter().map(|event| (event, frame)));
        }
        self.frames.push(frame);
        self.obstacles.swap(0, 1);
        self.obstacles[1] = obstacle_poses(&self.session);
        self.recording.add(frame, &self.obstacles[1]);
    }

    fn keep_if_best(&mut self, time_ms: u32) {
        if self.best_ms().is_some_and(|best| best <= time_ms) {
            return;
        }
        self.best = Some(Arc::new(self.finished_run(time_ms)));
    }

    /// This run, to race against.
    pub fn finished_run(&self, time_ms: u32) -> Best {
        let run =
            if self.recording.run.len() < LONGEST_RUN { self.recording.run.clone() } else { Vec::new() };
        Best { time_ms, checkpoints_ms: self.checkpoint_times(), run, skin: None, hue: None, label: None }
    }

    pub fn race_ms(&self) -> i32 {
        self.session.race_ms()
    }

    pub fn last_ms(&self) -> Option<u32> {
        self.last_ms
    }

    pub fn fewest_respawns(&self) -> Option<u32> {
        self.fewest_respawns
    }

    /// How many more respawns this run needed than the best one before it.
    pub fn respawn_gap(&self) -> Option<i64> {
        Some(i64::from(self.respawn_count()) - i64::from(self.previous_respawns?))
    }

    /// The fastest run so far.
    pub fn best(&self) -> Option<&Arc<Best>> {
        self.best.as_ref()
    }

    /// The run of a replay that was chosen to race against.
    pub fn opponent(&self) -> Option<&Arc<Best>> {
        self.opponent.as_ref()
    }

    pub fn best_ms(&self) -> Option<u32> {
        self.best.as_ref().map(|best| best.time_ms)
    }

    /// Act as if this had been the best run.
    #[cfg(test)]
    pub fn pretend(&mut self, best: Best) {
        self.best = Some(Arc::new(best));
        self.rival = self.best.clone();
    }

    /// Act as if a run with this many respawns had finished.
    #[cfg(test)]
    pub fn pretend_respawns(&mut self, respawns: u32) {
        self.fewest_respawns = Some(respawns);
        self.previous_respawns = Some(respawns);
    }

    /// The run this one is compared with.
    pub fn rival(&self) -> Option<&Best> {
        self.rival.as_deref()
    }

    /// Whether it is compared with another run than the best one.
    pub fn has_opponent(&self) -> bool {
        self.opponent.is_some()
    }

    /// Whether this run finished faster than every one before it.
    pub fn has_improved(&self) -> bool {
        let Status::Finished { time_ms } = self.status else { return false };
        self.previous_ms.is_none_or(|best| time_ms < best)
    }

    pub fn is_outro_over(&self) -> bool {
        let Status::Finished { time_ms } = self.status else { return false };
        self.session.race_ms() - time_ms as i32 >= OUTRO_MS
    }

    pub fn inputs(&self) -> &Run {
        &self.inputs
    }

    /// The runs that drive along, and where they were at this time of the race.
    pub fn ghosts(&self) -> impl Iterator<Item = (&Best, Frame)> {
        let is_alone = self.companions.is_none();
        let is_shown = !is_alone || (self.replay_ms.is_none() && self.status == Status::Driving);
        let last = self.frames.last().filter(|_| is_shown);
        let now = last.map(|frame| frame.race_ms as f32 - 10.0 * (1.0 - self.between_ticks()));
        let now = self.companions_ms.or(now);
        let own = [&self.rival, &self.leader].into_iter().flatten().filter(move |_| is_alone);
        own.chain(self.companions.iter().flatten()).filter_map(move |run| Some((&**run, run.frame(now?)?)))
    }

    /// The time of the picture, which is between two ticks.
    pub fn shown_ms(&self) -> f32 {
        let last = self.frames.last().map_or(0.0, |frame| frame.race_ms as f32);
        self.replay_ms.unwrap_or(last - 10.0 * (1.0 - self.between_ticks()))
    }

    /// The car as it stands at the start.
    pub fn start_frame(&self) -> Frame {
        self.recording.run[0]
    }

    /// Let these runs drive along, at a time of their own or else at that of the race.
    pub fn accompany(&mut self, runs: Vec<Arc<Best>>, race_ms: Option<f32>) {
        (self.companions, self.companions_ms) = (Some(runs), race_ms);
    }

    /// Show a run in place of the car, at this time. Returns whether it just started.
    pub fn watch_run(&mut self, run: Arc<Best>, race_ms: f32) -> bool {
        let Some(times) = best::times(&run.run) else { return false };
        let race_ms = race_ms.clamp(times.start, times.end);
        let starts = self.replay_ms.is_none_or(|before| race_ms < before)
            || self.watched.as_ref().is_none_or(|before| !Arc::ptr_eq(before, &run));
        (self.watched, self.replay_ms) = (Some(run), Some(race_ms));
        starts
    }

    pub fn stop_watching(&mut self) {
        (self.watched, self.replay_ms) = (None, None);
    }

    /// Play the run again, over and over. Returns whether it just started.
    pub fn watch(&mut self, seconds: f32) -> bool {
        let Some(times) = best::times(&self.recording.run) else { return false };
        let next = self.replay_ms.map(|now| now + seconds * 1000.0).filter(|&now| now < times.end);
        self.replay_ms = Some(next.unwrap_or(times.start));
        next.is_none()
    }

    /// How dark the replay is, from 0 to 1.
    pub fn replay_shade(&self) -> f32 {
        let (Some(now), Some(times)) = (self.replay_ms, best::times(&self.recording.run)) else { return 0.0 };
        let ending = (now - (times.end - FADE_BEFORE_END_MS)) / FADE_OUT_MS;
        let starting = 1.0 - (now - times.start) / FADE_IN_MS;
        ending.max(starting).clamp(0.0, 1.0)
    }

    pub fn take_events(&mut self) -> Vec<(Event, Frame)> {
        std::mem::take(&mut self.events)
    }

    fn between_ticks(&self) -> f32 {
        if self.status == Status::Lost { 1.0 } else { self.unsimulated / TICK_SECONDS }
    }

    /// What the cameras keep clear of.
    pub fn track(&self) -> &Session {
        &self.session
    }

    /// How high the water stands that an eye is in.
    pub fn water_over(&self, eye: glam::Vec3) -> Option<f32> {
        let surface = self.session.water_surface(gearbox_engine::Vec3::from(eye.to_array()), 0.1)?;
        (surface > eye.y).then_some(surface)
    }

    /// The car as displayed now, between the last two ticks.
    pub fn frame(&self) -> Frame {
        let watched = self.watched.as_ref().map_or(&self.recording.run, |run| &run.run);
        if let Some(frame) = self.replay_ms.and_then(|now| best::frame_at(watched, now)) {
            return frame;
        }
        match self.frames.as_slice() {
            [.., before, last] => lerp_frame(before, last, self.between_ticks()),
            [only] => *only,
            [] => unreachable!("a race always has a frame"),
        }
    }

    /// Each moving obstacle's place in the map, without its motion.
    pub fn obstacle_placements(&self) -> Vec<Mat4> {
        let constraints = &self.session.dyna.constraints;
        constraints.iter().map(|constraint| mat4(&constraint.placement.to_array())).collect()
    }

    pub fn obstacles(&self) -> Vec<Mat4> {
        if let Some(now) = self.replay_ms {
            return self.recording.obstacles(now);
        }
        let [before, last] = &self.obstacles;
        lerp_poses(before, last, self.between_ticks())
    }

    /// Crossing times so far, in ms.
    pub fn checkpoint_times(&self) -> Vec<u32> {
        let mut times = self.session.race().map_or_else(Vec::new, |race| race.checkpoints);
        for (own, told) in &self.official {
            times.iter_mut().filter(|time| *time == own).for_each(|time| *time = *told);
        }
        times
    }

    /// Every line that was crossed so far, by its place in [`Race::landmarks`], with the time in ms.
    pub fn crossings(&self) -> Vec<(u32, u32)> {
        self.session.crossing_waypoints().into_iter().zip(self.checkpoint_times()).collect()
    }

    /// The starts, checkpoints and finishes in the game's order.
    pub fn landmarks(&self) -> Vec<Landmark> {
        let waypoints = &self.session.race.rules.waypoints;
        let is_linked = |group: u32| waypoints.iter().filter(|other| other.group == group).count() > 1;
        let read = |waypoint: &RaceWaypoint| {
            let is_goal = waypoint.flags.contains(WaypointFlags::GOAL);
            let kind = match waypoint.flags.contains(WaypointFlags::SPAWN) {
                true if is_goal => LandmarkKind::StartFinish,
                true => LandmarkKind::Start,
                false if is_goal => LandmarkKind::Finish,
                false if is_linked(waypoint.group) => LandmarkKind::LinkedCheckpoint,
                false => LandmarkKind::Checkpoint,
            };
            let position = waypoint.pose.pos.to_array();
            Landmark { kind, order: waypoint.order, position }
        };
        waypoints.iter().map(read).collect()
    }

    /// How much later than the fastest run it crossed the last checkpoint, in ms.
    pub fn gap(&self) -> Option<i64> {
        let times = self.checkpoint_times();
        let last = times.len().checked_sub(1)?;
        Some(i64::from(times[last]) - i64::from(*self.rival()?.checkpoints_ms.get(last)?))
    }

    pub fn respawn_count(&self) -> u32 {
        self.session.respawn_count()
    }

    pub fn laps(&self) -> Laps {
        let rules = &self.session.race.rules;
        Laps {
            driven: self.session.race().map_or(0, |race| race.laps),
            total: if rules.lap_race { rules.laps } else { 0 },
            checkpoints: rules.checkpoints_per_lap,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandmarkKind {
    Start,
    Checkpoint,
    /// One of several that count as the same checkpoint.
    LinkedCheckpoint,
    Finish,
    StartFinish,
}

/// A start, a checkpoint or a finish on the track.
#[derive(Clone, Copy, Debug)]
pub struct Landmark {
    pub kind: LandmarkKind,
    /// The number that the author gave it.
    pub order: u32,
    pub position: [f32; 3],
}

/// How far the race goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Laps {
    pub driven: u32,
    /// Zero on a track from a start to a finish.
    pub total: u32,
    /// In one lap, without its goal.
    pub checkpoints: u32,
}

/// The car's frame, or None once it has left the world.
pub fn read_car(session: &Session, controls: Controls) -> Option<Frame> {
    if session.try_body().is_some() {
        return Some(Frame::read(session, controls));
    }
    let frozen = session.clock.now <= session.vehicle().frozen_until.saturating_add(BODY_RETURNS_MS);
    frozen.then(|| Frame::read_frozen(session, controls))
}

fn obstacle_poses(session: &Session) -> Vec<Mat4> {
    let dyna = &session.dyna;
    let pose = |constraint: &KinematicConstraint| {
        let motion = dyna.animations[constraint.animation as usize].current;
        mat4(&(constraint.placement * motion).to_array())
    };
    dyna.constraints.iter().map(pose).collect()
}

fn lerp_poses(before: &[Mat4], after: &[Mat4], t: f32) -> Vec<Mat4> {
    before.iter().zip(after).map(|(a, b)| lerp_pose(a, b, t)).collect()
}

fn lerp_pose(a: &Mat4, b: &Mat4, t: f32) -> Mat4 {
    let ((_, turn_a, at_a), (_, turn_b, at_b)) =
        (a.to_scale_rotation_translation(), b.to_scale_rotation_translation());
    Mat4::from_rotation_translation(turn_a.slerp(turn_b, t), at_a.lerp(at_b, t))
}
