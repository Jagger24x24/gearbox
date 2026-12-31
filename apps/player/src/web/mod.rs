//! The player in a browser. It runs in a worker, which the page tells what the user does.

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};

use anyhow::{Context, Result};
// Only linked, for the library that draws the windows of plugins.
use gearbox_browser_c as _;
use gearbox_packs::install::Game as Install;
use gearbox_platform::time::{Duration, Instant, UNIX_EPOCH};
use gearbox_platform::{fs, page, thread};
use gearbox_render::renderer::{COLOR, Gpu};
use serde::Deserialize;
use wasm_bindgen::prelude::*;
use web_sys::OffscreenCanvas;
use winit::keyboard::KeyCode;

use crate::controller::Pads;
use crate::game::{Game, Request};
use crate::hud;
use crate::settings::Settings;

/// The server's files are laid out as on a computer with the game, with the assets in place of its packs.
const PACKS: &str = "/drive_c/Trackmania/Packs";
const ASSETS: &str = "/assets";
/// Maps that were dropped onto the page.
const DROPPED: &str = "/Downloads";
/// How many pictures the graphics card may still be drawing when the next one starts. More would only
/// wait in line, and show what the player did later.
const UNFINISHED: u32 = 1;
/// A canvas can't have the renderer's own format, but takes copies of it.
const CANVAS: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// A file that the server has.
#[derive(Deserialize)]
struct ServerFile {
    path: String,
    address: String,
    size: u64,
    /// In seconds since 1970.
    modified: u64,
}

/// Every worker but the first does what the others ask for.
#[wasm_bindgen]
pub fn work() {
    report_panics();
    thread::work();
}

/// Put back a file from an earlier visit. Call this before [`Player::open`].
#[wasm_bindgen]
pub fn bring_back(path: &str, content: &[u8]) {
    fs::bring_back(path, content);
}

#[wasm_bindgen]
pub struct Player {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    picture: wgpu::Texture,
    gpu: Gpu,
    game: Game,
    pads: Pads,
    drawn: Instant,
    needs_drawing: bool,
    /// The pictures that the graphics card is still drawing.
    unfinished: Arc<AtomicU32>,
    mouse: [f32; 2],
}

#[wasm_bindgen]
impl Player {
    pub async fn open(
        canvas: OffscreenCanvas,
        width: u32,
        height: u32,
        files: String,
    ) -> Result<Player, JsError> {
        report_panics();
        Self::start(canvas, [width.max(1), height.max(1)], &files).await.map_err(shown)
    }

    async fn start(canvas: OffscreenCanvas, [width, height]: [u32; 2], files: &str) -> Result<Self> {
        fs::add_assets(PACKS, ASSETS);
        for file in serde_json::from_str::<Vec<ServerFile>>(files).context("the server's list of files")? {
            let modified = UNIX_EPOCH + Duration::from_secs(file.modified);
            fs::add_from_server(file.path, &file.address, file.size, modified);
        }
        let install = Install::locate(Some(Path::new(PACKS)))?;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance.create_surface(wgpu::SurfaceTarget::OffscreenCanvas(canvas))?;
        let gpu = Gpu::open(&instance, Some(&surface)).await?;
        // Otherwise the picture would only miss what went wrong.
        gpu.device.on_uncaptured_error(Arc::new(|error| gearbox_platform::log!("graphics: {error}")));
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: CANVAS,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            desired_maximum_frame_latency: 1,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: Vec::new(),
        };
        surface.configure(&gpu.device, &config);
        let mut game = Game::new(gpu.clone(), &install, Settings::load());
        game.open_plugins();
        Ok(Self {
            picture: picture(&gpu, [width, height]),
            surface,
            config,
            gpu,
            game,
            pads: Pads::default(),
            drawn: Instant::now(),
            needs_drawing: true,
            unfinished: Arc::default(),
            mouse: [0.0; 2],
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        (self.config.width, self.config.height) = (width, height);
        self.surface.configure(&self.gpu.device, &self.config);
        self.picture = picture(&self.gpu, [width, height]);
        self.needs_drawing = true;
    }

    /// Draw if anything can have changed. The page calls this for every picture of the screen.
    pub fn draw(&mut self) {
        use wgpu::CurrentSurfaceTexture as Current;
        if !self.needs_drawing && !self.game.is_animating() {
            return;
        }
        // A page can only leave out pictures of the screen, which come a little early at times.
        let least_seconds = self.game.settings.least_frame_seconds().unwrap_or_default();
        if self.drawn.elapsed().as_secs_f32() < 0.9 * least_seconds {
            return;
        }
        if self.unfinished.load(Ordering::Relaxed) > UNFINISHED {
            return;
        }
        let (Current::Success(canvas) | Current::Suboptimal(canvas)) = self.surface.get_current_texture()
        else {
            return;
        };
        self.needs_drawing = false;
        let seconds = self.drawn.elapsed().as_secs_f32();
        self.drawn = Instant::now();
        self.game.draw(&self.picture, [self.config.width, self.config.height], seconds);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(
            self.picture.as_image_copy(),
            canvas.texture.as_image_copy(),
            self.picture.size(),
        );
        self.gpu.queue.submit([encoder.finish()]);
        self.gpu.queue.present(canvas);
        self.unfinished.fetch_add(1, Ordering::Relaxed);
        let unfinished = self.unfinished.clone();
        self.gpu.queue.on_submitted_work_done(move || {
            unfinished.fetch_sub(1, Ordering::Relaxed);
        });
        if std::mem::take(&mut self.game.is_leaving) {
            page::send("quit", &[]);
        }
        if std::mem::take(&mut self.game.toggles_full_screen) {
            self.serve(Some(Request::ToggleFullScreen));
        }
    }

    /// Whether a cursor that rests should disappear.
    pub fn hides_cursor(&mut self) -> bool {
        self.game.is_driving() && !self.game.shows_overlay()
    }

    /// Handle a key by its name in browsers, and return whether the player uses it.
    pub fn key(&mut self, name: &str, pressed: bool, repeats: bool, text: &str) -> bool {
        let name = serde_json::Value::from(name);
        let Ok(key) = serde_json::from_value::<KeyCode>(name) else { return false };
        // Names of keys, such as "Enter", come in place of text.
        let text = if text.chars().count() == 1 { text } else { "" };
        let request = self.game.press_key(key, pressed, repeats, text);
        self.serve(request);
        true
    }

    pub fn point(&mut self, right: f32, down: f32) {
        self.mouse = [right, down];
        self.game.move_mouse(self.mouse);
        self.needs_drawing = true;
    }

    /// The mouse left the page.
    pub fn leave(&mut self) {
        self.game.forget_mouse();
        self.needs_drawing = true;
    }

    /// Press or release the left, right or middle button, by its number from 0.
    pub fn press(&mut self, button: i32, is_down: bool) {
        let request = self.game.press_mouse(button, is_down, self.mouse);
        self.serve(request);
    }

    pub fn scroll(&mut self, lines: f32) {
        self.game.turn_wheel(lines);
        self.needs_drawing = true;
    }

    pub fn focus(&mut self, focused: bool) {
        self.game.set_focused(focused);
        self.needs_drawing = true;
    }

    /// Read a controller: its number, whether Sony made it, how far its buttons are pressed, and its left
    /// stick to the right and down.
    pub fn pad(&mut self, number: usize, is_sony: bool, buttons: &[f32], right: f32, down: f32) {
        for event in self.pads.read(number, is_sony, buttons, [right, -down]) {
            let request = self.game.pad(event);
            self.serve(request);
        }
    }

    pub fn unplug_pad(&mut self, number: usize) {
        if let Some(event) = self.pads.unplug(number) {
            let request = self.game.pad(event);
            self.serve(request);
        }
    }

    /// Drive a map that was dropped onto the page.
    pub fn drop_map(&mut self, name: &str, content: &[u8]) {
        let file = Path::new(DROPPED).join(name);
        // Files in memory take any content.
        _ = fs::write(&file, content);
        self.load(&file);
    }

    /// Drive one of the server's maps.
    pub fn load_map(&mut self, path: &str) {
        self.load(Path::new(path));
    }

    fn load(&mut self, map: &Path) {
        self.game.load(map);
        self.needs_drawing = true;
    }

    fn serve(&mut self, request: Option<Request>) {
        self.needs_drawing = true;
        match request {
            Some(Request::ToggleFullScreen) => page::send("fullscreen", &[]),
            Some(Request::Quit) => page::send("quit", &[]),
            Some(Request::Minimize | Request::ShowKeyboard) | None => {}
        }
    }

    pub fn set_full_screen(&mut self, is_full: bool) {
        self.game.set_full_screen(is_full);
        self.needs_drawing = true;
    }
}

/// Tell the page what went wrong, as every later call only fails because of it.
fn report_panics() {
    static REPORTING: Once = Once::new();
    REPORTING.call_once(|| {
        std::panic::set_hook(Box::new(|panic| {
            console_error_panic_hook::hook(panic);
            page::send("failed", &[("text", panic.payload_as_str().unwrap_or("unknown error").into())]);
        }));
    });
}

fn shown(error: anyhow::Error) -> JsError {
    JsError::new(&format!("{error:#}"))
}

fn picture(gpu: &Gpu, [width, height]: [u32; 2]) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("picture"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[hud::FORMAT],
        texture_binding_view_dimension: None,
    })
}
