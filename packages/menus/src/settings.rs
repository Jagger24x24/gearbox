//! What the player can change: the scripts show it on their pages, and say when it is to count.

use gearbox_maniascript::{Object, Value};

use crate::Menus;
use crate::world::{Wish, World};

/// What the player put on the keys and the buttons for something to do in a race.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// What the scripts call it, like `GiveUp`.
    pub action: &'static str,
    /// What the player reads.
    pub title: &'static str,
    pub keys: Vec<String>,
    /// The names that the scripts have for the buttons, like `A`.
    pub buttons: Vec<String>,
}

impl Binding {
    pub fn presses(&self, on_keyboard: bool) -> &[String] {
        if on_keyboard { &self.keys } else { &self.buttons }
    }
}

/// What the player did on the page of the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// What the page shows counts from now on.
    Apply,
    /// The next key or button is for the action with this number, or for nothing any more. The scripts
    /// wait for [`Menus::finish_dialog`].
    Bind {
        action: Option<usize>,
        on_keyboard: bool,
    },
    UnbindAll {
        on_keyboard: bool,
    },
    RestoreBindings {
        on_keyboard: bool,
    },
}

/// The part of the game that something to change belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Game,
    Profile,
    Display,
    Vehicle,
    /// What the scripts themselves remember about the player.
    Memory,
}

impl Owner {
    fn manager(self) -> &'static str {
        match self {
            Self::Game => "ManiaPlanet",
            Self::Profile => "Config",
            Self::Display => "DisplaySettings",
            Self::Vehicle => "SteeredVehicle",
            Self::Memory => "MainUser",
        }
    }
}

impl Menus {
    /// Say what is on the keys and the buttons.
    pub fn set_bindings(&mut self, bindings: Vec<Binding>) {
        self.world.bindings = bindings;
    }

    pub fn set_option(&mut self, owner: Owner, name: &str, value: Value) {
        let Some(object) = self.world.manager(owner.manager()).object() else { return };
        match owner {
            Owner::Memory => self.attached.borrow_mut().set(object, name, value),
            _ => self.world.set_field(object.id, name, value),
        }
    }

    pub fn option(&self, owner: Owner, name: &str) -> Value {
        let Some(object) = self.world.manager(owner.manager()).object() else { return Value::Null };
        match owner {
            Owner::Memory => self.attached.borrow().get(object, name).unwrap_or(Value::Null),
            _ => self.world.field(object.id, name),
        }
    }

    /// The player pressed what a [`Change::Bind`] waited for, or didn't want to.
    pub fn finish_dialog(&mut self, has_succeeded: bool) {
        self.world.set_manager(
            "ManiaPlanet",
            &[("Dialog_IsFinished", Value::Bool(true)), ("Dialog_Success", Value::Bool(has_succeeded))],
        );
    }
}

/// Do what a page of settings wants from the game. Returns whether it was something like that.
pub fn call(world: &mut World, game: Object, name: &str, arguments: &[Value]) -> bool {
    let is_keyboard = |at: usize| {
        let pad = arguments.get(at).and_then(Value::object);
        pad.is_some_and(|pad| &*world.field(pad.id, "Type").text() == "Keyboard")
    };
    let change = match name {
        "DisplaySettings_Apply" => Change::Apply,
        "Dialog_BindInput" => {
            let action = arguments.first().and_then(|action| action.integer().ok());
            let action = action.and_then(|action| usize::try_from(action).ok());
            Change::Bind { action, on_keyboard: is_keyboard(1) }
        }
        "Dialog_UnbindInputDevice" => Change::UnbindAll { on_keyboard: is_keyboard(0) },
        "Dialog_DefaultInputBindings" => Change::RestoreBindings { on_keyboard: is_keyboard(0) },
        "InputBindings_UpdateList" => {
            let on_keyboard = is_keyboard(1);
            list_bindings(world, game, on_keyboard);
            return true;
        }
        // Everything is there all the time, and counts with the settings of the display.
        "DisplaySettings_LoadCurrent"
        | "DisplaySettings_Unload"
        | "AudioSettings_LoadCurrent"
        | "AudioSettings_Unload"
        | "AudioSettings_Apply"
        | "Language_Apply" => return true,
        _ => return false,
    };
    if name.starts_with("Dialog_") {
        world.set_field(game.id, "Dialog_IsFinished", Value::Bool(false));
    }
    world.wishes.push(Wish::Change(change));
    true
}

fn list_bindings(world: &mut World, game: Object, on_keyboard: bool) {
    let presses = world.bindings.iter().map(|binding| binding.presses(on_keyboard).join(", "));
    let presses: Vec<String> = presses.collect();
    let presses = Value::texts(presses.iter().map(String::as_str));
    let titles = Value::texts(world.bindings.iter().map(|binding| binding.title));
    for (field, value) in [("Bindings", presses.clone()), ("BindingsRaw", presses), ("ActionNames", titles)] {
        world.set_field(game.id, &format!("InputBindings_{field}"), value);
    }
}
