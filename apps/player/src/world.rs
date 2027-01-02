use gearbox_platform::thread::JoinHandle;
use gearbox_platform::time::{SystemTime, UNIX_EPOCH};
use gearbox_platform::{fs, thread};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use gearbox_engine::{Controls, Session};
use gearbox_gbx::Map;
use gearbox_gbx::map::MapHeader;
use gearbox_gbx::map::media::CameraFlight;
use gearbox_menus::Label;
use gearbox_packs::assets::Car;
use gearbox_packs::install::Game as Install;
use gearbox_packs::packs::{PackSet, environment};
use gearbox_packs::visual::{Stance, time_of_day};
use gearbox_render::bib::Bib;
use gearbox_render::effects::Effects;
use gearbox_render::flight::Flight;
use gearbox_render::frame::Frame;
use gearbox_render::mesh::DrawList;
use gearbox_render::models::{ContactShadow, GhostLook, VisualGpu, body_transform};
use gearbox_render::particles::{Particles, Replaceable, Sheets, upload};
use gearbox_render::pilot::PilotData;
use gearbox_render::race_camera::{CameraSet, RaceCamera, Seat, Shot};
use gearbox_render::renderer::{Gpu, Renderer, View, record};
use gearbox_render::visual::{self, Look, VisualWorld};
use gearbox_world::{OpenOptions, Prepared};
use glam::{Mat4, Vec3};

use crate::best::{self, Best};
use crate::clips::Clips;
use crate::clones::Clones;
use crate::events::{self, Event, Notice};
use crate::formatted;
use crate::hotseat::{Hotseat, Phase};
use crate::match_settings::{Key, MatchSettings};
use crate::music::Scene;
use crate::nadeo::Records;
use crate::online::Online;
use crate::podium::{Podium, Site};
use crate::race::{ENDLESS_LAPS, Landmark, Race, Status};
use crate::race_hud::Celebration;
use crate::records;
use crate::rivals::{Rank, Rival};
use crate::rounds::{Standings, Step};
use crate::screens;
use crate::settings::Settings;
use crate::sound::Sound;
use crate::splitscreen::{self, Splitscreen};
use crate::theme::Medal;
use crate::wardrobe::CarSource;

const FOG_METRES: [f32; 2] = [80.0, 1100.0];
const BACKDROP: [u8; 3] = [16, 19, 24];

/// How far above the middle of a car its tag points, in meters.
const TAG_HEIGHT: f32 = 1.7;
/// The car counts as stuck below this speed.
const STUCK_KMH: f32 = 10.0;
/// How long a lap may take when the track doesn't tell.
const UNKNOWN_GOLD_MS: u32 = 60_000;

/// The times for the author, gold, silver and bronze medals.
pub type MedalTimes = [Option<u32>; 4];

/// The times of the medals that a track's header names.
pub fn medal_times(header: &MapHeader) -> MedalTimes {
    let [gold, silver, bronze] = header.medal_times_ms.map_or([None; 3], |times| times.map(Some));
    // A track that nobody has validated has no times, which its header writes as the largest number.
    [header.author_time_ms, gold, silver, bronze].map(|time| time.filter(|&time| time < i32::MAX as u32))
}

/// A map being read in the background: its models and its physics side by side.
pub struct Loading {
    file: PathBuf,
    /// The name of the file.
    name: String,
    /// The name the track gives itself.
    pub title: String,
    uid: Option<String>,
    author: Option<String>,
    comments: String,
    medals: MedalTimes,
    models: JoinHandle<Result<VisualWorld>>,
    race_view: JoinHandle<Result<(CameraSet, Sheets)>>,
    physics: JoinHandle<Result<Physics>>,
}

struct Physics {
    session: Session,
    /// The car in place of the track's own.
    forced_car: Option<Car>,
    best: Option<Best>,
    opponent: Option<Best>,
    skins: Vec<(CarSource, VisualWorld)>,
    music: Scene,
    intro: Vec<CameraFlight>,
    clips: Clips,
    clones: Option<Clones>,
    podium: Option<(Site, Option<PilotData>)>,
}

impl Loading {
    pub fn start(
        install: &Install,
        map: &Path,
        opponent: Option<&Path>,
        header: &MapHeader,
        look: Look,
        own_skin: CarSource,
        shows_podium: bool,
        gpu: &Gpu,
    ) -> Self {
        let packs = &install.packs;
        let install = install.clone();
        let name = gearbox_world::paths::map_stem(map).unwrap_or_else(|| map.display().to_string());
        let title = header.name.as_deref().map(formatted::plain).filter(|title| !title.trim().is_empty());
        let paths = || -> (PathBuf, PathBuf) { (packs.into(), map.into()) };
        let ((model_packs, model_map), (view_packs, view_map), (packs, map)) = (paths(), paths(), paths());
        let compressed = gpu.bc;
        let uid = header.uid.clone();
        let opponent = opponent.map(Path::to_path_buf);
        let driver = look.driver.clone();
        let chosen_car = look.car;
        Self {
            file: map.clone(),
            title: title.unwrap_or_else(|| name.clone()),
            name,
            uid: header.uid.clone(),
            author: header.author_name.clone().or_else(|| header.author_login.clone()),
            comments: header.comments.clone(),
            medals: medal_times(header),
            models: thread::spawn(move || visual::load(&model_packs, &model_map, compressed, look)),
            race_view: thread::spawn(move || {
                let packs = PackSet::open(&view_packs)?;
                let region = region(&Map::parse(&fs::read(view_map)?)?);
                Ok((CameraSet::load(&packs)?, Sheets::read(&packs, region, compressed)))
            }),
            physics: thread::spawn(move || {
                let map = Map::parse(&fs::read(map)?)?;
                let packs = PackSet::open(&packs)?;
                let prepared = Prepared::new(&map, &packs)?;
                let own_car = map.player_model.as_deref().unwrap_or(Car::Sport.name());
                let forced_car = chosen_car.filter(|&car| Car::from_name(own_car) != Some(car));
                let session = prepared.open(OpenOptions { car: forced_car, ..OpenOptions::default() })?;
                let best = uid.and_then(|uid| Best::load(&run_name(&uid, forced_car), &session));
                let opponent =
                    opponent.map(|replay| Best::from_replay(&replay, &install, &prepared)).transpose()?;
                let clones = Clones::read(&map, Frame::read(&session, Controls::default()));
                let runs = [&best, &opponent].into_iter().flatten().filter_map(|run| run.skin.as_ref());
                let wanted = runs.chain(clones.iter().flat_map(|clones| &clones.skins));
                let skins = other_skins(wanted, &own_skin, &install, compressed)?;
                let clips = Clips::read(&map, &packs, compressed);
                let site = shows_podium.then(|| Site::find(&map)).flatten();
                let podium = site.map(|site| {
                    let driver = driver.map(|driver| driver.load(packs, Stance::Standing, compressed));
                    let driver = driver.transpose().unwrap_or_else(|error| {
                        gearbox_platform::log!("podium: {error:#}");
                        None
                    });
                    (site, driver)
                });
                let (music, intro) = (music(&map), map.intro);
                Ok(Physics {
                    session,
                    forced_car,
                    best,
                    opponent,
                    skins,
                    music,
                    intro,
                    clips,
                    clones,
                    podium,
                })
            }),
        }
    }

    pub fn is_ready(&self) -> bool {
        self.models.is_finished() && self.race_view.is_finished() && self.physics.is_finished()
    }

    pub fn finish(self, gpu: &Gpu) -> Result<World> {
        let crashed = |_| anyhow!("the loader stopped unexpectedly");
        let physics = self.physics.join().map_err(crashed)?.context("building the track")?;
        let models = self.models.join().map_err(crashed)?.context("reading the models")?;
        let view = self.race_view.join().map_err(crashed)?.context("reading the cameras")?;
        let race = Race::new(physics.session, physics.best, physics.opponent);
        let intro = Some(Flight::new(&physics.intro, body_transform(&race.frame())));
        let mut world = World::new(self.name, self.medals, gpu, &models, &physics.skins, view, race);
        world.podium = physics.podium.map(|(site, driver)| Podium::new(site, driver, &mut world.renderer));
        let Self { file, title, author, comments, uid, .. } = self;
        Ok(World {
            file,
            music: physics.music,
            title,
            author,
            comments,
            uid,
            intro,
            clips: physics.clips,
            clones: physics.clones,
            forced_car: physics.forced_car,
            ..world
        })
    }
}

/// What the best run on a map is kept as. One in another car than the map's own doesn't count for it.
fn run_name(uid: &str, forced_car: Option<Car>) -> String {
    forced_car.map_or_else(|| uid.to_owned(), |car| format!("{uid}-{}", car.name()))
}

/// The cars of runs in another skin than the player's.
fn other_skins<'a>(
    wanted: impl Iterator<Item = &'a CarSource>,
    own: &CarSource,
    install: &Install,
    compressed: bool,
) -> Result<Vec<(CarSource, VisualWorld)>> {
    let mut skins: Vec<(CarSource, VisualWorld)> = Vec::new();
    for skin in wanted {
        if skin != own && skins.iter().all(|(known, _)| known != skin) {
            let car = visual::load_car(install.open()?, Car::Sport, compressed, skin.read(install));
            skins.push((skin.clone(), car));
        }
    }
    Ok(skins)
}

/// What the bib says. The name stands in for a driver who chose nothing.
fn trigram(label: &Label) -> String {
    if !label.trigram.is_empty() {
        return label.trigram.clone();
    }
    formatted::plain(&label.name)
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .take(3)
        .collect::<String>()
        .to_uppercase()
}

/// Load the car of a run that comes later, unless it is known.
pub fn load_skin(
    run: &Best,
    known: &[CarSource],
    install: &Install,
    compressed: bool,
) -> Option<VisualWorld> {
    let skin = run.skin.as_ref().filter(|skin| !known.contains(skin))?;
    Some(visual::load_car(install.open().ok()?, Car::Sport, compressed, skin.read(install)))
}

/// The region that a map lies in.
fn region(map: &Map) -> &'static str {
    let collection = map.decoration_collection.as_deref().or(map.collection.as_deref());
    match environment(collection) {
        Some(environment) if !environment.starts_with("Stadium") => environment,
        _ => "Stadium",
    }
}

fn music(map: &Map) -> Scene {
    Scene::Race { environment: region(map), time_of_day: time_of_day(map) }
}

/// A loaded map, ready to drive.
pub struct World {
    /// The map's file.
    pub file: PathBuf,
    /// The name of the file.
    pub name: String,
    pub title: String,
    /// What plays while driving.
    pub music: Scene,
    pub uid: Option<String>,
    pub author: Option<String>,
    /// What the author wrote about the map.
    pub comments: String,
    pub medals: MedalTimes,
    /// The car that a plugin chose in place of the map's own.
    pub forced_car: Option<Car>,
    /// The starts, checkpoints and finishes.
    pub landmarks: Arc<[Landmark]>,
    /// The flight of the camera before the first start.
    intro: Option<Flight>,
    /// What starts when the car gets somewhere.
    pub clips: Clips,
    /// The cars to overtake, if the track has any.
    pub clones: Option<Clones>,
    /// The rank among the clones, as the rules write it on the car.
    pub clone_rank: Option<String>,
    /// What the camera shows after a match.
    podium: Option<Podium>,
    renderer: Renderer,
    visual: VisualGpu,
    /// The stadium car in the skins of other runs.
    skins: Vec<(CarSource, VisualGpu)>,
    effects: Effects,
    shadow: ContactShadow,
    /// Everyone who drives at the same time.
    drivers: Vec<Driver>,
    /// The number of the driver that is moved, drawn or restarted now.
    current: usize,
    /// The match, when several players take turns.
    pub hotseat: Option<Hotseat>,
    /// The match, when several players share the screen.
    pub splitscreen: Option<Splitscreen>,
    /// Everybody's best times, while this is a server's track.
    pub ranking: Option<Vec<Rank>>,
    /// The best times on Nadeo's servers, once they are known.
    pub records: Option<Records>,
    /// The others on that server.
    pub rivals: Vec<Rival>,
    /// Whether the player only watches the others on a server, and whom, by the server's number.
    is_spectating: bool,
    watched: Option<u8>,
    /// The effects that scripts have yet to hear of, if they show the race.
    effects_to_tell: Option<Vec<(usize, &'static str)>>,
    /// Everybody from the first to the last, while the scripts show the best of them on the podium.
    pub podium_order: Option<Vec<usize>>,
    /// Whether a new best run can be repeated from its inputs, and so be kept.
    is_repeatable: bool,
    /// Which of the pictures that plugins chose are in use.
    pub pictures_version: Option<u64>,
    /// How far a plugin lets the camera see, in meters.
    pub far: Option<f32>,
    is_ray_tracing_refused: bool,
}

/// A race on the map, and how its driver sees it.
pub struct Driver {
    pub race: Race,
    camera: RaceCamera,
    particles: Particles,
    /// Where the car last flattened the grass.
    trod_at: Option<Vec3>,
    pub notice: Notice,
    pub celebration: Option<Celebration>,
    /// For how long the car has hardly moved, in seconds.
    pub stuck_seconds: f32,
    /// Whose car they look at while they wait.
    pub watches: Option<usize>,
}

impl Driver {
    fn new(race: Race, camera: RaceCamera, particles: Particles) -> Self {
        Self {
            race,
            camera,
            particles,
            trod_at: None,
            notice: Notice::default(),
            celebration: None,
            stuck_seconds: 0.0,
            watches: None,
        }
    }

    /// Someone else on the same map, at the start.
    fn another(&self) -> Self {
        let race = self.race.another();
        let camera = self.camera.another(&race.frame());
        Self::new(race, camera, self.particles.another())
    }
}

fn rival_bib(rival: &Rival) -> Bib {
    Bib { trigram: Bib::trigram(&rival.name), number: format!("{:02}", rival.rank), ..Bib::default() }
}

impl World {
    /// The skins of other runs that are loaded.
    pub fn known_skins(&self) -> Vec<CarSource> {
        self.skins.iter().map(|(skin, _)| skin.clone()).collect()
    }

    pub fn add_skin(&mut self, skin: CarSource, car: &VisualWorld) {
        let car = VisualGpu::upload(&mut self.renderer, car);
        self.skins.push((skin, car));
    }

    pub fn uses_compressed_textures(&self) -> bool {
        self.renderer.gpu.bc
    }

    fn new(
        name: String,
        medals: MedalTimes,
        gpu: &Gpu,
        models: &VisualWorld,
        skins: &[(CarSource, VisualWorld)],
        (cameras, sheets): (CameraSet, Sheets),
        race: Race,
    ) -> Self {
        gearbox_platform::log!("{}", models.report);
        let mut renderer = Renderer::new(gpu.clone(), BACKDROP);
        renderer.blown = blown_seconds();
        if let Some(mood) = &models.mood
            && let Err(e) = renderer.set_mood(
                mood,
                &models.lamps,
                &models.sights,
                &models.open_sky,
                models.lightmap.as_ref(),
            )
        {
            gearbox_platform::log!("Mood: {e:#}");
        }
        // The map comes last, as its parts replace those of any upload before.
        let skins =
            skins.iter().map(|(skin, car)| (skin.clone(), VisualGpu::upload(&mut renderer, car))).collect();
        let mut visual = VisualGpu::upload(&mut renderer, models);
        let effects = Effects::upload(&mut renderer, &models.effects);
        let shadow = ContactShadow::new(&mut renderer);
        let particles = Particles::new(&mut renderer, &sheets);
        let camera = RaceCamera::new(cameras, &race.frame());
        let obstacles = race.obstacle_placements();
        visual.carry(&obstacles);
        gearbox_platform::log!("{} moving obstacles, {} moving parts", obstacles.len(), visual.carried());
        Self {
            file: PathBuf::new(),
            title: name.clone(),
            music: Scene::Silence,
            name,
            uid: None,
            author: None,
            comments: String::new(),
            medals,
            forced_car: None,
            landmarks: race.landmarks().into(),
            intro: None,
            clips: Clips::default(),
            clones: None,
            clone_rank: None,
            podium: None,
            renderer,
            visual,
            skins,
            effects,
            shadow,
            drivers: vec![Driver::new(race, camera, particles)],
            current: 0,
            hotseat: None,
            splitscreen: None,
            ranking: None,
            records: None,
            rivals: Vec::new(),
            is_spectating: false,
            watched: None,
            effects_to_tell: None,
            podium_order: None,
            is_repeatable: true,
            pictures_version: None,
            far: None,
            is_ray_tracing_refused: false,
        }
    }

    /// Draw the marks and the smoke of the tires with these pictures.
    pub fn replace_pictures(&mut self, pictures: &[(Replaceable, visual::TexData)]) {
        let textures: Vec<_> =
            pictures.iter().map(|(place, picture)| (*place, upload(&mut self.renderer, picture))).collect();
        self.drivers.iter_mut().for_each(|driver| driver.particles.replace(&textures));
    }

    /// The driver whose turn it is to be moved or drawn.
    pub fn driver(&self) -> &Driver {
        &self.drivers[self.current]
    }

    pub fn driver_mut(&mut self) -> &mut Driver {
        &mut self.drivers[self.current]
    }

    pub fn drivers(&self) -> impl ExactSizeIterator<Item = &Driver> {
        self.drivers.iter()
    }

    /// Move, draw or restart another driver from now on.
    pub fn choose_driver(&mut self, driver: usize) {
        self.current = driver.min(self.drivers.len() - 1);
    }

    #[cfg(test)]
    pub fn drivers_mut(&mut self) -> impl Iterator<Item = &mut Driver> {
        self.drivers.iter_mut()
    }

    /// The number of the driver chosen last.
    pub fn current_driver(&self) -> usize {
        self.current
    }

    /// Let several players drive at once, each with the points from the tracks before.
    pub fn begin_splitscreen(&mut self, settings: MatchSettings, standings: Standings) {
        self.skip_intro();
        let players = standings.points.len();
        let author_ms = self.set_match_laps(&settings);
        self.splitscreen = Some(Splitscreen::new(settings, standings, author_ms));
        self.podium.iter_mut().for_each(Podium::rewind);
        self.replace_drivers(players);
    }

    /// Put so many new drivers at the start, without any runs so far.
    fn replace_drivers(&mut self, players: usize) {
        self.current = 0;
        self.drivers = (0..players).map(|_| self.drivers[0].another()).collect();
    }

    /// Race over as many laps as the match wants, and return the author's time for them.
    fn set_match_laps(&mut self, settings: &MatchSettings) -> Option<u32> {
        let race = &mut self.drivers[0].race;
        let of_track = race.laps().total;
        let author_ms = self.medals[0];
        let forced = settings.limit(Key::ForcedLaps);
        let laps = if settings.is_on(Key::InfiniteLaps) { Some(ENDLESS_LAPS) } else { forced };
        let Some(laps) = laps.filter(|_| of_track > 0) else { return author_ms };
        race.set_laps(laps);
        if laps == ENDLESS_LAPS { None } else { Some(author_ms? / of_track * laps) }
    }

    /// Whether several players compete here.
    pub fn is_match(&self) -> bool {
        self.hotseat.is_some() || self.splitscreen.is_some()
    }

    /// Let several players take turns.
    pub fn begin_hotseat(&mut self, players: usize) {
        let [author, gold, ..] = self.medals;
        let track_ms = gold.or(author).unwrap_or(UNKNOWN_GOLD_MS);
        // Everybody drives only one lap.
        let laps = self.drivers[self.current].race.laps().total.max(1);
        self.hotseat = Some(Hotseat::new(players, track_ms.div_ceil(laps)));
        self.prepare_turn();
    }

    /// Put the next player at the start, with the others' runs beside them.
    fn prepare_turn(&mut self) {
        let Some(hotseat) = &self.hotseat else { return };
        self.drivers[self.current].race.share(hotseat.rivals());
        self.start_again();
    }

    pub fn restart_match(&mut self) {
        if let Some(splitscreen) = &self.splitscreen {
            let settings = splitscreen.settings.clone();
            return self.begin_splitscreen(settings, Standings::new(self.drivers.len()));
        }
        let Some(hotseat) = &mut self.hotseat else { return };
        hotseat.restart();
        self.prepare_turn();
    }

    /// Whether the car can be driven, and no other player has to take over first.
    pub fn is_racing(&self) -> bool {
        let has_turn = self.hotseat.as_ref().is_none_or(|hotseat| hotseat.phase == Phase::Racing);
        has_turn && self.splitscreen.as_ref().is_none_or(Splitscreen::is_racing)
    }

    /// Go on to the next step of the match, as the players ask for or once its time is over.
    pub fn continue_match(&mut self, seconds: Option<f32>) {
        if let Some(seconds) = seconds {
            self.wait_in_splitscreen(seconds);
        }
        let Some(hotseat) = &mut self.hotseat else { return };
        let before = hotseat.phase;
        match (before, seconds) {
            (_, Some(seconds)) => hotseat.wait(seconds),
            (Phase::Ready, None) => hotseat.phase = Phase::Racing,
            (Phase::Ranked { .. }, None) => hotseat.next_turn(),
            _ => {}
        }
        if hotseat.phase == Phase::Ready && before != Phase::Ready {
            self.prepare_turn();
        }
    }

    /// Go on with the match of everybody at once, which may start the next round.
    fn wait_in_splitscreen(&mut self, seconds: f32) {
        let nobody_drives = (0..self.drivers.len()).all(|driver| self.is_out(driver));
        let Some(splitscreen) = &mut self.splitscreen else { return };
        if let Some(rounds) = &mut splitscreen.rounds {
            for (number, driver) in self.drivers.iter().enumerate() {
                rounds.follow(number, &driver.race.checkpoint_times());
            }
        }
        match splitscreen.wait(seconds, nobody_drives) {
            Step::Stay => return,
            Step::StartOver => return self.replace_drivers(self.drivers.len()),
            Step::NextRound => {}
        }
        for driver in 0..self.drivers.len() {
            self.choose_driver(driver);
            self.start_again();
            self.drivers[driver].race.race_alone();
        }
        self.choose_driver(0);
    }

    /// Whether a driver's car left the track until the next round.
    fn is_out(&self, driver: usize) -> bool {
        let Some(rounds) = self.splitscreen.as_ref().and_then(|splitscreen| splitscreen.rounds.as_ref())
        else {
            return false;
        };
        let race = &self.drivers[driver].race;
        rounds.players[driver].gave_up || race.status == Status::Lost || race.is_outro_over()
    }

    /// Whose car a driver sees: their own, or somebody else's while they wait for the next round.
    pub fn watched_by(&self, driver: usize) -> usize {
        if self.is_scripted() {
            return self.drivers[driver].watches.unwrap_or(driver);
        }
        if !self.is_out(driver) {
            return driver;
        }
        (0..self.drivers.len()).find(|&other| !self.is_out(other)).unwrap_or(driver)
    }

    /// Whether the camera still flies around the map, before the countdown.
    pub fn is_in_intro(&self) -> bool {
        self.intro.is_some()
    }

    pub fn skip_intro(&mut self) {
        self.intro = None;
    }

    /// Fly on, until the end or until the player wants to drive.
    pub fn advance_intro(&mut self, seconds: f32, controls: Controls, sound: &mut Sound) {
        let Some(flight) = &mut self.intro else { return };
        flight.advance(seconds);
        if flight.is_over() || controls != Controls::default() {
            self.skip_intro();
        }
        self.follow(seconds, sound);
    }

    fn shot(&self) -> Shot {
        match &self.intro {
            Some(flight) => flight.shot(),
            None => self.clips.shot().unwrap_or(*self.drivers[self.current].camera.shot()),
        }
    }

    /// Whether the last run beat every one before it, which only counts alone.
    pub fn has_improved(&self) -> bool {
        !self.is_match() && self.drivers[self.current].race.has_improved()
    }

    /// Start again, unless that ends a player's turn.
    pub fn restart(&mut self) {
        if self.splitscreen.as_ref().is_some_and(|splitscreen| !splitscreen.can_give_up()) {
            return;
        }
        if let Some(rounds) = self.splitscreen.as_mut().and_then(|splitscreen| splitscreen.rounds.as_mut()) {
            // Everybody has one try in a round.
            return rounds.give_up(self.current);
        }
        if !matches!(self.drivers[self.current].race.status, Status::Finished { .. })
            && let Some(hotseat) = &mut self.hotseat
            && hotseat.give_up()
        {
            return;
        }
        self.start_again();
    }

    /// Begin on a server's track.
    pub fn begin_online(&mut self) {
        self.skip_intro();
        self.ranking = Some(Vec::new());
    }

    /// Whether this is a server's track, where only the server starts races.
    pub fn is_online(&self) -> bool {
        self.ranking.is_some()
    }

    /// Leave what is shown and heard of the race to the game's scripts.
    pub fn begin_scripted(&mut self, players: usize) {
        self.effects_to_tell = Some(Vec::new());
        if players > 1 {
            self.skip_intro();
            self.replace_drivers(players);
        }
    }

    /// Show the best on the podium in this order, or nobody any more.
    pub fn show_on_podium(&mut self, order: Option<Vec<usize>>) {
        if self.podium_order.is_none() {
            self.podium.iter_mut().for_each(Podium::rewind);
        }
        self.podium_order = order;
    }

    /// Whether everybody has only a part of the screen.
    pub fn is_shared(&self) -> bool {
        self.drivers.len() > 1
    }

    pub fn is_scripted(&self) -> bool {
        self.effects_to_tell.is_some()
    }

    /// The effects that the cars got since the last time, with the numbers of their drivers.
    pub fn take_effects(&mut self) -> Vec<(usize, &'static str)> {
        self.effects_to_tell.as_mut().map(std::mem::take).unwrap_or_default()
    }

    fn start_again(&mut self) {
        self.skip_intro();
        self.put_at_start();
    }

    /// Put the car at the start, with the whole countdown before it.
    pub fn put_at_start(&mut self) {
        let driver = &mut self.drivers[self.current];
        driver.race.restart();
        driver.notice = Notice::default();
        driver.celebration = None;
        driver.stuck_seconds = 0.0;
        driver.particles.clear();
        driver.particles.wipe();
        driver.camera.cut(&driver.race.frame());
    }

    /// Go back to the last checkpoint.
    ///
    /// Before the first one this starts the run again. Where giving up costs a try, it goes back to
    /// the start with the clock running instead.
    pub fn respawn(&mut self) {
        if self.is_out(self.current) {
            return;
        }
        let tries_are_limited = self.hotseat.is_some()
            || self
                .splitscreen
                .as_ref()
                .is_some_and(|splitscreen| splitscreen.rounds.is_some() || splitscreen.is_warm_up());
        if !tries_are_limited && self.drivers[self.current].race.checkpoint_times().is_empty() {
            return self.restart();
        }
        self.drivers[self.current].race.respawn();
    }

    /// The best medal so far.
    pub fn medal(&self) -> Option<Medal> {
        screens::medal(self.drivers[self.current].race.best_ms()?, self.medals)
    }

    pub fn choose_camera(&mut self, seat: Seat, settings: &Settings) {
        let driver = &mut self.drivers[self.current];
        let alternate_first = settings.alternate_cameras[seat as usize];
        driver.camera.choose(seat, alternate_first, &driver.race.frame());
    }

    pub fn next_camera(&mut self) {
        let driver = &mut self.drivers[self.current];
        driver.camera.next(&driver.race.frame());
    }

    /// Drive on with everybody on a server, whose clock tells how far. Returns whether a new race began.
    pub fn advance_online(
        &mut self,
        online: &mut Online,
        held: &[(f32, Controls)],
        sound: &mut Sound,
    ) -> bool {
        online.watch(self.is_spectating);
        let has_started = online.starts();
        if has_started {
            self.start_again();
        }
        self.ranking = Some(online.ranking());
        if !self.is_spectating {
            online.drive(&mut self.drivers[self.current].race, held);
        }
        self.is_repeatable = !online.is_corrected();
        let frame = self.drivers[self.current].race.frame();
        self.rivals = online.rivals(&frame);
        self.follow_race(held.iter().map(|(seconds, _)| seconds).sum(), sound);
        has_started
    }

    /// Watch somebody on a server in place of driving, or drive again.
    pub fn spectate(&mut self, is_spectating: bool, watched: Option<u8>) {
        if (self.is_spectating, self.watched) == (is_spectating, watched) {
            return;
        }
        (self.is_spectating, self.watched) = (is_spectating, watched);
        self.cut();
    }

    /// Show another place without flying there.
    fn cut(&mut self) {
        let frame = self.shown_car();
        let driver = &mut self.drivers[self.current];
        driver.particles.clear();
        driver.trod_at = None;
        driver.camera.cut(&frame);
    }

    fn watched_rival(&self) -> Option<&Rival> {
        self.rivals.iter().find(|rival| self.is_spectating && Some(rival.number) == self.watched)
    }

    /// The car that the camera follows.
    fn shown_car(&self) -> Frame {
        self.watched_rival().map_or_else(|| self.driver().race.frame(), |rival| rival.frame)
    }

    /// Drive on, with what the car was told and for how long each.
    pub fn advance(&mut self, held: &[(f32, Controls)], sound: &mut Sound) {
        let seconds = held.iter().map(|(seconds, _)| seconds).sum();
        let before_ms = self.drivers[self.current].race.race_ms();
        for &(seconds, controls) in held {
            self.drivers[self.current].race.advance(seconds, controls);
        }
        if self.drivers[self.current].race.status == Status::Driving
            && let Some(hotseat) = &mut self.hotseat
        {
            hotseat
                .spend((self.drivers[self.current].race.race_ms().max(0) - before_ms.max(0)).max(0) as u32);
        }
        self.follow_race(seconds, sound);
    }

    /// Show and sound what happened on the way.
    fn follow_race(&mut self, seconds: f32, sound: &mut Sound) {
        self.drivers[self.current].notice.advance(seconds);
        for (event, frame) in self.drivers[self.current].race.take_events() {
            if let Some(text) = events::notice(event, &frame) {
                match &mut self.effects_to_tell {
                    Some(effects) => effects.push((self.current, text)),
                    None => self.drivers[self.current].notice.show(text),
                }
            }
            match (event, frame.finish) {
                (Event::Finish, Some(time_ms)) => self.finish(time_ms, sound),
                (Event::Checkpoint, _) if self.is_scripted() => {}
                (Event::Checkpoint, _) => sound.checkpoint(self.gap().map(i64::signum)),
                _ => sound.react(event, &frame),
            }
        }
        if let Some(celebration) = &mut self.drivers[self.current].celebration {
            celebration.advance(seconds, sound);
        }
        let frame = self.shown_car();
        let driver = &self.drivers[self.current];
        if self.drivers.len() == 1 {
            let (respawns, track) = (driver.race.respawn_count(), driver.race.track());
            self.clips.follow(&frame, respawns, seconds, &driver.camera, track);
        }
        let stuck = frame.race_ms > 0
            && self.drivers[self.current].race.status == Status::Driving
            && frame.speed_kmh() < STUCK_KMH;
        self.drivers[self.current].stuck_seconds =
            if stuck { self.drivers[self.current].stuck_seconds + seconds } else { 0.0 };
        self.follow(seconds, sound);
    }

    /// How far behind the best run the driver is, in what counts here.
    fn gap(&self) -> Option<i64> {
        let race = &self.driver().race;
        if splitscreen::counts_respawns(self) { race.respawn_gap() } else { race.gap() }
    }

    fn finish(&mut self, time_ms: u32, sound: &mut Sound) {
        if !self.is_scripted() {
            sound.checkpoint(self.gap().map(i64::signum));
        }
        if let Some(rounds) = self.splitscreen.as_mut().and_then(|splitscreen| splitscreen.rounds.as_mut()) {
            rounds.finish(self.current, time_ms);
        }
        if let Some(hotseat) = &mut self.hotseat {
            hotseat.finish(self.drivers[self.current].race.finished_run(time_ms));
        }
        // The rules of scripts say themselves what counts.
        if self.has_improved() && !self.is_scripted() {
            self.celebrate(time_ms);
            self.keep_run(time_ms);
        }
    }

    /// Keep the run that was just finished as the player's best one.
    pub fn keep_run(&mut self, time_ms: u32) {
        let Some(uid) = self.uid.as_ref().filter(|_| self.is_repeatable) else { return };
        let inputs = self.drivers[self.current].race.inputs();
        match best::keep(&run_name(uid, self.forced_car), inputs, time_ms) {
            // Records are for the car that the track is made for.
            Ok(()) if self.forced_car.is_none() => records::send(uid),
            Ok(()) => {}
            Err(error) => gearbox_platform::log!("best run: {error:#}"),
        }
    }

    fn celebrate(&mut self, time_ms: u32) {
        let before = self.drivers[self.current].race.rival().map(|rival| rival.time_ms);
        let earned = screens::medal(time_ms, self.medals);
        let medal = earned.filter(|_| before.and_then(|time| screens::medal(time, self.medals)) != earned);
        self.drivers[self.current].celebration = Some(Celebration::new(time_ms, before, medal));
    }

    /// Let time pass while the car stands still.
    pub fn wait(&mut self, seconds: f32, sound: &mut Sound) {
        self.follow(seconds, sound);
    }

    /// Show a run in place of the car, at this time of its race.
    pub fn watch_run(&mut self, run: Arc<Best>, race_ms: f32, seconds: f32, sound: &mut Sound) {
        let driver = &mut self.drivers[self.current];
        if driver.race.watch_run(run, race_ms) {
            driver.particles.clear();
            driver.camera.cut(&driver.race.frame());
        }
        self.follow(seconds, sound);
    }

    /// Play the last run again, over and over.
    pub fn watch(&mut self, seconds: f32, sound: &mut Sound) {
        let driver = &mut self.drivers[self.current];
        if driver.race.watch(seconds) {
            driver.particles.clear();
            driver.camera.cut(&driver.race.frame());
        }
        self.follow(seconds, sound);
    }

    /// Move the camera, the particles and the sound along with the car.
    fn follow(&mut self, seconds: f32, sound: &mut Sound) {
        /// No car gets this far between two pictures.
        const JUMP: f32 = 20.0;
        let frame = self.shown_car();
        let last = self.drivers[self.current].trod_at;
        if self.is_spectating && last.is_some_and(|last| last.distance(frame.position().into()) > JUMP) {
            self.cut();
        }
        let driver = &mut self.drivers[self.current];
        if driver.particles.update(&frame, &self.visual.reactors(&frame), seconds) {
            sound.backfire();
        }
        self.renderer.flatten_plants(&frame, driver.trod_at);
        driver.trod_at = Some(frame.position().into());
        driver.camera.update(&frame, driver.race.track(), seconds);
        if driver.race.status == Status::Lost && !self.is_spectating {
            if self.current == 0 {
                sound.hush();
            }
            return;
        }
        // Only the first player's car is heard all the time, for there is one pair of speakers.
        if self.current == 0 {
            sound.follow(&frame, seconds);
        }
    }

    /// Drive every car on, each with its own controls, until the match is over.
    pub fn advance_all(&mut self, seconds: f32, held: &[Vec<(f32, Controls)>], sound: &mut Sound) {
        let nothing = [(seconds, Controls::default())];
        for driver in 0..self.drivers.len() {
            if self.is_out(driver) {
                continue;
            }
            self.choose_driver(driver);
            self.advance(held.get(driver).map_or(&nothing, Vec::as_slice), sound);
            if self.splitscreen.is_some() && self.driver().race.is_outro_over() && !self.is_out(driver) {
                self.restart();
            }
        }
        self.choose_driver(0);
        self.wait_in_splitscreen(seconds);
    }

    /// The tags of the runs that drive along, and where they point, from -1 to 1 across and up the view.
    pub fn ghost_tags<'a>(&'a self, aspect: f32) -> Vec<(&'a str, [f32; 2])> {
        let driver = self.driver();
        if self.hotseat.is_some() || self.is_shared() || driver.race.has_opponent() {
            return Vec::new();
        }
        let name = |run: &'a Best| run.label.as_ref().map_or("Personal best", |label| label.name.as_str());
        let tag = |(run, ghost): (&'a Best, Frame)| Some((name(run), self.tag_over(&ghost, aspect)?));
        driver.race.ghosts().filter_map(tag).collect()
    }

    /// The tags of the others on a server that are near enough to read.
    pub fn rival_tags(&self, aspect: f32) -> Vec<(&str, [f32; 2])> {
        const FURTHEST: f32 = 150.0;
        let own = Vec3::from(self.shown_car().position());
        let distance = |rival: &Rival| Vec3::from(rival.frame.position()).distance(own);
        let near = self.rivals.iter().filter(|rival| (CAR_LENGTH..FURTHEST).contains(&distance(rival)));
        near.filter_map(|rival| Some((rival.name.as_str(), self.tag_over(&rival.frame, aspect)?))).collect()
    }

    fn clone_cars(&self) -> Vec<(usize, Frame)> {
        let race_ms = self.driver().race.shown_ms();
        self.clones.iter().filter(|_| !self.is_in_intro()).flat_map(|clones| clones.cars(race_ms)).collect()
    }

    /// When the author of the track was closest to where the car is, for a track with clones.
    pub fn author_ms(&self) -> Option<i32> {
        let race = &self.driver().race;
        let place = Vec3::from(race.frame().position());
        Some(self.clones.as_ref()?.closest_ms(place, race.crossings().len()))
    }

    fn tag_over(&self, car: &Frame, aspect: f32) -> Option<[f32; 2]> {
        let above = Vec3::from(car.position()) + Vec3::Y * TAG_HEIGHT;
        let place = self.driver().camera.shot().view_proj(aspect) * above.extend(1.0);
        (place.w > 0.0).then(|| [place.x / place.w, place.y / place.w])
    }

    /// Each driver's part of a screen, in pixels.
    pub fn views(&self, size: [u32; 2]) -> Vec<[u32; 4]> {
        splitscreen::views(self.drivers.len(), size)
    }

    /// How many drivers are ahead at the last checkpoints, plus one. It is 0 before the first of them.
    fn rank_on_track(&self, driver: usize) -> usize {
        let progress = |driver: &Driver| {
            let times = driver.race.checkpoint_times();
            (std::cmp::Reverse(times.len()), times.last().copied())
        };
        let own = progress(&self.drivers[driver]);
        if own.1.is_none() {
            return 0;
        }
        1 + self.drivers.iter().filter(|other| progress(other) < own).count()
    }

    /// What is on the back of a driver's car: who they are and their rank, which is 0 without a time.
    fn bib(&self, driver: usize, settings: &Settings) -> Bib {
        if let Some(rank) = &self.clone_rank {
            return Bib { trigram: settings.trigram.clone(), number: rank.clone(), ..Bib::default() };
        }
        if let Some(hotseat) = &self.hotseat {
            let player = &hotseat.players[hotseat.current];
            return Bib {
                trigram: Bib::trigram(player.team.name),
                number: format!("{:02}", player.rank + 1),
                ..Bib::default()
            };
        }
        let trigram = if self.is_shared() { format!("P{}", driver + 1) } else { settings.trigram.clone() };
        if self.splitscreen.as_ref().is_some_and(|splitscreen| splitscreen.rounds.is_some()) {
            return Bib { trigram, number: format!("{:02}", self.rank_on_track(driver)), ..Bib::default() };
        }
        if let Some(ranking) = &self.ranking {
            let own = ranking.iter().position(|rank| rank.is_me && rank.best_ms.is_some());
            return Bib {
                trigram,
                number: format!("{:02}", own.map_or(0, |place| place + 1)),
                ..Bib::default()
            };
        }
        let best = |driver: &Driver| driver.race.best_ms();
        let rank = best(&self.drivers[driver])
            .map_or(0, |own| 1 + self.drivers.iter().filter_map(best).filter(|&other| other < own).count());
        Bib { trigram, number: format!("{rank:02}"), ..Bib::default() }
    }

    /// Where the camera is, and how the world is shown with it.
    pub fn view(&self, aspect: f32) -> (Vec3, Mat4) {
        let shot = self.shot();
        (shot.eye, shot.view_proj(aspect))
    }

    pub fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: [u32; 2],
        settings: &Settings,
    ) {
        self.visual.set_hue(settings.hue());
        let shot = self.shot();
        let race_ms = self.drivers[self.current].race.frame().race_ms;
        let aspect = size[0] as f32 / size[1] as f32;
        let mut list = DrawList::default();
        self.visual.visible(&mut list, &shot.view_proj(aspect), shot.eye, true, race_ms);
        self.visual.draw_carried(&mut list, &self.drivers[self.current].race.obstacles());
        let car = self.shown_car();
        // Without anybody to watch, only the empty start is there.
        let has_car = !self.is_spectating || self.watched_rival().is_some();
        let grounded = if car.race_ms <= 0 {
            1.0
        } else {
            car.wheels.iter().filter(|wheel| wheel.contact).count() as f32 / car.wheels.len() as f32
        };
        let is_seen_from_elsewhere = self.is_in_intro() || self.clips.shot().is_some();
        if has_car && (is_seen_from_elsewhere || !self.drivers[self.current].camera.hides_car()) {
            let place = body_transform(&car);
            let bib = self.watched_rival().map_or_else(|| self.bib(self.current, settings), rival_bib);
            self.visual.draw_car(&mut list, &self.shadow, place, Some(&car), None, grounded);
            if is_seen_from_elsewhere || !self.drivers[self.current].camera.is_inside() {
                self.visual.draw_driver(&mut list, place, &car);
            }
            self.visual.draw_bib(&mut list, place, &car, &bib, 1.0);
        }
        for recorded in self.clips.cars() {
            let place = body_transform(&recorded);
            self.visual.draw_car(&mut list, &self.shadow, place, Some(&recorded), None, 0.0);
            self.visual.draw_driver(&mut list, place, &recorded);
        }
        let car_place = Vec3::from(car.position());
        let ghosts = self.drivers[self.current].race.ghosts().filter(|_| {
            !self.is_in_intro() && (settings.shows_ghost || self.hotseat.is_some() || self.is_scripted())
        });
        for (run, ghost) in ghosts {
            let place = body_transform(&ghost);
            let skin = self
                .skins
                .iter()
                .find(|(skin, car)| run.skin.as_ref() == Some(skin) && car.has_car(ghost.model));
            let car = skin.map_or(&self.visual, |(_, car)| car);
            let distance = Vec3::from(ghost.position()).distance(car_place);
            let look = GhostLook {
                hue: run.hue,
                bib: Bib { trigram: run.label.as_ref().map_or("PB".into(), trigram), ..Bib::default() },
                opacity: GhostLook::opacity(distance),
            };
            car.draw_ghost(&mut list, &self.shadow, place, &ghost, &self.visual, &look);
        }
        for (number, clone) in self.clone_cars() {
            let clones = self.clones.as_ref().expect("the clones above");
            let place = body_transform(&clone);
            let worn = clones.skin(number);
            let skin = self.skins.iter().find(|(skin, car)| skin == worn && car.has_car(clone.model));
            let car = skin.map_or(&self.visual, |(_, car)| car);
            car.draw_car(&mut list, &self.shadow, place, Some(&clone), None, 0.0);
            self.visual.draw_driver(&mut list, place, &clone);
            if let Some((_, bib)) = clones.bibs.get(number) {
                self.visual.draw_bib(&mut list, place, &clone, bib, 1.0);
            }
        }
        let others = self.drivers.iter().enumerate().filter(|&(number, _)| number != self.current);
        for (number, other) in others {
            let frame = other.race.frame();
            // Everybody starts at the same place, where their cars would show inside each other.
            if self.is_out(number)
                || Vec3::from(frame.position()).distance(Vec3::from(car.position())) < CAR_LENGTH
            {
                continue;
            }
            let place = body_transform(&frame);
            self.visual.draw_car(&mut list, &self.shadow, place, Some(&frame), None, 0.0);
            self.visual.draw_driver(&mut list, place, &frame);
            self.visual.draw_bib(&mut list, place, &frame, &self.bib(number, settings), 1.0);
            other.particles.draw(&mut list, &self.visual, &frame, shot.eye);
        }
        for rival in &self.rivals {
            if Vec3::from(rival.frame.position()).distance(car_place) < CAR_LENGTH {
                continue;
            }
            let place = body_transform(&rival.frame);
            self.visual.draw_car(&mut list, &self.shadow, place, Some(&rival.frame), None, 0.0);
            self.visual.draw_driver(&mut list, place, &rival.frame);
            self.visual.draw_bib(&mut list, place, &rival.frame, &rival_bib(rival), 1.0);
        }
        let particles = &self.drivers[self.current].particles;
        particles.draw(&mut list, &self.visual, &car, shot.eye);
        self.effects.draw(&mut list, particles.clock(), &shot.view_proj(aspect), shot.eye, false);
        self.record(encoder, target, size, settings, &shot, list);
    }

    /// Whether the map has a podium to show after the match, which is over.
    pub fn is_on_podium(&self) -> bool {
        let is_shown = self.podium_order.is_some()
            || self.splitscreen.as_ref().is_some_and(Splitscreen::is_after_winner);
        self.podium.is_some() && is_shown
    }

    /// Draw the best drivers on the map's podium, with `picture` on the screen behind them.
    pub fn draw_podium(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        picture: &wgpu::Texture,
        settings: &Settings,
        seconds: f32,
    ) {
        let Some(podium) = &mut self.podium else { return };
        podium.advance(seconds);
        let shot = podium.shot();
        let size = [target.texture().width(), target.texture().height()];
        let aspect = size[0] as f32 / size[1] as f32;
        let race = &self.drivers[self.current].race;
        let mut list = DrawList::default();
        self.visual.show_on_podiums(&mut self.renderer, picture);
        self.visual.visible(&mut list, &shot.view_proj(aspect), shot.eye, true, race.frame().race_ms);
        self.visual.draw_carried(&mut list, &race.obstacles());
        let best = splitscreen::best_players(self);
        let podium = self.podium.as_ref().expect("the podium above");
        podium.draw_drivers(&self.renderer, &mut list.instances, best.len());
        for (&player, place) in best.iter().zip(podium.car_places(best.len())) {
            let mut car = Frame::at_rest(self.drivers[player].race.frame().model);
            car.place(place);
            car.wheels.iter_mut().for_each(|wheel| wheel.contact = true);
            let place = body_transform(&car);
            self.visual.draw_car(&mut list, &self.shadow, place, Some(&car), None, 1.0);
            self.visual.draw_bib(&mut list, place, &car, &self.bib(player, settings), 1.0);
        }
        // The drivers' own clocks stand still after the match.
        let clock = self.drivers[self.current].particles.clock() + podium.seconds;
        self.effects.draw(&mut list, clock, &shot.view_proj(aspect), shot.eye, true);
        self.record(encoder, target, size, settings, &shot, list);
    }

    /// Start or stop tracing rays, as the settings say. Every view of a split screen would need its own.
    fn follow_ray_tracing(&mut self, settings: &Settings) {
        let wanted = settings.ray_tracing && !self.is_shared() && !self.is_ray_tracing_refused;
        if wanted == self.renderer.is_tracing() {
            return;
        }
        if !wanted {
            return self.renderer.stop_tracing();
        }
        if let Err(error) = self.renderer.trace(&self.visual.solid()) {
            gearbox_platform::log!("ray tracing: {error:#}");
        }
        // A map that is too large now will be later.
        self.is_ray_tracing_refused = !self.renderer.is_tracing();
    }

    /// Draw what is queued, in its shadows.
    fn record(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: [u32; 2],
        settings: &Settings,
        shot: &Shot,
        mut list: DrawList,
    ) {
        let aspect = size[0] as f32 / size[1] as f32;
        if settings.shadows
            && let Some((cascades, redraws_far)) = self.renderer.cascades(shot.eye, shot.forward)
        {
            self.visual.cast_shadows(&mut list, cascades, redraws_far);
        }
        self.follow_ray_tracing(settings);
        self.renderer.set_quality(settings.quality());
        list.water_over_eye = self.drivers[self.current].race.water_over(shot.eye);
        let (eye, view_proj) = shot.view_proj_rel(aspect);
        let view_proj =
            self.far.map_or(view_proj, |far| gearbox_render::race_camera::ending_at(far) * view_proj);
        let view = View { view_proj, eye, fog: FOG_METRES, realistic: true };
        let job = self.renderer.prepare(size, &view, &list, target);
        record(encoder, &job, None);
    }
}
const CAR_LENGTH: f32 = 4.0;
/// For how long the wind blew before a track starts, so that not every race begins under the same clouds.
/// Test pictures need the same ones every time, or those that `GEARBOX_CLOUDS` names.
fn blown_seconds() -> f32 {
    if cfg!(test) {
        return std::env::var("GEARBOX_CLOUDS").map_or(0.0, |seconds| seconds.parse().unwrap());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    (now.as_secs() % 10_000) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_in_another_car_are_kept_apart() {
        assert_eq!(run_name("uid", None), "uid");
        assert_eq!(run_name("uid", Some(Car::Snow)), "uid-CarSnow");
    }
}
