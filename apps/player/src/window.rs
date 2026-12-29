use gearbox_platform::time::Instant;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use gearbox_packs::install::Game as Install;
use gearbox_render::renderer::{COLOR, Gpu};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::PhysicalKey;
use winit::window::{Fullscreen, Window, WindowId};

use crate::controller::{self, PadEvent};
use crate::game::{Game, Request};
use crate::hud;
use crate::settings::Settings;

/// How long the cursor stays over the race once the mouse rests.
const CURSOR_SHOWN: Duration = Duration::from_secs(3);

pub fn run(install: Install, map: Option<PathBuf>) -> Result<()> {
    let mut player = Player { install, map, open: None, failure: None };
    let event_loop = EventLoop::with_user_event().build()?;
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
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    game: Game,
    drawn: Instant,
    focused: bool,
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
        let size = window.inner_size();
        let settings = Settings::load();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: COLOR,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            desired_maximum_frame_latency: 1,
            present_mode: present_mode(&settings),
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![hud::FORMAT],
        };
        surface.configure(&gpu.device, &config);
        let mut game = Game::new(gpu.clone(), install, settings);
        game.open_plugins();
        let now = Instant::now();
        Ok(Self {
            window,
            surface,
            config,
            gpu,
            game,
            drawn: now,
            focused: true,
            mouse: [0.0; 2],
            mouse_moved: now,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        (self.config.width, self.config.height) = (width, height);
        self.surface.configure(&self.gpu.device, &self.config);
    }

    fn draw(&mut self) {
        use wgpu::CurrentSurfaceTexture as Current;
        let present_mode = present_mode(&self.game.settings);
        if self.config.present_mode != present_mode {
            self.config.present_mode = present_mode;
            self.surface.configure(&self.gpu.device, &self.config);
        }
        let texture = match self.surface.get_current_texture() {
            Current::Success(texture) | Current::Suboptimal(texture) => texture,
            Current::Outdated | Current::Lost => {
                self.surface.configure(&self.gpu.device, &self.config);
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
        if self.game.is_animating() {
            self.window.request_redraw();
        }
    }

    fn toggle_fullscreen(&mut self) {
        let next = self.window.fullscreen().is_none().then_some(Fullscreen::Borderless(None));
        self.game.set_full_screen(next.is_some());
        self.window.set_fullscreen(next);
    }

    /// Do what the game asks for, and return whether to keep running.
    fn serve(&mut self, request: Option<Request>) -> bool {
        if request == Some(Request::ToggleFullScreen) {
            self.toggle_fullscreen();
        }
        if request == Some(Request::Minimize) {
            self.window.set_minimized(true);
        }
        request != Some(Request::Quit)
    }

    /// Handle a key, and return whether to keep running.
    fn key(&mut self, event: &KeyEvent) -> bool {
        let PhysicalKey::Code(key) = event.physical_key else { return true };
        let pressed = event.state == ElementState::Pressed;
        let text = event.text.as_deref().unwrap_or_default();
        let request = self.game.press_key(key, pressed, event.repeat, text);
        self.serve(request)
    }
}

fn present_mode(settings: &Settings) -> wgpu::PresentMode {
    if settings.vertical_sync { wgpu::PresentMode::AutoVsync } else { wgpu::PresentMode::AutoNoVsync }
}

impl ApplicationHandler<PadEvent> for Player {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: PadEvent) {
        let Some(open) = self.open.as_mut().filter(|open| open.focused) else { return };
        let request = open.game.pad(event);
        if !open.serve(request) {
            return event_loop.exit();
        }
        open.window.request_redraw();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.open.is_some() {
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

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(open) = &mut self.open else { return };
        match event {
            WindowEvent::CloseRequested => return event_loop.exit(),
            WindowEvent::RedrawRequested => {
                open.draw();
                if open.game.is_leaving {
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
                if !open.serve(request) {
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
            WindowEvent::DroppedFile(map) => open.game.load(&map),
            WindowEvent::KeyboardInput { event, .. } => {
                if !open.key(&event) {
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
