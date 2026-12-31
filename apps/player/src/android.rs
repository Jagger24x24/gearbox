//! The player as an app for Android, which `apps/player/android/build.sh` makes.

use std::path::Path;
use std::sync::OnceLock;

use anyhow::Result;
use gearbox_packs::install::Game;
use gearbox_platform::{dirs, log};
use jni::objects::{JObject, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::android::activity::{AndroidApp, WindowManagerFlags};
use winit::platform::android::{ActiveEventLoopExtAndroid, EventLoopBuilderExtAndroid};

use crate::window;

/// Where `gearbox android copy` puts the game's files, in the app's own folder.
const PACKS: &str = "drive_c/Trackmania/Packs";
const NO_GAME: &str = "Copy the game to this phone first: gearbox android copy";

static APP: OnceLock<AndroidApp> = OnceLock::new();

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    _ = APP.set(app.clone());
    if let Err(error) = run(&app) {
        log!("{error:#}");
        let text = if error.is::<NoGame>() { NO_GAME.into() } else { format!("{error:#}") };
        with_activity(&app, move |env, activity| show_toast(env, activity, &text));
    }
    // What is left in memory of this start would only disturb the next one.
    std::thread::sleep(std::time::Duration::from_secs(4));
    std::process::exit(0);
}

#[derive(Debug)]
struct NoGame;

impl std::fmt::Display for NoGame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str(NO_GAME)
    }
}

impl std::error::Error for NoGame {}

fn run(app: &AndroidApp) -> Result<()> {
    let folder = app.external_data_path().or_else(|| app.internal_data_path()).ok_or(NoGame)?;
    let packs = folder.join(PACKS);
    dirs::set_home(folder);
    let game = open(&packs)?;
    app.set_window_flags(
        WindowManagerFlags::FULLSCREEN | WindowManagerFlags::KEEP_SCREEN_ON,
        WindowManagerFlags::empty(),
    );
    let mut event_loop = EventLoop::with_user_event();
    event_loop.with_android_app(app.clone());
    window::run(event_loop, game, None)
}

fn open(packs: &Path) -> Result<Game> {
    Game::locate(Some(packs)).map_err(|error| {
        log!("{error:#}");
        NoGame.into()
    })
}

pub fn show_keyboard(event_loop: &ActiveEventLoop, is_shown: bool) {
    let app = event_loop.android_app();
    if is_shown { app.show_soft_input(false) } else { app.hide_soft_input(false) }
}

/// Take the whole screen. The system's bars come back for a moment with a swipe from the edge.
pub fn hide_bars(event_loop: &ActiveEventLoop) {
    with_activity(event_loop.android_app(), |env, activity| {
        const SYSTEM_BARS: i32 = 0b111;
        const BACK_WITH_A_SWIPE: i32 = 2;
        let window =
            env.call_method(activity, jni_str!("getWindow"), jni_sig!("()Landroid/view/Window;"), &[])?;
        let controller = env
            .call_method(
                window.l()?,
                jni_str!("getInsetsController"),
                jni_sig!("()Landroid/view/WindowInsetsController;"),
                &[],
            )?
            .l()?;
        let bars = [JValue::Int(SYSTEM_BARS)];
        env.call_method(&controller, jni_str!("hide"), jni_sig!("(I)V"), &bars)?;
        let behavior = [JValue::Int(BACK_WITH_A_SWIPE)];
        env.call_method(&controller, jni_str!("setSystemBarsBehavior"), jni_sig!("(I)V"), &behavior)?;
        Ok(())
    });
}

/// The number of the maker of a controller, or nothing once it is gone.
pub fn controller_maker(device: i32) -> Option<u16> {
    let app = APP.get()?;
    // SAFETY: the pointer comes from the app, which lives for as long as this process.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let maker = vm.attach_current_thread(|env| {
        let known = env
            .call_static_method(
                jni_str!("android/view/InputDevice"),
                jni_str!("getDevice"),
                jni_sig!("(I)Landroid/view/InputDevice;"),
                &[JValue::Int(device)],
            )?
            .l()?;
        if known.is_null() {
            return Ok(None);
        }
        env.call_method(&known, jni_str!("getVendorId"), jni_sig!("()I"), &[])?.i().map(Some)
    });
    maker
        .inspect_err(|error: &jni::errors::Error| log!("controller: {error}"))
        .ok()?
        .map(|maker| maker as u16)
}

/// Call the system's own code, on the thread that alone may change what it shows.
fn with_activity(
    app: &AndroidApp,
    work: impl FnOnce(&mut Env, &JObject) -> jni::errors::Result<()> + Send + 'static,
) {
    let known = app.clone();
    app.run_on_java_main_thread(Box::new(move || {
        // SAFETY: both pointers come from the app, which lives for as long as this process.
        let vm = unsafe { JavaVM::from_raw(known.vm_as_ptr().cast()) };
        let done = vm.attach_current_thread(|env| {
            let activity = unsafe { JObject::from_raw(env, known.activity_as_ptr().cast()) };
            work(env, &activity)
        });
        if let Err(error) = done {
            log!("android: {error}");
        }
    }));
}

/// Show a short text over the screen.
fn show_toast(env: &mut Env, activity: &JObject, text: &str) -> jni::errors::Result<()> {
    const LONG: i32 = 1;
    let text = env.new_string(text)?;
    let toast = env.call_static_method(
        jni_str!("android/widget/Toast"),
        jni_str!("makeText"),
        jni_sig!("(Landroid/content/Context;Ljava/lang/CharSequence;I)Landroid/widget/Toast;"),
        &[JValue::Object(activity), JValue::Object(&text), JValue::Int(LONG)],
    )?;
    env.call_method(toast.l()?, jni_str!("show"), jni_sig!("()V"), &[]).map(drop)
}
