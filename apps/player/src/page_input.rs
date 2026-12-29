//! Hands what is pressed to the pages of the game's scripts, by the names that those have for it.

use gearbox_menus::{Device as Held, Menus};
use gilrs::Button;
use winit::keyboard::KeyCode;

use crate::controls::{Command, Device};

pub trait PageInput {
    fn hold_device(&mut self, device: Device);
    fn command(&mut self, command: Command, repeats: bool);
    /// A button that only these pages use. Returns whether it is one.
    fn button(&mut self, button: Button) -> bool;
    /// A key that was pressed, with the text that it writes.
    fn key(&mut self, key: KeyCode, repeats: bool, text: &str);
    /// Press or let go of the left button of the mouse.
    fn press_mouse(&mut self, is_down: bool);
}

impl PageInput for Menus {
    fn hold_device(&mut self, device: Device) {
        self.hold(match device {
            Device::Keyboard => Held::Keyboard,
            Device::PlayStation => Held::PlayStation,
            Device::OtherController => Held::Xbox,
        });
    }

    fn command(&mut self, command: Command, repeats: bool) {
        if let Some(action) = action(command) {
            self.act(action, repeats);
        }
    }

    fn button(&mut self, button: Button) -> bool {
        let action = match button {
            Button::West => "Action1",
            Button::North => "Action2",
            Button::LeftTrigger2 => "Action3",
            Button::RightTrigger2 => "Action4",
            _ => return false,
        };
        self.act(action, false);
        true
    }

    fn key(&mut self, key: KeyCode, repeats: bool, text: &str) {
        if self.is_typing() {
            match key {
                KeyCode::Backspace => return self.write("\u{8}"),
                KeyCode::Enter | KeyCode::NumpadEnter => return self.write("\n"),
                KeyCode::Escape => {}
                _ => {
                    let letters: String = text.chars().filter(|letter| !letter.is_control()).collect();
                    return self.write(&letters);
                }
            }
        }
        if let Some(action) = key_action(key) {
            if !repeats {
                self.act(action, false);
            }
            return;
        }
        match Command::from_menu_key(key) {
            Some(command) if command.moves() || !repeats => self.command(command, repeats),
            Some(_) => {}
            None if !repeats => self.press_key(&format!("{key:?}")),
            None => {}
        }
    }

    fn press_mouse(&mut self, is_down: bool) {
        self.press(is_down);
        if is_down {
            self.click(false);
        }
    }
}

/// The names that the scripts have for the buttons.
pub fn button_name(button: Button) -> String {
    let name = match button {
        Button::South => "A",
        Button::East => "B",
        Button::West => "X",
        Button::North => "Y",
        Button::LeftTrigger => "L1",
        Button::RightTrigger => "R1",
        Button::LeftTrigger2 => "L2",
        Button::RightTrigger2 => "R2",
        Button::LeftThumb => "LeftStick",
        Button::RightThumb => "RightStick",
        Button::DPadUp => "Up",
        Button::DPadDown => "Down",
        Button::DPadLeft => "Left",
        Button::DPadRight => "Right",
        Button::Start => "Menu",
        Button::Select => "View",
        _ => return format!("{button:?}"),
    };
    name.into()
}

/// The keys that do what only controllers have a button for elsewhere. These are the game's.
fn key_action(key: KeyCode) -> Option<&'static str> {
    Some(match key {
        KeyCode::Home => "Action1",
        KeyCode::End => "Action2",
        KeyCode::F1 => "Action3",
        KeyCode::F2 => "Action4",
        _ => return None,
    })
}

fn action(command: Command) -> Option<&'static str> {
    Some(match command {
        Command::Up => "Up",
        Command::Down => "Down",
        Command::Left => "Left",
        Command::Right => "Right",
        Command::PageUp => "PageUp",
        Command::PageDown => "PageDown",
        Command::Select => "Select",
        Command::Back => "Cancel",
        Command::Menu => "AppMenu",
        Command::Profile => "Action2",
        _ => return None,
    })
}
