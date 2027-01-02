use gearbox_platform::{fs, thread};
use std::path::Path;

use gearbox_packs::install::Game as Install;
use gearbox_render::renderer::{COLOR, Gpu};
use winit::keyboard::KeyCode;

use crate::controller::PadEvent;
use crate::controls::{Command, Device, Pad};
use crate::game::{Game, Screen};
use crate::game_menu::GameMenu;
use crate::hotseat::Phase;
use crate::hotseat_page::MatchKind;
use crate::maps::Focus;
use crate::match_settings::{Key, MatchSettings, Value};
use crate::menu::Popup;
use crate::online::{Guest, Guests};
use crate::page_input::PageInput;
use crate::race::ENDLESS_LAPS;
use crate::race::Status;
use crate::race_menu::RaceMenu;
use crate::rounds::Standings;
use crate::settings::{Settings, SkinChoice};
use crate::splitscreen::Mode;

const SIZE: [u32; 2] = [1280, 720];
/// Respawn once on the way, while the car is moving.
const RESPAWN_FRAME: usize = 240;
const FRAME_SECONDS: f32 = 1.0 / 60.0;
const SOUND_RATE: u32 = 48_000;

/// A WAV file in one channel.
fn recording(heard: &[f32]) -> Vec<u8> {
    let data: Vec<u8> = heard.iter().flat_map(|s| ((s * 32767.0) as i16).to_le_bytes()).collect();
    let mut file = b"RIFF".to_vec();
    file.extend((36 + data.len() as u32).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    file.extend(SOUND_RATE.to_le_bytes());
    file.extend((SOUND_RATE * 2).to_le_bytes());
    file.extend(b"\x02\0\x10\0data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

/// The settings of someone who was here before, as a new player is asked for a name first.
fn settings() -> Settings {
    let mut settings = Settings::default();
    (settings.name, settings.region) = ("Player".into(), "France".into());
    settings.skip_intro = std::env::var_os("GEARBOX_FILM").is_none();
    settings
}

fn picture(gpu: &Gpu, texture: &wgpu::Texture) -> image::RgbaImage {
    let row = texture.width() * 4;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * texture.height()),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
        },
        texture.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.unwrap());
    gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
    let mut pixels = buffer.slice(..).get_mapped_range().unwrap().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    image::RgbaImage::from_raw(texture.width(), texture.height(), pixels).unwrap()
}

fn canvas(gpu: &Gpu, [width, height]: [u32; 2]) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[crate::hud::FORMAT],
        texture_binding_view_dimension: None,
    })
}

/// What to press for an entry of `GEARBOX_PAGES` that isn't a page, like `Down1`. The number only names
/// its picture.
fn command(entry: &str) -> Option<Command> {
    let name = entry.trim_end_matches(|letter: char| letter.is_ascii_digit());
    let commands = [
        ("Up", Command::Up),
        ("Down", Command::Down),
        ("Left", Command::Left),
        ("Right", Command::Right),
        ("PageUp", Command::PageUp),
        ("PageDown", Command::PageDown),
        ("Select", Command::Select),
        ("Back", Command::Back),
        ("Profile", Command::Profile),
        ("Pause", Command::Pause),
        ("Restart", Command::Restart),
        ("Respawn", Command::Respawn),
    ];
    commands.into_iter().find(|(known, _)| *known == name).map(|(_, command)| command)
}

/// The pixel that a step like `Click20x380` clicks on.
fn click(step: &str) -> Option<[f32; 2]> {
    let (x, y) = step.strip_prefix("Click")?.split_once('x')?;
    Some([x.parse().ok()?, y.parse().ok()?])
}

/// Press a key for a step like `PressKeyR` or `PressArrowDownx9`, or a button for one like `PadSouth`.
/// Returns whether it is one.
fn press(game: &mut Game, step: &str) -> bool {
    if let Some((step, times)) = step.rsplit_once('x')
        && let Ok(times) = times.parse::<usize>()
    {
        return (0..times).all(|_| press(game, step));
    }
    if let Some(name) = step.strip_prefix("Press") {
        let Ok(key) = serde_json::from_value::<KeyCode>(name.into()) else { return false };
        let letter = name.strip_prefix("Key").unwrap_or_default();
        game.key(key, true, false, letter);
        game.key(key, false, false, "");
        return true;
    }
    let Some(name) = step.strip_prefix("Pad") else { return false };
    let Ok(button) = serde_json::from_value::<gilrs::Button>(name.into()) else { return false };
    for held in [vec![button], Vec::new()] {
        game.pad(PadEvent {
            number: 0,
            device: game.device,
            pressed: (!held.is_empty()).then_some(button),
            pad: Pad { held, stick: 0.0 },
            connected: true,
        });
    }
    true
}

fn page_name(page: &str) -> String {
    page.trim_matches('/').replace(['/', '?', '=', '&'], "-")
}

fn keep_page(page: &str, gpu: &Gpu, texture: &wgpu::Texture) {
    if let Some(folder) = std::env::var_os("GEARBOX_PICTURES") {
        let file = Path::new(&folder).join(format!("menu-{}.png", page_name(page)));
        picture(gpu, texture).save(file).unwrap();
    }
}

/// Use the bar over the top edge of the home screen, with its pictures in `GEARBOX_PICTURES`.
#[test]
#[ignore = "requires a local Trackmania installation and a GPU"]
fn the_title_bar_comes_with_the_mouse() {
    const SIZE: [u32; 2] = [1920, 1080];
    const VOLUMES: [f32; 2] = [1703.0, 24.0];
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let mut game = Game::new(gpu.clone(), &install, settings());
    let draw = |game: &mut Game, name: &str| {
        for _ in 0..20 {
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        let picture = picture(&gpu, &texture);
        if let Some(folder) = std::env::var_os("GEARBOX_PICTURES") {
            picture.save(Path::new(&folder).join(format!("bar-{name}.png"))).unwrap();
        }
        let top = image::imageops::crop_imm(&picture, 1880, 12, 24, 24).to_image();
        top.pixels().filter(|pixel| pixel.0[..3].iter().all(|&part| part > 220)).count()
    };
    assert_eq!(draw(&mut game, "none"), 0);
    game.move_mouse([960.0, 20.0]);
    assert!(draw(&mut game, "shown") > 50, "no button closes the window");
    game.move_mouse(VOLUMES);
    game.press_mouse(0, true, VOLUMES);
    game.press_mouse(0, false, VOLUMES);
    game.move_mouse([1690.0, 78.0]);
    assert!(draw(&mut game, "volumes") > 50);
    game.move_mouse([960.0, 600.0]);
    assert_eq!(draw(&mut game, "gone"), 0);
}

/// Let the car follow the inputs that `GEARBOX_INPUTS` has for the track, if any.
fn follow_inputs(world: &mut crate::world::World) {
    let Some(folder) = std::env::var_os("GEARBOX_INPUTS") else { return };
    let uid = world.uid.clone().unwrap_or_default();
    let Ok(run) = gearbox_run::Run::read(&Path::new(&folder).join(format!("{uid}.inputs"))) else { return };
    world.driver_mut().race.autopilot = Some(run.controls);
}

/// Wait for the finish of a car that follows inputs, and a few seconds more.
fn finish_by_itself(game: &mut Game, texture: &wgpu::Texture) {
    const LONGEST_RUN: usize = 60 * 60;
    let has_finished = |game: &Game| match &game.screen {
        Screen::Driving(world) => matches!(world.driver().race.status, Status::Finished { .. }),
        _ => panic!("the race is over"),
    };
    let start = (0..LONGEST_RUN).find(|_| {
        game.draw(texture, [1920, 1080], FRAME_SECONDS);
        has_finished(game)
    });
    println!("finished after {start:?} frames");
    for _ in 0..5 * 60 {
        game.draw(texture, [1920, 1080], FRAME_SECONDS);
        thread::sleep(std::time::Duration::from_millis(4));
    }
}

/// Run the game's own menus with the user's service account, and look at the pages in `GEARBOX_PAGES`,
/// or the home page. Their pictures go to `GEARBOX_PICTURES`.
/// `GEARBOX_DEVICE` is `PlayStation` or `Xbox` for the icons of these controllers.
/// `Finish1` waits for the car to finish by the inputs in the folder `GEARBOX_INPUTS`.
/// With `GEARBOX_FILM` the intro comes before the pages.
/// With `GEARBOX_STAYS` a race goes on through the next entries, like `Gas`, `Pause1` or `Select1`.
#[test]
#[ignore = "requires a local Trackmania installation, a GPU and a service account"]
fn the_games_own_menus_run() {
    const SIZE: [u32; 2] = [1920, 1080];
    const MOST_FRAMES: usize = 1200;
    /// How long a page moves until it stands still.
    const SETTLING: usize = 400;
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let mut game = Game::new(gpu.clone(), &install, settings());
    let packs = std::sync::Arc::new(install.open().unwrap());
    game.game_menu = Some(GameMenu::new(&install, packs, &gpu, &game.settings));
    let pages = std::env::var("GEARBOX_PAGES").unwrap_or_else(|_| "/home".into());
    game.device = match std::env::var("GEARBOX_DEVICE").as_deref() {
        Ok("PlayStation") => Device::PlayStation,
        Ok("Xbox") => Device::OtherController,
        _ => Device::Keyboard,
    };
    let stays = std::env::var_os("GEARBOX_STAYS").is_some();
    let mut slowest = 0.0f32;
    for page in pages.split(',') {
        if let Screen::Driving(world) = &mut game.screen {
            if page.starts_with("Finish") {
                finish_by_itself(&mut game, &texture);
                keep_page(page, &gpu, &texture);
                continue;
            }
            follow_inputs(world);
            game.hold_key(KeyCode::ArrowUp, page.starts_with("Gas"));
            if let Some(place) = click(page) {
                game.click(place);
            } else if press(&mut game, page) {
            } else if let Some(command) = command(page) {
                game.command(command);
            }
            for _ in 0..SETTLING {
                game.draw(&texture, SIZE, FRAME_SECONDS);
                thread::sleep(std::time::Duration::from_millis(2));
            }
            keep_page(page, &gpu, &texture);
            continue;
        }
        let (mut quiet, mut is_open) = (0, false);
        for _ in 0..MOST_FRAMES {
            let start = std::time::Instant::now();
            game.draw(&texture, SIZE, FRAME_SECONDS);
            slowest = slowest.max(start.elapsed().as_secs_f32());
            let menu = game.game_menu.as_mut().unwrap();
            let is_loading = menu.is_loading() || game.home.is_loading();
            if !is_loading && !is_open {
                (quiet, is_open) = (0, true);
                if let Some(place) = click(page) {
                    game.click(place);
                } else if press(&mut game, page) {
                } else if let Some(command) = command(page) {
                    let menu = game.game_menu.as_mut().unwrap();
                    menu.menus().unwrap().command(command, false);
                } else {
                    let menu = game.game_menu.as_mut().unwrap();
                    if menu.route() != page {
                        menu.open(page);
                    }
                }
            }
            quiet = if is_loading { 0 } else { quiet + 1 };
            if quiet > SETTLING {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(8));
        }
        while matches!(game.screen, Screen::Loading(_)) {
            game.draw(&texture, SIZE, 0.0);
            if matches!(game.screen, Screen::Loading(_)) {
                keep_page("loading", &gpu, &texture);
            }
            thread::sleep(std::time::Duration::from_millis(8));
        }
        if let Screen::Driving(world) = &game.screen {
            println!("{page} drives {}", world.title);
            if stays {
                keep_page(page, &gpu, &texture);
                continue;
            }
            // The menus show the medal afterwards.
            crate::best::keep_time(world.uid.as_deref().unwrap(), 1).unwrap();
            for _ in 0..60 {
                game.draw(&texture, SIZE, FRAME_SECONDS);
            }
        }
        let menu = game.game_menu.as_ref().unwrap();
        println!("{page} is at {}, missing {:?}", menu.route(), menu.missing());
        assert!(menu.is_shown());
        let drawn = menu.drawn();
        if let Some(folder) = std::env::var_os("GEARBOX_PICTURES") {
            keep_page(page, &gpu, &texture);
            fs::write(Path::new(&folder).join(format!("menu-{}.txt", page_name(page))), drawn).unwrap();
        }
        // A track or one of the player's own pages leads back to the menus.
        match game.screen {
            Screen::Home => continue,
            Screen::Driving(_) => game.leave_track(),
            _ => _ = game.command(Command::Back),
        }
        println!("{page} opened something else");
        assert!(matches!(game.screen, Screen::Home), "{page} doesn't lead back");
    }
    println!("the slowest picture took {:.0} ms", slowest * 1000.0);
}

/// Drive a track, or `GEARBOX_MAP`, with the game's own scripts as its rules and everything on the screen.
/// `GEARBOX_STEPS` presses other things instead of just finishing and starting again, like `300:Pause`,
/// and takes pictures at frames, like `320:Picture`.
/// `400:Click20x380` clicks on a pixel, and `400:Clip2` starts a clip of the track. `GEARBOX_MODE` names other rules, like `TrackMania/TM_HotSeat_Local`.
#[test]
#[ignore = "requires a local Trackmania installation and a GPU"]
fn the_games_own_race_runs() {
    const SIZE: [u32; 2] = [1920, 1080];
    const LONGEST_RUN: usize = 40 * 60;
    const SLOW_SECONDS: f32 = 0.02;
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let mut game = Game::new(gpu.clone(), &install, settings());
    let packs = std::sync::Arc::new(install.open().unwrap());
    game.game_menu = Some(GameMenu::new(&install, packs, &gpu, &game.settings));
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/maps/pf-364816.Map.Gbx");
    game.load(&std::env::var_os("GEARBOX_MAP").map_or(golden, Into::into));
    if let Ok(script) = std::env::var("GEARBOX_MODE") {
        game.mode.script = script;
        game.mode.players = if std::env::var_os("GEARBOX_SHARED").is_some() { 2 } else { 1 };
    }
    while matches!(game.screen, Screen::Loading(_)) {
        game.draw(&texture, SIZE, 0.0);
        thread::sleep(std::time::Duration::from_millis(8));
    }
    let keep = |name: String| {
        if let Some(folder) = std::env::var_os("GEARBOX_PICTURES") {
            picture(&gpu, &texture).save(Path::new(&folder).join(format!("race-{name}.png"))).unwrap();
        }
    };
    let (mut slowest, mut frame) = (0.0f32, 0);
    let mut draw = |game: &mut Game| {
        let start = std::time::Instant::now();
        game.draw(&texture, SIZE, FRAME_SECONDS);
        let seconds = start.elapsed().as_secs_f32();
        slowest = slowest.max(seconds);
        if seconds > SLOW_SECONDS {
            println!("frame {frame} took {:.0} ms", seconds * 1000.0);
        }
        frame += 1;
        // The answers from the internet come in their own time.
        let is_waiting = game.script().is_some_and(|race| race.pages.is_waiting());
        thread::sleep(std::time::Duration::from_millis(if is_waiting { 14 } else { 1 }));
    };
    let is_running = |game: &Game| matches!(&game.screen, Screen::Driving(world) if !world.is_in_intro());
    assert!(game.script().is_some(), "the scripts don't run");
    for _ in 0..200 {
        draw(&mut game);
    }
    keep("intro".into());
    game.command(Command::Select);
    game.hold_key(KeyCode::ArrowUp, true);
    if let Ok(steps) = std::env::var("GEARBOX_STEPS") {
        let steps: Vec<(usize, &str)> = steps
            .split(',')
            .filter_map(|step| step.split_once(':'))
            .map(|(frame, step)| (frame.parse().unwrap(), step))
            .collect();
        for frame in 0..=steps.iter().map(|(frame, _)| *frame).max().unwrap_or_default() {
            draw(&mut game);
            for (_, step) in steps.iter().filter(|(at, _)| *at == frame) {
                if let Some(place) = click(step) {
                    game.click(place);
                    continue;
                }
                if let Some(number) = step.strip_prefix("Clip")
                    && let Screen::Driving(world) = &mut game.screen
                {
                    let car = world.driver().race.frame();
                    world.clips.play(number.parse().unwrap(), &car);
                    continue;
                }
                match (*step, command(step)) {
                    ("Picture", _) => keep(format!("{frame:05}")),
                    ("Release", _) => game.hold_key(KeyCode::ArrowUp, false),
                    ("Gas", _) => game.hold_key(KeyCode::ArrowUp, true),
                    ("HoldLeft", _) => game.hold_key(KeyCode::ArrowLeft, true),
                    ("LetGo", _) => game.hold_key(KeyCode::ArrowLeft, false),
                    ("PlayStation", _) => game.device = Device::PlayStation,
                    ("Xbox", _) => game.device = Device::OtherController,
                    ("ShowScores", _) => game.hold_key(KeyCode::Tab, true),
                    ("HideScores", _) => game.hold_key(KeyCode::Tab, false),
                    (_, Some(command)) => _ = game.command(command),
                    (step, None) => panic!("{step} is no step"),
                }
            }
        }
        let missing = game.script().map(|race| race.pages.missing());
        return println!("missing {missing:?}, the slowest picture took {:.0} ms", slowest * 1000.0);
    }
    assert!(is_running(&game));
    let status = |game: &Game| match &game.screen {
        Screen::Driving(world) => world.driver().race.status,
        _ => panic!("the race is over"),
    };
    let finish = |game: &mut Game, draw: &mut dyn FnMut(&mut Game)| {
        for _ in 0..LONGEST_RUN {
            draw(game);
            if matches!(status(game), Status::Finished { .. }) {
                return;
            }
        }
        panic!("no finish");
    };
    finish(&mut game, &mut draw);
    assert!(game.is_driving(), "the menu came too early");
    for _ in 0..5 * 60 {
        draw(&mut game);
    }
    keep("end".into());
    assert!(game.script().is_some_and(|race| race.pages.wants_directions()), "no menu after the finish");
    let Screen::Driving(world) = &game.screen else { unreachable!() };
    assert!(world.driver().race.best_ms().is_some());
    // The usual choice is to drive again, now against that run.
    game.command(Command::Select);
    for _ in 0..3 * 60 {
        draw(&mut game);
    }
    assert!(game.is_driving() && status(&game) == Status::Driving);
    let Screen::Driving(world) = &game.screen else { unreachable!() };
    assert!(world.driver().race.ghosts().next().is_some(), "the best run doesn't drive along");
    keep("again".into());
    game.command(Command::Pause);
    for _ in 0..60 {
        draw(&mut game);
    }
    assert!(!game.is_driving());
    keep("pause".into());
    game.command(Command::Back);
    for _ in 0..30 {
        draw(&mut game);
    }
    assert!(game.is_driving(), "the pause doesn't end");
    println!("the slowest picture took {:.0} ms", slowest * 1000.0);
}

/// Drive a map, or `GEARBOX_MAP` after `GEARBOX_MAP_BEFORE`, with the user's own plugins, and open their windows.
/// The car follows the inputs in the folder `GEARBOX_INPUTS`, if that has some for the map.
#[test]
#[ignore = "requires a local Trackmania installation with Openplanet and a GPU"]
fn openplanet_plugins_run_over_a_race() {
    // The plugins are placed for a whole screen.
    const SIZE: [u32; 2] = [1920, 1080];
    const FRAMES: usize = 1500;
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let keep = |name: &str| {
        if let Some(folder) = std::env::var_os("GEARBOX_PICTURES") {
            picture(&gpu, &texture).save(Path::new(&folder).join(format!("{name}.png"))).unwrap();
        }
    };
    let mut game = Game::new(gpu.clone(), &install, settings());
    game.open_plugins();
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/maps/pf-364816.Map.Gbx");
    let load = |game: &mut Game, map: &Path| {
        game.load(map);
        while matches!(game.screen, Screen::Loading(_)) {
            thread::sleep(std::time::Duration::from_millis(5));
            game.draw(&texture, SIZE, 0.0);
        }
        assert!(matches!(game.screen, Screen::Driving(_)), "the map did not load");
    };
    // Plugins must notice when one map follows another.
    if let Some(map) = std::env::var_os("GEARBOX_MAP_BEFORE") {
        load(&mut game, Path::new(&map));
        for _ in 0..300 {
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        keep("plugins-before");
    }
    load(&mut game, &std::env::var_os("GEARBOX_MAP").map_or(golden, Into::into));
    let Screen::Driving(world) = &mut game.screen else { unreachable!() };
    follow_inputs(world);
    game.hold_key(KeyCode::ArrowUp, true);
    let burns = std::env::var_os("GEARBOX_BURNOUT").is_some();
    let mut spent = std::time::Duration::ZERO;
    for frame in 0..FRAMES {
        // Burn the tires, then drive away from the marks.
        game.hold_key(KeyCode::ArrowDown, burns && frame % 500 < 350);
        game.hold_key(KeyCode::ArrowLeft, burns && frame % 200 < 100);
        let started = gearbox_platform::time::Instant::now();
        game.draw(&texture, SIZE, FRAME_SECONDS);
        spent += started.elapsed();
        if frame % 150 == 100 {
            keep(&format!("plugins-{frame:04}"));
        }
    }
    println!("{:.2} ms per frame", spent.as_secs_f32() * 1000.0 / FRAMES as f32);
    // The bar, its menu, and the settings behind the first item.
    let plugins = game.plugins.as_mut().expect("no plugins");
    plugins.toggle_overlay();
    let mut clicks = vec![
        ("bar".to_owned(), [60.0, 10.0]),
        ("menu".into(), [60.0, 46.0]),
        ("settings".into(), [600.0, 500.0]),
    ];
    // Others can be named as "right,down right,down", for what takes a while to come from the web.
    let own = std::env::var("GEARBOX_CLICKS").ok();
    if let Some(own) = &own {
        let place = |place: &str| {
            let (right, down) = place.split_once(',').unwrap();
            [right.parse().unwrap(), down.parse().unwrap()]
        };
        clicks = own.split(' ').enumerate().map(|(number, at)| (number.to_string(), place(at))).collect();
    }
    for (name, at) in clicks {
        for step in 0..4 {
            let plugins = game.plugins.as_mut().unwrap();
            plugins.move_mouse(at);
            if step == 1 || step == 2 {
                plugins.press_mouse(0, step == 1);
            }
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        for _ in 0..if own.is_some() { 150 } else { 1 } {
            game.draw(&texture, SIZE, FRAME_SECONDS);
            thread::sleep(std::time::Duration::from_millis(if own.is_some() { 10 } else { 0 }));
        }
        // Some plugins load the track again.
        while matches!(game.screen, Screen::Loading(_)) {
            thread::sleep(std::time::Duration::from_millis(5));
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        game.draw(&texture, SIZE, FRAME_SECONDS);
        if let Screen::Driving(world) = &game.screen {
            println!("{name}: in the {}", world.driver().race.frame().model.name());
        }
        keep(&format!("overlay-{name}"));
    }
    let report = game.plugins.as_ref().unwrap().report();
    for (name, state) in &report {
        println!("{name}: {state}");
    }
    assert!(report.iter().any(|(_, state)| state == "running"), "no plugin runs");
}

/// Look at every tab of the garage. Nothing is chosen, for that would be saved.
fn visit_garage(game: &mut Game, texture: &wgpu::Texture, keep: &dyn Fn(&str) -> image::RgbaImage) {
    let settings = game.settings.clone();
    game.screen = Screen::Create;
    game.draw(texture, SIZE, 0.0);
    game.draw(texture, SIZE, 1.0);
    keep("create");
    game.popup = Some(Popup::quit());
    game.draw(texture, SIZE, 1.0);
    keep("quit");
    game.popup = Some(Popup::Notice([
        "Skins are uploaded to Nadeo's servers.",
        "Files in the game's Skins folder are here.",
    ]));
    game.draw(texture, SIZE, 1.0);
    keep("notice");
    game.popup = None;
    game.command(Command::Select);
    let steps = [
        ("create", None),
        ("edit", Some(Command::Down)),
        ("upload", Some(Command::Down)),
        ("reset", Some(Command::Down)),
        ("question", Some(Command::Select)),
        ("skins", Some(Command::Back)),
        ("skins-next", Some(Command::Down)),
        ("club", Some(Command::PageDown)),
        ("pilot", Some(Command::PageDown)),
        ("prestige", Some(Command::PageDown)),
    ];
    for (name, command) in steps {
        // The skin of the country can't be reset, so there is no question.
        if name == "question" {
            game.settings.skin = SkinChoice::File("Another".into());
        }
        if let Some(command) = command {
            game.command(command);
        }
        game.settings.skin = SkinChoice::Country;
        if name == "pilot" {
            (game.settings.first_build, game.settings.plain_suit) = (true, false);
        }
        let started = gearbox_platform::time::Instant::now();
        for _ in 0..12 {
            game.draw(texture, SIZE, 1.0 / 60.0);
        }
        while matches!(&game.screen, Screen::Garage(page) if page.showroom.is_loading()) {
            thread::sleep(std::time::Duration::from_millis(5));
            game.draw(texture, SIZE, 1.0 / 60.0);
        }
        println!("garage {name}: {:.2} s", started.elapsed().as_secs_f32());
        game.draw(texture, SIZE, 1.0);
        keep(&format!("garage-{name}"));
    }
    game.settings = settings;
    assert!(matches!(&game.screen, Screen::Garage(page) if page.showroom.is_ready()), "nothing is on show");
}

/// Let the camera fly to its end, with a picture every half second.
fn watch_intro(game: &mut Game, texture: &wgpu::Texture, keep: &dyn Fn(&str) -> image::RgbaImage) {
    for frame in 0.. {
        let Screen::Driving(world) = &game.screen else { unreachable!() };
        if !world.is_in_intro() {
            println!("the intro took {frame} frames");
            return;
        }
        game.draw(texture, SIZE, FRAME_SECONDS);
        if frame % 30 == 0 {
            keep(&format!("intro-{frame:04}"));
        }
    }
}

/// Hold the accelerator on a press-forward map: it must load, draw and finish.
/// `GEARBOX_PICTURES` keeps the frames, `GEARBOX_WAIT` stays at the start, `GEARBOX_INTRO` watches the flight before it, `GEARBOX_CAMPAIGN` plays a track of a campaign, `GEARBOX_BURNOUT` burns tires there, `GEARBOX_RAYS` traces rays, `GEARBOX_LOW` turns the graphics down, `GEARBOX_CAR_SKIN` wears a skin's file, `GEARBOX_CLOUDS` lets the wind blow for that many seconds before, and `GEARBOX_MAP` tries another map without expecting a finish.
#[test]
#[ignore = "requires a local Trackmania installation and a GPU"]
fn a_press_forward_map_loads_draws_and_finishes() {
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let pictures = std::env::var_os("GEARBOX_PICTURES");
    let keep = |name: &str| {
        let picture = picture(&gpu, &texture);
        if let Some(dir) = &pictures {
            picture.save(Path::new(dir).join(format!("{name}.png"))).unwrap();
        }
        picture
    };

    let mut settings = self::settings();
    if let Some(color) = std::env::var_os("GEARBOX_CAR_COLOR") {
        settings.car_color = color.to_str().unwrap().parse().unwrap();
    }
    settings.ray_tracing = std::env::var_os("GEARBOX_RAYS").is_some();
    if std::env::var_os("GEARBOX_LOW").is_some() {
        settings.resolution = 50.0;
        settings.corner_shading = false;
        settings.plants = false;
        settings.clouds = false;
        settings.smooth_edges = false;
    }
    let mut game = Game::new(gpu.clone(), &install, settings);
    if let Some(file) = std::env::var_os("GEARBOX_CAR_SKIN") {
        game.wear(file.into());
    }
    while game.home.is_loading() {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(&texture, SIZE, 0.0);
    }
    // Let the video play, and the car steer to the right and take off.
    let watch = |game: &mut Game, frames: usize| {
        for _ in 0..frames {
            thread::sleep(std::time::Duration::from_millis(5));
            game.draw(&texture, SIZE, 1.0 / 60.0);
        }
    };
    watch(&mut game, 200);
    let first = keep("home-video");
    for command in [Command::Right, Command::Down, Command::Up] {
        game.command(command);
    }
    watch(&mut game, 120);
    let later = keep("home-hover");
    let moved = first.pixels().zip(later.pixels()).filter(|(a, b)| a.0[0].abs_diff(b.0[0]) > 8).count();
    assert!(moved > 20_000, "only {moved} pixels of the home screen moved");
    let home = keep("home");
    let colors: std::collections::HashSet<_> = home.pixels().map(|pixel| pixel.0).collect();
    assert!(colors.len() > 20_000, "the home screen shows only {} colors", colors.len());
    for (name, command) in [("settings", Command::Up), ("clubs", Command::Down)] {
        game.command(command);
        game.command(Command::Select);
        game.draw(&texture, SIZE, 0.0);
        keep(name);
        game.command(Command::Back);
        game.command(Command::Down);
    }
    // The settings open on their second tab, with the bindings of the device in use.
    game.device = Device::PlayStation;
    for command in [Command::Up, Command::Up, Command::Up, Command::Select, Command::PageDown] {
        game.command(command);
    }
    for (name, command) in
        [("sound", None), ("controls", Some(Command::PageDown)), ("bindings", Some(Command::Up))]
    {
        if let Some(command) = command {
            game.command(command);
        }
        if command == Some(Command::Up) {
            // The buttons at the bottom come before the last line.
            game.command(command.unwrap());
        }
        game.draw(&texture, SIZE, 0.0);
        assert!(name != "controls" || game.is_animating(), "the tabs do not fade");
        game.draw(&texture, SIZE, 0.1);
        keep(&format!("fade-{name}"));
        game.draw(&texture, SIZE, 1.0);
        keep(&format!("settings-{name}"));
    }
    // The profile is three tabs back from the controls. Its first line takes what is typed.
    for command in [Command::PageUp, Command::PageUp, Command::PageUp, Command::Select] {
        game.command(command);
    }
    assert!(game.catch_key(winit::keyboard::KeyCode::Backspace, ""), "the trigram cannot be typed");
    game.draw(&texture, SIZE, 0.0);
    game.draw(&texture, SIZE, 1.0);
    keep("settings-profile");
    game.catch_key(winit::keyboard::KeyCode::Escape, "");
    game.command(Command::Back);
    visit_garage(&mut game, &texture, &keep);
    game.screen = Screen::Play;
    for tab in ["local", "solo", "live"] {
        game.draw(&texture, SIZE, 0.0);
        game.draw(&texture, SIZE, 1.0);
        keep(&format!("play-{tab}"));
        game.command(Command::PageDown);
    }
    game.screen = Screen::Play;
    game.command(Command::Select);
    assert!(matches!(game.screen, Screen::Maps), "the local page does not lead to the tracks");
    let browse = |game: &mut Game, name: &str| {
        // The pictures of the tracks come in on their own.
        for _ in 0..100 {
            game.draw(&texture, SIZE, 0.05);
            thread::sleep(std::time::Duration::from_millis(10));
        }
        keep(name);
    };
    browse(&mut game, "tracks-first");
    game.command(Command::Select);
    browse(&mut game, "tracks");
    game.command(Command::PageDown);
    game.command(Command::PageDown);
    browse(&mut game, "tracks-official");
    game.command(Command::Select);
    assert!(matches!(game.screen, Screen::Campaign), "the packs have no campaign");
    let started = gearbox_platform::time::Instant::now();
    while game.campaign_page.is_loading() {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(&texture, SIZE, 0.05);
    }
    eprintln!("the campaign's tracks were read in {:.1} s", started.elapsed().as_secs_f32());
    browse(&mut game, "campaign");
    game.command(Command::Right);
    game.command(Command::Down);
    browse(&mut game, "campaign-07");
    game.screen = Screen::Play;
    game.command(Command::Right);
    game.command(Command::Down);
    game.command(Command::Select);
    game.browser.typed("0");
    browse(&mut game, "replays");
    if std::env::var_os("GEARBOX_REPLAY").is_some() {
        game.command(Command::Select);
        while matches!(game.screen, Screen::Loading(_)) {
            thread::sleep(std::time::Duration::from_millis(5));
            game.draw(&texture, SIZE, 0.0);
        }
        keep("against-replay");
        let Screen::Driving(world) = &game.screen else { panic!("the replay's map did not load") };
        assert!(world.driver().race.rival().is_some_and(|rival| !rival.run.is_empty()));
    }
    game.screen = Screen::Play;
    game.command(Command::Left);
    game.command(Command::Select);
    game.browser.typed("0");
    game.command(Command::Right);
    browse(&mut game, "tracks-search");
    game.browser.focus = Focus::Tool(3);
    game.command(Command::Select);
    browse(&mut game, "tracks-sort");
    game.command(Command::Back);
    let other = std::env::var_os("GEARBOX_MAP");
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/maps/pf-364816.Map.Gbx");
    if let Some(players) = std::env::var("GEARBOX_SPLITSCREEN").ok().and_then(|text| text.parse().ok()) {
        let map = other.as_deref().map_or(golden.as_path(), Path::new);
        play_splitscreen(&mut game, &texture, map, players, &keep);
        return;
    }
    if std::env::var_os("GEARBOX_HOTSEAT").is_some() {
        play_hotseat(&mut game, &texture, other.as_deref().map_or(&golden, Path::new), &keep);
        return;
    }
    let in_campaign = std::env::var_os("GEARBOX_CAMPAIGN").is_some();
    game.start_loading(other.as_deref().map_or(&golden, Path::new), None, in_campaign);
    game.draw(&texture, SIZE, 0.0);
    keep("loading");
    while matches!(game.screen, Screen::Loading(_)) {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(&texture, SIZE, 0.0);
    }
    let Screen::Driving(world) = &game.screen else { panic!("the map did not load") };
    assert!(world.is_in_intro());
    if std::env::var_os("GEARBOX_INTRO").is_some() {
        watch_intro(&mut game, &texture, &keep);
    }
    game.command(Command::Select);
    // The exposure needs a moment to settle.
    for _ in 0..120 {
        game.draw(&texture, SIZE, 0.0);
        thread::sleep(std::time::Duration::from_millis(8));
    }
    keep("start");
    let Screen::Driving(world) = &game.screen else { unreachable!() };
    println!(
        "best run: {:?} ms, {:?}",
        world.driver().race.best_ms(),
        world.driver().race.rival().map(|best| best.run.len())
    );
    // Six cameras, and back to the first.
    let mut views = std::collections::HashSet::new();
    for view in 1..=6 {
        game.draw(&texture, SIZE, 0.0);
        views.insert(keep(&format!("camera-{view}")).into_raw());
        game.command(Command::NextCamera);
    }
    assert_eq!(views.len(), 6, "some cameras show the same");

    game.hold_key(KeyCode::ArrowUp, true);
    let mut heard = Vec::new();
    let mut slowest = std::time::Duration::ZERO;
    let (started, mut frames) = (gearbox_platform::time::Instant::now(), 0);
    let seconds = if other.is_some() { 8 } else { 30 };
    let burns = std::env::var_os("GEARBOX_BURNOUT").is_some();
    for frame in 0..60 * seconds {
        if burns {
            // First in place, then in circles, and then away.
            game.hold_key(KeyCode::ArrowDown, frame < 300);
            game.hold_key(KeyCode::ArrowLeft, (120..300).contains(&frame));
        }
        let drawing = gearbox_platform::time::Instant::now();
        game.draw(&texture, SIZE, FRAME_SECONDS);
        gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
        slowest = slowest.max(drawing.elapsed());
        heard.extend(game.sound.listen((SOUND_RATE as f32 * FRAME_SECONDS) as usize, SOUND_RATE));
        frames += 1;
        if frame == 600
            && let Screen::Driving(world) = &mut game.screen
        {
            world.driver_mut().notice.show("No steering");
        }
        if frame % 30 == 0 {
            let picture = keep(&format!("drive-{frame:04}"));
            let colors: std::collections::HashSet<_> = picture.pixels().map(|pixel| pixel.0).collect();
            assert!(colors.len() > 2000, "frame {frame} shows only {} colors", colors.len());
        }
        if other.is_some() && frame == 0 && std::env::var_os("GEARBOX_WAIT").is_some() {
            game.hold_key(KeyCode::ArrowUp, false);
        }
        let Screen::Driving(world) = &mut game.screen else { unreachable!() };
        if frame == RESPAWN_FRAME {
            let before = world.driver().race.frame().race_ms;
            let options = PadEvent {
                number: 0,
                connected: true,
                device: Device::PlayStation,
                pad: Pad { held: vec![gilrs::Button::Start], ..Default::default() },
                pressed: Some(gilrs::Button::Start),
            };
            game.pad(options);
            assert!(!game.is_driving());
            game.draw(&texture, SIZE, FRAME_SECONDS);
            keep("pause");
            let menu = game.race_menu.replace(RaceMenu::campaign_pause(true));
            game.draw(&texture, SIZE, FRAME_SECONDS);
            keep("pause-campaign");
            game.race_menu = menu;
            game.command(Command::Back);
            let Screen::Driving(world) = &mut game.screen else { unreachable!() };
            assert_eq!(world.driver().race.frame().race_ms, before, "the race goes on during the pause");
            world.driver_mut().race.respawn();
        }
        let Screen::Driving(world) = &mut game.screen else { unreachable!() };
        if world.driver().race.status != Status::Driving {
            if other.is_none() {
                assert!(
                    matches!(world.driver().race.status, Status::Finished { .. }),
                    "{:?}",
                    world.driver().race.status
                );
                assert_eq!(world.driver().race.fewest_respawns(), Some(1));
                assert_eq!(world.driver().race.respawn_count(), 1);
            }
            break;
        }
    }
    // The celebration, and the menu after the car has rolled out.
    if other.is_none() {
        // Three seconds pass before the menu comes by itself, but a pause brings it at once.
        for frame in 0..4 * 60 {
            if matches!(frame, 5 | 25 | 60 | 170) {
                keep(&format!("finish-{frame:03}"));
                assert!(game.is_driving(), "the menu came too early");
            }
            game.draw(&texture, SIZE, FRAME_SECONDS);
            if frame == 60 {
                game.command(Command::Pause);
                assert!(game.race_menu.take().is_some_and(|menu| menu.is_end()));
            }
        }
        assert!(!game.is_driving(), "no menu after the finish");
        for _ in 0..60 {
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        keep("end-menu");
        game.command(Command::Down);
        game.command(Command::Select);
        assert!(matches!(game.popup, Some(Popup::SaveReplay(_))));
        for _ in 0..30 {
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        keep("save-replay");
        game.command(Command::Back);
        assert!(game.popup.is_none());
        game.command(Command::Up);
        let menu = game.race_menu.replace(RaceMenu::campaign_end(true));
        game.draw(&texture, SIZE, FRAME_SECONDS);
        keep("end-campaign");
        game.race_menu = menu;
        for _ in 0..10 * 60 {
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        keep("end-hidden");
        // The first input only brings the menu back.
        for expected in [false, true] {
            game.command(Command::Back);
            assert_eq!(game.is_driving(), expected);
        }
        // Wait at the start while the best run leaves.
        game.hold_key(KeyCode::ArrowUp, false);
        for frame in 0..3 * 60 {
            game.draw(&texture, SIZE, FRAME_SECONDS);
            if frame == 125 {
                keep("against-best-near");
            }
        }
        keep("against-best");
        let Screen::Driving(world) = &game.screen else { unreachable!() };
        assert!(world.driver().race.ghosts().next().is_some(), "the best run doesn't drive along");
    }
    game.draw(&texture, SIZE, FRAME_SECONDS);
    keep("end");
    if let Some(dir) = &pictures {
        fs::write(Path::new(dir).join("drive.wav"), recording(&heard)).unwrap();
    }
    let loudness = (heard.iter().map(|s| s * s).sum::<f32>() / heard.len() as f32).sqrt();
    assert!((0.01..0.5).contains(&loudness), "the drive's loudness is {loudness}");
    println!("{frames} frames, {:.1?} each, slowest {slowest:.1?}", started.elapsed() / frames);
    let Screen::Driving(world) = &mut game.screen else { unreachable!() };
    if other.is_none() {
        assert!(world.driver().race.best_ms().is_some());
    }
    world.driver_mut().race.restart();
    assert_eq!(world.driver().race.status, Status::Driving);
    assert_eq!(world.driver().race.frame().race_ms, -1500);
}

/// Three players take turns: the first two finish, and the last one never drives off.
fn play_hotseat(
    game: &mut Game,
    texture: &wgpu::Texture,
    map: &Path,
    keep: &dyn Fn(&str) -> image::RgbaImage,
) {
    let browse = |game: &mut Game| {
        for _ in 0..50 {
            game.draw(texture, SIZE, 0.05);
            thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    game.device = Device::Keyboard;
    game.screen = Screen::Hotseat;
    game.hotseat_page.open(MatchKind::Hotseat, game.campaign_page.current_season());
    game.hotseat_page.players = 3;
    game.hotseat_page.add(map);
    game.hotseat_page.add(map);
    browse(game);
    keep("hotseat-page");
    game.command(Command::Back);
    game.draw(texture, SIZE, 1.0);
    keep("hotseat-leave");
    game.command(Command::Back);
    for command in [Command::Down, Command::Down, Command::Right, Command::Down] {
        game.command(command);
    }
    browse(game);
    keep("hotseat-playlist");
    game.command(Command::Select);
    game.draw(texture, SIZE, 1.0);
    keep("hotseat-track");
    game.command(Command::Select);
    game.draw(texture, SIZE, 1.0);
    keep("hotseat-move");
    for command in [Command::Back, Command::Up, Command::Left] {
        game.command(command);
    }
    game.command(Command::Menu);
    while matches!(game.screen, Screen::Loading(_)) {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(texture, SIZE, 0.0);
    }
    let phase = |game: &Game| {
        let Screen::Driving(world) = &game.screen else { panic!("the match is gone") };
        world.hotseat.as_ref().unwrap().phase
    };
    let turn = |game: &mut Game, name: &str| {
        game.draw(texture, SIZE, 0.5);
        assert_eq!(phase(game), Phase::Ready);
        assert!(!game.is_driving());
        keep(&format!("hotseat-{name}-ready"));
        game.command(Command::Select);
        assert!(game.is_driving());
    };
    for name in ["first", "second"] {
        turn(game, name);
        game.hold_key(KeyCode::ArrowUp, true);
        for frame in 0..60 * 60 {
            game.draw(texture, SIZE, FRAME_SECONDS);
            if frame == 300 {
                keep(&format!("hotseat-{name}-drive"));
            }
            if phase(game) != Phase::Racing {
                break;
            }
        }
        game.hold_key(KeyCode::ArrowUp, false);
        assert!(matches!(phase(game), Phase::Ranked { .. }), "{name}: {:?}", phase(game));
        for _ in 0..90 {
            game.draw(texture, SIZE, FRAME_SECONDS);
        }
        keep(&format!("hotseat-{name}-ranked"));
        game.command(Command::Select);
    }
    turn(game, "third");
    game.command(Command::Pause);
    game.draw(texture, SIZE, 1.0);
    keep("hotseat-pause");
    game.command(Command::Back);
    let Screen::Driving(world) = &mut game.screen else { unreachable!() };
    world.hotseat.as_mut().unwrap().spend(u32::MAX);
    game.command(Command::Restart);
    assert!(matches!(phase(game), Phase::Ranked { .. }));
    // The last one can't drive any more, so the second gets another try.
    game.command(Command::Select);
    turn(game, "again");
    let Screen::Driving(world) = &mut game.screen else { unreachable!() };
    world.hotseat.as_mut().unwrap().spend(u32::MAX);
    game.command(Command::Restart);
    game.command(Command::Select);
    for _ in 0..2 {
        game.draw(texture, SIZE, 1.0);
    }
    keep("hotseat-result");
    assert_eq!(phase(game), Phase::Over);
    game.command(Command::Select);
    turn(game, "rematch");
    game.command(Command::Pause);
    game.command(Command::Up);
    game.command(Command::Select);
    assert!(matches!(game.screen, Screen::Hotseat));
}

/// Drive on the server at `GEARBOX_SERVER`, or on an own one with `GEARBOX_MAP` and then `GEARBOX_NEXT_MAP`, for `GEARBOX_SECONDS` each. Without a map, the finish and what comes after it are checked.
#[test]
#[ignore = "requires a local Trackmania installation and a GPU"]
#[cfg(not(target_arch = "wasm32"))]
fn a_race_on_a_server_is_driven_with_others() {
    use std::time::{Duration, Instant};
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let keep = |name: &str| {
        if let Some(dir) = std::env::var_os("GEARBOX_PICTURES") {
            picture(&gpu, &texture).save(Path::new(&dir).join(format!("{name}.png"))).unwrap();
        }
    };
    let mut game = Game::new(gpu.clone(), &install, settings());
    // The server's clock goes on, so this has to take as long as it seems to.
    let mut last = Instant::now();
    let mut guest: Option<Guest> = None;
    let packs = std::sync::Arc::new(install.open().unwrap());
    game.game_menu = Some(GameMenu::new(&install, packs, &gpu, &game.settings));
    let mut draw = |game: &mut Game| {
        if guest.is_none()
            && matches!(game.screen, Screen::Driving(_))
            && let Some(online) = game.online.as_ref().filter(|online| online.is_host())
        {
            guest = Some(Guest::join(online, "Guest", &install.packs));
        }
        if let Some(guest) = &mut guest {
            guest.drive();
        }
        std::thread::sleep(Duration::from_secs_f32(FRAME_SECONDS).saturating_sub(last.elapsed()));
        let seconds = last.elapsed().as_secs_f32();
        last = Instant::now();
        game.draw(&texture, SIZE, seconds);
    };
    game.screen = Screen::Play;
    game.command(Command::Right);
    game.command(Command::Select);
    if !matches!(game.screen, Screen::Network) {
        panic!("the tile doesn't open the page");
    }
    for _ in 0..90 {
        draw(&mut game);
    }
    keep("network");
    let seconds = std::env::var("GEARBOX_SECONDS").map_or(20, |text| text.parse().unwrap());
    let given = std::env::var_os("GEARBOX_MAP");
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/maps/pf-364816.Map.Gbx");
    if let Ok(server) = std::env::var("GEARBOX_SERVER") {
        game.command(Command::Down);
        game.command(Command::Down);
        assert!(game.catch_key(KeyCode::Digit1, &server));
        game.command(Command::Select);
    } else {
        // The game's own server, which has to be in the folder for it.
        if std::env::var_os("GEARBOX_DEDICATED").is_some() {
            game.guests = Guests::Trackmania;
        }
        game.host(given.as_ref().map_or(golden.as_path(), Path::new));
    }
    let expects_finish = given.is_none() && std::env::var_os("GEARBOX_SERVER").is_none();
    for round in 0..2 {
        let waited = Instant::now();
        while !matches!(game.screen, Screen::Driving(_)) {
            assert!(game.network_page.error.is_none(), "{:?}", game.network_page.error);
            assert!(waited.elapsed().as_secs() < 60, "the track doesn't come");
            draw(&mut game);
        }
        game.hold_key(KeyCode::ArrowUp, true);
        let started = Instant::now();
        let (mut frame, mut finishes, mut was_finished, mut starts, mut last_ms) = (0, 0, false, 0, 0);
        while started.elapsed().as_secs() < seconds {
            draw(&mut game);
            // The server may go on to another track.
            assert!(!matches!(game.screen, Screen::Network), "{:?}", game.network_page.error);
            let Screen::Driving(world) = &game.screen else { continue };
            let race = &world.driver().race;
            let is_finished = matches!(race.status, Status::Finished { .. });
            finishes += usize::from(is_finished && !was_finished);
            starts += usize::from(race.frame().race_ms < last_ms);
            (was_finished, last_ms) = (is_finished, race.frame().race_ms);
            if frame % 60 == 0 {
                keep(&format!("online-{round}-{:03}", frame / 60));
                println!(
                    "{:3}: {:6} ms {:?} rivals {} ranking {:?}",
                    frame / 60,
                    race.frame().race_ms,
                    race.status,
                    world.rivals.len(),
                    world.ranking
                );
            }
            frame += 1;
        }
        println!("missing {:?}", game.script().map(|race| race.pages.missing()));
        println!("{finishes} finishes, {starts} starts, {frame} frames");
        assert!(!expects_finish || (finishes > 0 && starts > 0));
        // The menu doesn't stop the race, and restarting is up to the server.
        let time = |game: &Game| match &game.screen {
            Screen::Driving(world) => world.driver().race.frame().race_ms,
            _ => panic!("no longer on the track"),
        };
        game.command(Command::Restart);
        let before = time(&game);
        let mut restarted = false;
        for _ in 0..120 {
            draw(&mut game);
            restarted |= time(&game) < before;
        }
        assert!(restarted, "the server didn't restart the race");
        game.command(Command::Pause);
        let before = time(&game);
        for _ in 0..30 {
            draw(&mut game);
        }
        assert!(!game.is_driving() && time(&game) > before, "the race waits");
        keep("online-pause");
        game.command(Command::Back);
        for _ in 0..30 {
            draw(&mut game);
        }
        assert!(game.is_driving(), "the pause doesn't end");
        game.hold_key(KeyCode::Tab, true);
        for _ in 0..60 {
            draw(&mut game);
        }
        keep("online-scores");
        game.hold_key(KeyCode::Tab, false);
        for step in ["PressKeyT", "PressKeyH", "PressKeyI"] {
            press(&mut game, step);
        }
        for _ in 0..10 {
            draw(&mut game);
        }
        keep("online-chat-0");
        press(&mut game, "PressEnter");
        for _ in 0..30 {
            draw(&mut game);
        }
        keep("online-chat-1");
        // The own car leaves the track until the button is pressed again.
        const SPECTATOR: &str = "Click660x418";
        for (number, is_spectating) in [true, false].into_iter().enumerate() {
            game.command(Command::Pause);
            for _ in 0..40 {
                draw(&mut game);
            }
            game.click(click(SPECTATOR).unwrap());
            for _ in 0..20 {
                draw(&mut game);
            }
            keep(&format!("online-spectator-{number}-menu"));
            if !game.is_driving() {
                game.command(Command::Back);
            }
            for _ in 0..120 {
                draw(&mut game);
            }
            keep(&format!("online-spectator-{number}"));
            assert_eq!(game.script().map(|race| race.pages.is_spectating()), Some(is_spectating));
            assert_ne!(game.script().map(|race| race.has_car()), Some(is_spectating));
        }
        // Everybody goes on to a track that the host chooses in the pause menu.
        const ADVANCED_OPTIONS: &str = "Click617x498";
        const MANAGE_SERVER: &str = "Click630x358";
        for (number, step) in ["Pause", ADVANCED_OPTIONS, MANAGE_SERVER, "Down", "Select", "Right", "Select"]
            .into_iter()
            .enumerate()
        {
            match click(step) {
                Some(place) => _ = game.click(place),
                None => _ = game.command(command(step).unwrap()),
            }
            for _ in 0..50 {
                draw(&mut game);
            }
            keep(&format!("online-choosing-{number}"));
        }
        assert!(matches!(game.screen, Screen::Maps), "the host can't choose a track");
        game.command(Command::Back);
        for _ in 0..30 {
            draw(&mut game);
        }
        assert!(game.is_driving(), "the race doesn't go on after the host has chosen nothing");
        let Some(next) = std::env::var_os("GEARBOX_NEXT_MAP").filter(|_| round == 0) else { break };
        game.host(Path::new(&next));
    }
    // It asks whether to leave.
    use Command::{Pause, Right, Select, Up};
    for (number, command) in [Pause, Up, Select, Right, Select].into_iter().enumerate() {
        game.command(command);
        for _ in 0..40 {
            draw(&mut game);
        }
        keep(&format!("online-leaving-{number}"));
    }
    assert!(matches!(game.screen, Screen::Network), "leaving doesn't lead back to the servers");
    draw(&mut game);
}

/// The settings of a match change how many laps `GEARBOX_MAP` has, which has to be a track of laps.
#[test]
#[ignore = "requires a local Trackmania installation, a GPU and a track of laps"]
fn a_match_changes_the_number_of_laps() {
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let mut game = Game::new(gpu.clone(), &install, settings());
    game.start_loading(Path::new(&std::env::var_os("GEARBOX_MAP").unwrap()), None, false);
    while matches!(game.screen, Screen::Loading(_)) {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(&texture, SIZE, 0.0);
    }
    let Screen::Driving(world) = &mut game.screen else { panic!("the track doesn't load") };
    let of_track = world.driver().race.laps().total;
    assert!(of_track > 0, "the track has no laps");
    let forced = |laps| MatchSettings::new(Mode::Laps).with(Key::ForcedLaps, Value::Number(laps));
    let endless = MatchSettings::new(Mode::Laps).with(Key::InfiniteLaps, Value::Switch(true));
    for (name, settings, laps) in
        [("track", forced(-1), of_track), ("forced", forced(7), 7), ("endless", endless, ENDLESS_LAPS)]
    {
        let Screen::Driving(world) = &mut game.screen else { unreachable!() };
        world.begin_splitscreen(settings, Standings::new(2));
        world.restart_match();
        assert!(world.drivers().all(|driver| driver.race.laps().total == laps));
        println!("{name}: {:?}", crate::splitscreen::limits(world));
        for _ in 0..120 {
            game.draw(&texture, SIZE, FRAME_SECONDS);
        }
        if let Some(dir) = std::env::var_os("GEARBOX_PICTURES") {
            picture(&gpu, &texture).save(Path::new(&dir).join(format!("laps-{name}.png"))).unwrap();
        }
    }
}

/// The first player has a controller and the second one the keyboard. Only the second drives off.
fn play_splitscreen(
    game: &mut Game,
    texture: &wgpu::Texture,
    map: &Path,
    players: usize,
    keep: &dyn Fn(&str) -> image::RgbaImage,
) {
    let pad = |held: Vec<gilrs::Button>, pressed| PadEvent {
        number: 7,
        connected: true,
        device: Device::PlayStation,
        pad: crate::controls::Pad { held, stick: 0.0 },
        pressed,
    };
    game.pad(pad(Vec::new(), None));
    game.screen = Screen::Hotseat;
    game.hotseat_page.open(MatchKind::Splitscreen, None);
    game.hotseat_page.players = players;
    game.hotseat_page.add(map);
    game.draw(texture, SIZE, 1.0);
    keep("splitscreen-page");
    game.command(Command::Down);
    game.command(Command::Right);
    game.command(Command::Profile);
    game.draw(texture, SIZE, 1.0);
    keep("splitscreen-mode-settings");
    game.command(Command::Back);
    game.command(Command::Left);
    game.command(Command::Menu);
    while matches!(game.screen, Screen::Loading(_)) {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(texture, SIZE, 0.0);
    }
    let speeds = |game: &Game| -> Vec<f32> {
        let Screen::Driving(world) = &game.screen else { panic!("the match is gone") };
        world.drivers().map(|driver| driver.race.frame().speed_kmh()).collect()
    };
    let drive = |game: &mut Game, frames: usize| {
        for _ in 0..frames {
            game.draw(texture, SIZE, FRAME_SECONDS);
        }
    };
    game.draw(texture, SIZE, 0.0);
    game.hold_key(KeyCode::ArrowUp, true);
    drive(game, 270);
    keep("splitscreen-second-drives");
    let second_only = speeds(game);
    assert_eq!(second_only.len(), players);
    assert!(second_only[0] < 5.0 && second_only[1] > 50.0, "{second_only:?}");
    game.pad(pad(vec![gilrs::Button::RightTrigger2], None));
    drive(game, 120);
    keep("splitscreen-both-drive");
    assert!(speeds(game)[0] > 50.0, "{:?}", speeds(game));
    // Starting over concerns only the player who asks for it.
    game.pad(pad(vec![gilrs::Button::East], Some(gilrs::Button::East)));
    let restarted = speeds(game);
    assert!(restarted[0] < 5.0 && restarted[1] > 50.0, "{restarted:?}");
    game.command(Command::Pause);
    game.draw(texture, SIZE, 1.0);
    keep("splitscreen-pause");
    for _ in 0..3 {
        game.command(Command::Down);
    }
    game.command(Command::Select);
    game.draw(texture, SIZE, 1.0);
    keep("splitscreen-scores");
    // The first input only closes the table, and the second one the menu.
    game.command(Command::Back);
    assert!(!game.is_driving());
    game.command(Command::Back);
    assert!(game.is_driving());
    let Screen::Driving(world) = &mut game.screen else { unreachable!() };
    for (number, driver) in world.drivers_mut().enumerate() {
        let time_ms = 21_534 - 1_207 * number as u32;
        driver.race.pretend(crate::best::Best {
            time_ms,
            checkpoints_ms: vec![time_ms],
            run: Vec::new(),
            skin: None,
            hue: None,
            label: None,
        });
    }
    world.splitscreen.as_mut().unwrap().wait(280.0, false);
    game.draw(texture, SIZE, 0.5);
    keep("splitscreen-last-second");
    let Screen::Driving(world) = &mut game.screen else { unreachable!() };
    world.splitscreen.as_mut().unwrap().wait(14.0, false);
    for _ in 0..3 {
        game.draw(texture, SIZE, 1.0);
    }
    assert!(!game.is_driving());
    keep("splitscreen-winner");
    for _ in 0..5 {
        game.draw(texture, SIZE, 1.0);
    }
    keep("splitscreen-podium");
    for _ in 0..5 {
        game.draw(texture, SIZE, 1.0);
    }
    keep("splitscreen-result");
    for _ in 0..6 {
        game.draw(texture, SIZE, 1.0);
    }
    assert!(game.is_driving(), "the same track starts again");

    // In Rounds, whoever is out watches the others until everybody gets points.
    fn driven(game: &mut Game) -> &mut crate::world::World {
        let Screen::Driving(world) = &mut game.screen else { panic!("the match is gone") };
        world
    }
    driven(game).begin_splitscreen(MatchSettings::new(Mode::Rounds), Standings::new(players));
    drive(game, 240);
    // Another player who holds the same button is no reason to ignore this one.
    game.pad(pad(Vec::new(), None));
    let other = PadEvent { number: 8, ..pad(vec![gilrs::Button::East], None) };
    game.pad(other);
    game.pad(pad(vec![gilrs::Button::East], Some(gilrs::Button::East)));
    game.pad(PadEvent { connected: false, number: 8, ..pad(Vec::new(), None) });
    assert_eq!(driven(game).watched_by(0), 1);
    let rounds = |game: &mut Game| driven(game).splitscreen.as_mut().unwrap().rounds.take().unwrap();
    let mut played = rounds(game);
    (1..players).for_each(|player| played.finish(player, 21_534 - 1_207 * player as u32));
    driven(game).splitscreen.as_mut().unwrap().rounds = Some(played);
    drive(game, 30);
    keep("rounds-watching");
    for _ in 0..60 {
        if !game.is_driving() {
            break;
        }
        game.draw(texture, SIZE, 1.0);
    }
    assert!(!game.is_driving(), "the round ends with its countdown");
    game.draw(texture, SIZE, 1.0);
    keep("rounds-points");
    for _ in 0..6 {
        game.draw(texture, SIZE, 1.0);
    }
    assert!(game.is_driving(), "the next round starts");
    drive(game, 60);
    keep("rounds-next");
    let mut played = rounds(game);
    assert_eq!(played.players[players - 1].points, 10);
    played.players[1].points = 60;
    (0..players).for_each(|player| played.give_up(player));
    driven(game).splitscreen.as_mut().unwrap().rounds = Some(played);
    for _ in 0..9 {
        game.draw(texture, SIZE, 1.0);
    }
    keep("rounds-winner");

    // A cup takes the points along to the next track.
    let mut points = vec![20; players];
    points[..2].copy_from_slice(&[100, 95]);
    game.hotseat_page.settings = MatchSettings::new(Mode::Cup);
    driven(game)
        .begin_splitscreen(MatchSettings::new(Mode::Cup), Standings { points: points.clone(), tracks: 0 });
    drive(game, 120);
    let mut played = rounds(game);
    played.played = 4;
    played.finish(1, 21_534);
    (0..players).for_each(|player| played.give_up(player));
    driven(game).splitscreen.as_mut().unwrap().rounds = Some(played);
    for _ in 0..6 {
        game.draw(texture, SIZE, 1.0);
    }
    keep("cup-finalists");
    for _ in 0..3 {
        if matches!(game.screen, Screen::Driving(_)) {
            game.draw(texture, SIZE, 1.0);
        }
    }
    while matches!(game.screen, Screen::Loading(_)) {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(texture, SIZE, 0.0);
    }
    points[1] = 100;
    let played = rounds(game);
    assert_eq!((played.standings().points, played.played), (points, 0));

    driven(game).begin_splitscreen(MatchSettings::new(Mode::Laps), Standings::new(players));
    drive(game, 150);
    game.command(Command::Pause);
    game.draw(texture, SIZE, 1.0);
    keep("laps-pause");
    game.command(Command::Back);

    // Before the first checkpoint a respawn leads back to the start, and is not giving up.
    let second = |game: &mut Game| {
        let race = &driven(game).drivers().nth(1).unwrap().race;
        (glam::Vec3::from(race.frame().position()), race.race_ms())
    };
    driven(game).choose_driver(1);
    let (start, _) = second(game);
    game.hold_key(KeyCode::ArrowUp, true);
    drive(game, 150);
    let (far, driven_ms) = second(game);
    game.hold_key(KeyCode::ArrowUp, false);
    driven(game).choose_driver(1);
    driven(game).respawn();
    drive(game, 90);
    let (back, later_ms) = second(game);
    assert!(start.distance(far) > 10.0 && start.distance(back) < 3.0, "{start} {far} {back}");
    let played = driven(game).splitscreen.as_ref().unwrap().rounds.as_ref().unwrap();
    assert!(later_ms > driven_ms && !played.players[1].gave_up);

    let mut played = rounds(game);
    (0..players).for_each(|player| played.give_up(player));
    driven(game).splitscreen.as_mut().unwrap().rounds = Some(played);
    for _ in 0..7 {
        game.draw(texture, SIZE, 1.0);
    }
    keep("laps-podium");
    for _ in 0..5 {
        game.draw(texture, SIZE, 1.0);
    }
    keep("laps-result");

    // A warm-up comes before the match, and nothing from it stays.
    let warm = MatchSettings::new(Mode::Rounds)
        .with(Key::WarmUps, Value::Number(2))
        .with(Key::WarmUpDuration, Value::Number(8));
    driven(game).begin_splitscreen(warm, Standings::new(players));
    drive(game, 60);
    keep("warm-up-begins");
    drive(game, 200);
    keep("warm-up");
    for _ in 0..2 {
        assert!(driven(game).splitscreen.as_ref().unwrap().is_warm_up());
        driven(game).splitscreen.as_mut().unwrap().wait(11.0, false);
    }
    assert!(!driven(game).splitscreen.as_ref().unwrap().is_warm_up());

    // In Platform the fewest respawns win, and before the first checkpoint a respawn is a new try.
    driven(game).begin_splitscreen(MatchSettings::new(Mode::Platform), Standings::new(players));
    game.hold_key(KeyCode::ArrowUp, true);
    drive(game, 240);
    game.hold_key(KeyCode::ArrowUp, false);
    driven(game).choose_driver(0);
    driven(game).respawn();
    assert_eq!((second(game).1 > 0, driven(game).driver().race.race_ms() < 0), (true, true));
    for (number, driver) in driven(game).drivers_mut().enumerate() {
        driver.race.pretend_respawns([7, 2, 12, 4][number]);
    }
    drive(game, 5);
    keep("platform-drive");
    driven(game).splitscreen.as_mut().unwrap().wait(296.0, false);
    for name in ["platform-winner", "platform-podium", "platform-result"] {
        for _ in 0..4 {
            game.draw(texture, SIZE, 1.0);
        }
        keep(name);
    }
}

/// Follow the camera around the podium of the map in `GEARBOX_MAP`, with its pictures in `GEARBOX_PICTURES`.
#[test]
#[ignore = "requires a local Trackmania installation, a GPU and a map with a podium"]
fn a_match_ends_on_the_podium() {
    let install = Install::locate(None).unwrap();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let gpu = Gpu::new(&instance, None).unwrap();
    let texture = canvas(&gpu, SIZE);
    let map = std::env::var_os("GEARBOX_MAP").expect("GEARBOX_MAP");
    let pictures = std::env::var_os("GEARBOX_PICTURES").expect("GEARBOX_PICTURES");
    let mut game = Game::new(gpu.clone(), &install, settings());
    game.hotseat_page.open(MatchKind::Splitscreen, None);
    game.hotseat_page.players = 2;
    game.hotseat_page.add(Path::new(&map));
    game.screen = Screen::Hotseat;
    game.command(Command::Menu);
    while matches!(game.screen, Screen::Loading(_)) {
        thread::sleep(std::time::Duration::from_millis(5));
        game.draw(&texture, SIZE, 0.0);
    }
    let Screen::Driving(world) = &mut game.screen else { panic!("the match is gone") };
    world.splitscreen.as_mut().unwrap().wait(300.0, false);
    let shows_podium = |game: &Game| matches!(&game.screen, Screen::Driving(world) if world.is_on_podium());
    let mut waited = 0;
    while !shows_podium(&game) {
        assert!(waited < 100, "the match has no podium");
        game.draw(&texture, SIZE, 0.1);
        waited += 1;
    }
    for second in 0..6 {
        game.draw(&texture, SIZE, if second == 0 { 0.0 } else { 1.0 });
        // The letters of a new page show from the next picture on.
        game.draw(&texture, SIZE, 0.0);
        let path = Path::new(&pictures).join(format!("podium-{second}.png"));
        picture(&gpu, &texture).save(path).unwrap();
    }
}
