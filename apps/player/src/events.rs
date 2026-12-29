//! What happens to the car between two ticks, for the notices and the sounds.

use gearbox_engine::gameplay;
use gearbox_engine::vehicle::effects::ActiveEffects;
use gearbox_packs::assets::Car;
use gearbox_render::frame::{Frame, Impact};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// The countdown reaches this number.
    Countdown(u8),
    /// The race starts.
    Go,
    Checkpoint,
    Finish,
    /// A wheel or the body reaches a surface with a gameplay effect.
    Touched(u8),
    Gained(ActiveEffects),
    Lost(ActiveEffects),
    Transformed(Car),
    /// The wheels or the body hit something.
    Hit(Impact),
    Shifted,
    Braked,
    /// Gas from a standstill.
    PulledAway,
}

/// How long the countdown stays at each number.
const COUNT_MS: i32 = 500;
const PULL_AWAY_KMH: f32 = 50.0;
/// The gas at which the engine roars.
const PULL_AWAY_GAS: f32 = 0.75;

fn touched(frame: &Frame) -> impl Iterator<Item = u8> {
    let wheels = frame.wheels.iter().filter(|wheel| wheel.contact).map(|wheel| wheel.surface);
    wheels.chain([frame.body_surface]).filter(|&surface| surface != gameplay::NONE)
}

pub fn between(before: &Frame, after: &Frame) -> Vec<Event> {
    let mut events = Vec::new();
    let mut when = |happened: bool, event: Event| {
        if happened {
            events.push(event);
        }
    };
    for number in 1..=3 {
        let begins = -COUNT_MS * i32::from(number);
        when(before.race_ms <= begins && after.race_ms > begins, Event::Countdown(number));
    }
    when(before.race_ms < 0 && after.race_ms >= 0, Event::Go);
    when(before.finish.is_none() && after.finish.is_some(), Event::Finish);
    when(before.waypoints < after.waypoints && after.finish.is_none(), Event::Checkpoint);
    when(before.model != after.model, Event::Transformed(after.model));
    let surfaces: std::collections::BTreeSet<u8> = touched(after).collect();
    for surface in surfaces {
        when(!touched(before).any(|other| other == surface), Event::Touched(surface));
    }
    let gained = after.effects & !before.effects;
    let lost = before.effects & !after.effects;
    when(gained != 0, Event::Gained(ActiveEffects(gained)));
    when(lost != 0, Event::Lost(ActiveEffects(lost)));
    if !before.continuous_with(after) {
        return events;
    }
    when(before.gear != after.gear, Event::Shifted);
    when(!before.brakes && after.brakes, Event::Braked);
    let presses_gas = before.controls.gas <= PULL_AWAY_GAS && after.controls.gas > PULL_AWAY_GAS;
    let is_slow = after.speed_kmh() < PULL_AWAY_KMH && after.is_grounded();
    when(presses_gas && is_slow, Event::PulledAway);
    events.extend(after.impacts.into_iter().flatten().map(Event::Hit));
    events
}

fn reactor_text(frame: &Frame) -> Option<&'static str> {
    let texts = [
        (ActiveEffects::REACTOR_UP, "Reactor boost up"),
        (ActiveEffects::REACTOR_DOWN, "Reactor boost down"),
        (ActiveEffects::REACTOR_2_UP, "Super reactor boost up"),
        (ActiveEffects::REACTOR_2_DOWN, "Super reactor boost down"),
    ];
    texts.into_iter().find(|(effect, _)| frame.has(*effect)).map(|(_, text)| text)
}

fn turbo_text(frame: &Frame) -> Option<&'static str> {
    match frame.roulette {
        Some(phase) if phase >= 0.75 => Some("Ultra turbo"),
        Some(phase) if phase >= 0.25 => Some("Super turbo"),
        Some(_) => Some("Turbo"),
        None if frame.has(ActiveEffects::TURBO_2) => Some("Super turbo"),
        None => frame.has_turbo().then_some("Turbo"),
    }
}

/// The game's name for the effect that an event brings.
pub fn notice(event: Event, frame: &Frame) -> Option<&'static str> {
    match event {
        Event::Touched(surface) => Some(match surface {
            gameplay::TURBO => "Turbo",
            gameplay::TURBO_2 => "Super turbo",
            // Which one it is shows on the car.
            gameplay::TURBO_ROULETTE => return turbo_text(frame),
            gameplay::FREE_WHEELING => "Engine off",
            gameplay::NO_GRIP => "No grip",
            gameplay::NO_STEERING => "No steering",
            gameplay::FORCE_ACCELERATION => "Force acceleration",
            gameplay::RESET => "Reset",
            gameplay::SLOW_MOTION => "Slow motion",
            gameplay::BUMPER => "Bumper",
            gameplay::BUMPER_2 => "Super bumper",
            gameplay::FRAGILE => "Fragile",
            gameplay::NO_BRAKES => "No brakes",
            gameplay::CRUISE => "Cruise control",
            gameplay::REACTOR_BOOST_LEGACY
            | gameplay::REACTOR_BOOST_2_LEGACY
            | gameplay::REACTOR_BOOST_ORIENTED
            | gameplay::REACTOR_BOOST_2_ORIENTED => return reactor_text(frame),
            _ => return None,
        }),
        Event::Transformed(car) => Some(match car {
            Car::Sport | Car::ClassicStadium => "Stadium car",
            Car::Snow | Car::ClassicSnow => "Snow car",
            Car::Rally | Car::ClassicRally => "Rally car",
            Car::Desert | Car::ClassicDesert => "Desert car",
            Car::Canyon => "Canyon car",
            Car::Valley => "Valley car",
            Car::Lagoon => "Lagoon car",
            Car::Traffic => "Traffic car",
            Car::Bay => "Bay car",
            Car::Coast => "Coast car",
            Car::Island => "Island car",
        }),
        // The reactor and the turbo can start a tick after the touch that says which it was.
        Event::Gained(effects) => {
            let turbo = ActiveEffects::TURBO.0 | ActiveEffects::TURBO_2.0;
            let reactor = ActiveEffects::REACTOR_UP.0
                | ActiveEffects::REACTOR_DOWN.0
                | ActiveEffects::REACTOR_2_UP.0
                | ActiveEffects::REACTOR_2_DOWN.0;
            if effects.0 & reactor != 0 {
                return reactor_text(frame);
            }
            if effects.0 & turbo != 0 { turbo_text(frame) } else { None }
        }
        _ => None,
    }
}

/// The name of the last effect, sliding through the screen.
#[derive(Clone, Copy, Debug, Default)]
pub struct Notice {
    shown: Option<(&'static str, f32)>,
}

impl Notice {
    const SLIDE: f32 = 0.25;
    const STAY: f32 = 1.5;
    const AWAY: f32 = 200.0;

    pub fn show(&mut self, text: &'static str) {
        if self.shown.is_none_or(|(shown, _)| shown != text) {
            self.shown = Some((text, 0.0));
        }
    }

    pub fn advance(&mut self, seconds: f32) {
        self.shown = self
            .shown
            .map(|(text, age)| (text, age + seconds))
            .filter(|(_, age)| *age < 2.0 * Self::SLIDE + Self::STAY);
    }

    /// The text, its place from the middle and its opacity.
    pub fn look(&self) -> Option<(&'static str, f32, f32)> {
        let (text, age) = self.shown?;
        let ease_out = |part: f32| part * (2.0 - part);
        let entered = ease_out((age / Self::SLIDE).min(1.0));
        let left = ease_out(((age - Self::SLIDE - Self::STAY) / Self::SLIDE).clamp(0.0, 1.0));
        Some((text, Self::AWAY * (left + entered - 1.0), entered - left))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gearbox_render::frame::Wheel;

    fn frame() -> Frame {
        let mut body = [0.0; 22];
        (body[0], body[4], body[8]) = (1.0, 1.0, 1.0);
        Frame {
            race_ms: 1000,
            model: Car::Sport,
            body,
            wheels: [Wheel { contact: true, ..Wheel::default() }; 4],
            waypoints: 0,
            finish: None,
            last_crossing: None,
            controls: Default::default(),
            effects: 0,
            slow_motion: 0,
            rpm: 0.0,
            gear: 1,
            shifting_up: false,
            burning: false,
            held: false,
            body_surface: 0,
            wetness: 0.0,
            body_contact: false,
            roulette: None,
            water: None,
            ground: None,
            blows_dust: false,
            reactor_lean: Default::default(),
            wheel_lean: Default::default(),
            scrapes: false,
            roof_contact: false,
            bodywork: Default::default(),
            brakes: false,
            last_turbo: 0,
            cruises: false,
            lights: Default::default(),
            turbo_spent: None,
            impacts: [None; 3],
        }
    }

    #[test]
    fn an_effect_is_picked_up_once_by_its_first_wheel() {
        let (before, mut after) = (frame(), frame());
        after.wheels[0].surface = gameplay::NO_STEERING;
        let events = between(&before, &after);
        assert_eq!(events, [Event::Touched(gameplay::NO_STEERING)]);
        assert_eq!(notice(events[0], &after), Some("No steering"));
        let mut later = after;
        later.wheels[2].surface = gameplay::NO_STEERING;
        assert_eq!(between(&after, &later), []);
    }

    #[test]
    fn a_reactor_says_its_direction_when_it_starts() {
        let (before, mut after) = (frame(), frame());
        after.wheels[0].surface = gameplay::REACTOR_BOOST_2_ORIENTED;
        let touch = between(&before, &after)[0];
        assert_eq!(notice(touch, &after), None);
        let mut started = after;
        started.effects = ActiveEffects::REACTOR_2_DOWN.0;
        let events = between(&after, &started);
        assert_eq!(notice(events[0], &started), Some("Super reactor boost down"));
        // Another pad while it burns.
        assert_eq!(notice(touch, &started), Some("Super reactor boost down"));
    }

    #[test]
    fn hits_are_heard_in_the_tick_they_happen() {
        let (before, mut after) = (frame(), frame());
        let landing = Impact { by_body: false, lands: true, material: 2, strength: 0.4 };
        after.impacts[1] = Some(landing);
        assert_eq!(between(&before, &after), [Event::Hit(landing)]);
        assert_eq!(between(&after, &before), []);
    }

    #[test]
    fn pedals_and_gears_are_heard_when_they_change() {
        let before = frame();
        let mut after = before;
        (after.controls.gas, after.brakes, after.gear) = (1.0, true, 0);
        assert_eq!(between(&before, &after), [Event::Shifted, Event::Braked, Event::PulledAway]);
        assert_eq!(between(&after, &after), []);
        // The engine only roars from low speed.
        let [mut before, mut after] = [frame(), frame()];
        (before.body[16], after.body[16], after.controls.gas) = (40.0, 40.0, 1.0);
        assert_eq!(between(&before, &after), []);
    }

    #[test]
    fn a_notice_slides_in_stays_and_leaves_and_repeats_do_not_restart_it() {
        let mut notice = Notice::default();
        notice.show("Turbo");
        assert_eq!(notice.look(), Some(("Turbo", -200.0, 0.0)));
        notice.advance(0.5);
        assert_eq!(notice.look(), Some(("Turbo", 0.0, 1.0)));
        notice.show("Turbo");
        notice.advance(1.49);
        let (_, place, opacity) = notice.look().unwrap();
        assert!(place > 190.0 && opacity < 0.05);
        notice.advance(0.02);
        assert_eq!(notice.look(), None);
    }

    #[test]
    fn the_countdown_counts_from_three_to_go() {
        let mut heard = Vec::new();
        for race_ms in (-1500..100).step_by(10) {
            let (before, after) = (Frame { race_ms, ..frame() }, Frame { race_ms: race_ms + 10, ..frame() });
            heard.extend(between(&before, &after));
        }
        assert_eq!(heard, [Event::Countdown(3), Event::Countdown(2), Event::Countdown(1), Event::Go]);
    }
}
