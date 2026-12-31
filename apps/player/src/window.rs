use gearbox_platform::time::Instant;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use gearbox_packs::install::Game as Install;
use gearbox_render::renderer::{COLOR, Gpu};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopBuilder};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::controller::{self, PadEvent};
use crate::game::{Game, Request};
use crate::hud;
use crate::settings::Settings;
use crate::touch::Phase;

/// How long the cursor stays over the race once the mouse rests.
const CURSOR_SHOWN: Duration = Duration::from_secs(3);

pub fn run(mut event_loop: EventLoopBuilder<PadEvent>, install: Install, map: Option<PathBuf>) -> Result<()> {
    let mut player = Player { install, map, open: None, failure: None };
    let event_loop = event_loop.build()?;
    let proxy = event_loop.create_proxy();
    controller::listen(move |event| proxy.send_event(event).is_ok());
    event_loop.run_app(&mut player)?;
    player.failure.map_or(Ok(()), Err)
}

struct Player {
    install: Install,
    map: Option<PathBuf>,
    open: Option<Open>,
    failure: Option<anyhow::Error>,
}

struct Open {
    window: Arc<Window>,
    instance: wgpu::Instance,
    /// Nothing while an app isn't on the screen.
    surface: Option<wgpu::Surface<'static>>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    game: Game,
    drawn: Instant,
    focused: bool,
    /// When the next picture may be drawn, where the settings limit how many there are.
    next_picture: Instant,
    /// Whether the keyboard on the screen came for a text.
    shows_keyboard: bool,
    mouse: [f32; 2],
    mouse_moved: Instant,
}

impl Open {
    fn new(event_loop: &ActiveEventLoop, install: &Install) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title("Gearbox Player")
            .with_inner_size(LogicalSize::new(1280.0, 720.0));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let display = Box::new(event_loop.owned_display_handle());
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(display));
        let surface = instance.create_surface(window.clone())?;
        let gpu = Gpu::new(&instance, Some(&surface))?;
        gearbox_platform::log!("gpu: {}", gpu.adapter);
        let PhysicalSize { width, height } = window.inner_size();
        let settings = Settings::load();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: COLOR,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: width.max(1),
            height: height.max(1),
            desired_maximum_frame_latency: 1,
            present_mode: present_mode(&settings),
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![hud::FORMAT],
        };
        surface.configure(&gpu.device, &config);
        let mut game = Game::new(gpu.clone(), install, settings);
        game.open_plugins();
        if cfg!(target_os = "android") {
            game.expect_fingers();
        }
        let now = Instant::now();
        Ok(Self {
            window,
            instance,
            surface: Some(surface),
            config,
            gpu,
            game,
            drawn: now,
            focused: true,
            next_picture: now,
            shows_keyboard: false,
            mouse: [0.0; 2],
            mouse_moved: now,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        (self.config.width, self.config.height) = (width, height);
        self.configure();
    }

    fn configure(&self) {
        if let Some(surface) = &self.surface {
            surface.configure(&self.gpu.device, &self.config);
        }
    }

    /// Draw onto the screen again, after an app came back to it.
    fn come_back(&mut self) -> Result<()> {
        if self.surface.is_none() {
            self.surface = Some(self.instance.create_surface(self.window.clone())?);
            let size = self.window.inner_size();
            self.resize(size.width, size.height);
        }
        self.window.request_redraw();
        Ok(())
    }

    fn draw(&mut self) {
        use wgpu::CurrentSurfaceTexture as Current;
        let present_mode = present_mode(&self.game.settings);
        if self.config.present_mode != present_mode {
            self.config.present_mode = present_mode;
            self.configure();
        }
        let Some(surface) = &self.surface else { return };
        let texture = match surface.get_current_texture() {
            Current::Success(texture) | Current::Suboptimal(texture) => texture,
            Current::Outdated | Current::Lost => {
                self.configure();
                return self.window.request_redraw();
            }
            Current::Timeout | Current::Occluded | Current::Validation => {
                return self.window.request_redraw();
            }
        };
        let seconds = self.drawn.elapsed().as_secs_f32();
        self.drawn = Instant::now();
        self.game.draw(&texture.texture, [self.config.width, self.config.height], seconds);
        let is_pointing = self.mouse_moved.elapsed() < CURSOR_SHOWN;
        let shows_overlay = self.game.shows_overlay();
        self.window.set_cursor_visible(is_pointing || shows_overlay || !self.game.is_driving());
        self.window.pre_present_notify();
        self.gpu.queue.present(texture);
        self.wait_for_next_picture();
        if self.game.is_animating() {
            self.window.request_redraw();
        }
    }

    /// What the player does meanwhile is still in the next picture.
    fn wait_for_next_picture(&mut self) {
        let now = Instant::now();
        let Some(seconds) = self.game.settings.least_frame_seconds() else {
            self.next_picture = now;
            return;
        };
        self.next_picture = (self.next_picture + Duration::from_secs_f32(seconds)).max(now);
        std::thread::sleep(self.next_picture - now);
    }

    fn toggle_fullscreen(&mut self) {
        let next = self.window.fullscreen().is_none().then_some(Fullscreen::Borderless(None));
        self.game.set_full_screen(next.is_some());
        self.window.set_fullscreen(next);
    }

    /// Do what the game asks for, and return whether to keep running.
    fn serve(&mut self, event_loop: &ActiveEventLoop, request: Option<Request>) -> bool {
        if request == Some(Request::ToggleFullScreen) {
            self.toggle_fullscreen();
        }
        if request == Some(Request::Minimize) {
            self.window.set_minimized(true);
        }
        if request == Some(Request::ShowKeyboard) {
            self.show_keyboard(event_loop, true);
        }
        request != Some(Request::Quit)
    }

    /// Let fingers go on with what they started, and return whether to keep running.
    fn follow_touch(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let request = self.game.follow_touch();
        let wants_text = self.game.touch.is_used && self.game.wants_text();
        if self.shows_keyboard != wants_text {
            self.show_keyboard(event_loop, wants_text);
        }
        self.shows_keyboard = wants_text;
        self.serve(event_loop, request)
    }

    /// Only phones have a keyboard on their screen.
    fn show_keyboard(&self, _event_loop: &ActiveEventLoop, _is_shown: bool) {
        #[cfg(target_os = "android")]
        crate::android::show_keyboard(_event_loop, _is_shown);
    }

    fn follow_finger(&mut self, event_loop: &ActiveEventLoop, touch: &winit::event::Touch) -> bool {
        let phase = match touch.phase {
            TouchPhase::Started => Phase::Down,
            TouchPhase::Moved => Phase::Moved,
            TouchPhase::Ended => Phase::Up,
            TouchPhase::Cancelled => Phase::Lost,
        };
        let pixel = [touch.location.x as f32, touch.location.y as f32];
        let request = self.game.follow_finger(touch.id, phase, pixel);
        self.serve(event_loop, request)
    }

    /// Handle a key, and return whether to keep running.
    fn key(&mut self, event_loop: &ActiveEventLoop, event: &KeyEvent) -> bool {
        let pressed = event.state == ElementState::Pressed;
        let key = match (event.physical_key, &event.logical_key) {
            // The gesture that goes back closes what Escape does.
            (_, Key::Named(NamedKey::BrowserBack)) if self.game.shows_overlay() => KeyCode::F3,
            (_, Key::Named(NamedKey::BrowserBack)) => KeyCode::Escape,
            (PhysicalKey::Code(key), _) => key,
            _ => return true,
        };
        let text = event.text.as_deref().unwrap_or_default();
        let request = self.game.press_key(key, pressed, event.repeat, text);
        self.serve(event_loop, request)
    }
}

fn present_mode(settings: &Settings) -> wgpu::PresentMode {
    if settings.vertical_sync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync }
}

impl ApplicationHandler<PadEvent> for Player {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: PadEvent) {
        let Some(open) = self.open.as_mut().filter(|open| open.focused) else { return };
        let request = open.game.pad(event);
        if !open.serve(event_loop, request) {
            return event_loop.exit();
        }
        open.window.request_redraw();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(open) = &mut self.open {
            if let Err(error) = open.come_back() {
                self.failure = Some(error);
                event_loop.exit();
            }
            return;
        }
        match Open::new(event_loop, &self.install).context("opening the window") {
            Ok(mut open) => {
                if let Some(map) = self.map.take() {
                    open.game.load(&map);
                }
                open.window.request_redraw();
                self.open = Some(open);
            }
            Err(error) => {
                self.failure = Some(error);
                event_loop.exit();
            }
        }
    }

    /// The system takes away what an app draws on when it leaves the screen.
    fn suspended(&mut self, _: &ActiveEventLoop) {
        if let Some(open) = &mut self.open {
            open.surface = None;
            open.game.set_focused(false);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(open) = &mut self.open else { return };
        match event {
            WindowEvent::CloseRequested => return event_loop.exit(),
            WindowEvent::RedrawRequested => {
                let goes_on = open.follow_touch(event_loop);
                open.draw();
                if !goes_on || open.game.is_leaving {
                    event_loop.exit();
                }
                if std::mem::take(&mut open.game.toggles_full_screen) {
                    open.toggle_fullscreen();
                }
                return;
            }
            WindowEvent::Resized(size) => open.resize(size.width, size.height),
            // Key releases go to the other window.
            WindowEvent::Focused(focused) => {
                #[cfg(target_os = "android")]
                crate::android::hide_bars(event_loop);
                open.focused = focused;
                open.game.set_focused(focused);
            }
            WindowEvent::CursorMoved { position, .. } => {
                open.mouse = [position.x as f32, position.y as f32];
                open.mouse_moved = Instant::now();
                open.game.move_mouse(open.mouse);
            }
            WindowEvent::CursorLeft { .. } => open.game.forget_mouse(),
            WindowEvent::MouseInput { state, button, .. } => {
                let number = match button {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                    _ => return,
                };
                let request = open.game.press_mouse(number, state == ElementState::Pressed, open.mouse);
                if !open.serve(event_loop, request) {
                    return event_loop.exit();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let up = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => lines,
                    MouseScrollDelta::PixelDelta(pixels) => pixels.y as f32,
                };
                open.game.turn_wheel(up);
            }
            WindowEvent::Touch(touch) => {
                if !open.follow_finger(event_loop, &touch) {
                    return event_loop.exit();
                }
            }
            WindowEvent::DroppedFile(map) => open.game.load(&map),
            WindowEvent::KeyboardInput { event, .. } => {
                if !open.key(event_loop, &event) {
                    return event_loop.exit();
                }
            }
            _ => return,
        }
        open.window.request_redraw();
    }
}

pub fn parse(arguments: impl Iterator<Item = String>) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
    let (mut game, mut map) = (None, None);
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        if argument == "--game" {
            game = Some(arguments.next().context("--game needs a folder")?.into());
            continue;
        }
        ensure!(!argument.starts_with('-') && map.is_none(), "unexpected argument {argument}");
        map = Some(argument.into());
    }
    Ok((game, map))
}
