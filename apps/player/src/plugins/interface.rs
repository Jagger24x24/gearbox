//! Openplanet's `UI` functions: windows, drawn by the same library as there.

// The names in the library's patterns are its own.
#![allow(non_upper_case_globals)]

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::ops::Range;
use std::ptr::{null, null_mut};
use std::rc::Rc;

use anyhow::{Context, Result, bail, ensure};
use gearbox_script::{Call, Native, Value};
use imgui_sys::*;
use winit::keyboard::KeyCode;

use super::painter::{PICTURE, Painter, Vertex, WINDOWS};

pub const FONT_SIZE: f32 = 16.0;
/// How many units high the screen is for fingers, however many pixels it has.
const TOUCHED_HEIGHT: f32 = 620.0;
/// Rows that are high enough for a finger.
const TOUCHED_PADDING: f32 = 8.0;
const TOUCHED_SCROLL_BAR: f32 = 22.0;
/// Text, accents, the Cyrillic letters, signs and the icons.
static LETTERS: [ImWchar; 15] = [
    0x20, 0x17f, 0x370, 0x3ff, 0x400, 0x4ff, 0x2010, 0x205e, 0x20a0, 0x22ff, 0x25a0, 0x26ff, 0xe000, 0xf8ff,
    0,
];
static ICON_LETTERS: [ImWchar; 3] = [0xe000, 0xf8ff, 0];
const MOST_FONTS: usize = 24;
const LONGEST_INPUT: usize = 16 * 1024;

/// Numbers that Openplanet's newer version of the library has changed.
pub fn number_here(enumeration: &str, name: &str) -> Option<i32> {
    let number = match (enumeration, name) {
        ("UI::Col", name) => return color_number(name),
        ("UI::StyleVar", "ItemSpacing") => ImGuiStyleVar_ItemSpacing,
        ("UI::StyleVar", "ItemInnerSpacing") => ImGuiStyleVar_ItemInnerSpacing,
        ("UI::StyleVar", "IndentSpacing") => ImGuiStyleVar_IndentSpacing,
        ("UI::StyleVar", "CellPadding") => ImGuiStyleVar_CellPadding,
        ("UI::StyleVar", "ScrollbarSize") => ImGuiStyleVar_ScrollbarSize,
        ("UI::StyleVar", "ScrollbarRounding") => ImGuiStyleVar_ScrollbarRounding,
        ("UI::StyleVar", "GrabMinSize") => ImGuiStyleVar_GrabMinSize,
        ("UI::StyleVar", "GrabRounding") => ImGuiStyleVar_GrabRounding,
        ("UI::StyleVar", "TabRounding") => ImGuiStyleVar_TabRounding,
        ("UI::StyleVar", "ButtonTextAlign") => ImGuiStyleVar_ButtonTextAlign,
        ("UI::StyleVar", "SelectableTextAlign") => ImGuiStyleVar_SelectableTextAlign,
        ("UI::WindowFlags", "NoNavInputs") => ImGuiWindowFlags_NoNavInputs,
        ("UI::WindowFlags", "NoNavFocus") => ImGuiWindowFlags_NoNavFocus,
        ("UI::WindowFlags", "UnsavedDocument") => ImGuiWindowFlags_UnsavedDocument,
        ("UI::WindowFlags", "NoDocking") => 0,
        ("UI::WindowFlags", "NoNav") => ImGuiWindowFlags_NoNav,
        ("UI::WindowFlags", "NoInputs") => ImGuiWindowFlags_NoInputs,
        ("UI::TabBarFlags", "DrawSelectedOverline") => 0,
        ("UI::TabBarFlags", "FittingPolicyResizeDown" | "FittingPolicyShrink") => {
            ImGuiTabBarFlags_FittingPolicyResizeDown
        }
        ("UI::TabBarFlags", "FittingPolicyScroll") => ImGuiTabBarFlags_FittingPolicyScroll,
        ("UI::SliderFlags", "AlwaysClamp") => ImGuiSliderFlags_AlwaysClamp,
        ("UI::SliderFlags", "WrapAround") => 0,
        ("UI::InputTextFlags", name) => match name {
            "CharsDecimal" => ImGuiInputTextFlags_CharsDecimal,
            "CharsHexadecimal" => ImGuiInputTextFlags_CharsHexadecimal,
            "CharsScientific" => ImGuiInputTextFlags_CharsScientific,
            "CharsUppercase" => ImGuiInputTextFlags_CharsUppercase,
            "CharsNoBlank" => ImGuiInputTextFlags_CharsNoBlank,
            "AllowTabInput" => ImGuiInputTextFlags_AllowTabInput,
            "EnterReturnsTrue" => ImGuiInputTextFlags_EnterReturnsTrue,
            "CtrlEnterForNewLine" => ImGuiInputTextFlags_CtrlEnterForNewLine,
            "ReadOnly" => ImGuiInputTextFlags_ReadOnly,
            "Password" => ImGuiInputTextFlags_Password,
            "AutoSelectAll" => ImGuiInputTextFlags_AutoSelectAll,
            _ => 0,
        },
        ("UI::ColorEditFlags", "AlphaBar") => ImGuiColorEditFlags_AlphaBar,
        ("UI::ColorEditFlags", "AlphaOpaque" | "AlphaNoBg") => 0,
        ("UI::HoveredFlags", "AllowWhenDisabled") => ImGuiHoveredFlags_AllowWhenDisabled,
        ("UI::HoveredFlags", "ForTooltip" | "Stationary" | "DelayNone") => 0,
        ("UI::HoveredFlags", "DelayShort") => ImGuiHoveredFlags_DelayShort,
        ("UI::HoveredFlags", "DelayNormal") => ImGuiHoveredFlags_DelayNormal,
        ("UI::HoveredFlags", "NoSharedDelay") => ImGuiHoveredFlags_NoSharedDelay,
        _ => return None,
    };
    Some(number as i32)
}

/// The number of a color by the name that Openplanet has for it.
fn color_number(name: &str) -> Option<i32> {
    let name = match name {
        "TabSelected" => "TabActive",
        "TabDimmed" => "TabUnfocused",
        "TabDimmedSelected" => "TabUnfocusedActive",
        "NavCursor" => "NavHighlight",
        name => name,
    };
    (0..ImGuiCol_COUNT as i32).find(|&color| {
        // SAFETY: the library returns the constant name of each color below the count.
        let known = unsafe { CStr::from_ptr(igGetStyleColorName(color)) };
        known.to_bytes() == name.as_bytes()
    })
}

/// What has been opened and has to be closed again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    Window,
    Child,
    Table,
    TabBar,
    TabItem,
    Combo,
    ListBox,
    MainMenuBar,
    MenuBar,
    Menu,
    Popup,
    Tooltip,
    Group,
    Disabled,
    Tree,
    Id,
    StyleColor,
    StyleVar,
    Font,
    ItemWidth,
    WrapPos,
}

impl Open {
    /// Whether it only changes how things look, and may end in any order.
    fn is_style(self) -> bool {
        matches!(self, Self::StyleColor | Self::StyleVar | Self::Font | Self::ItemWidth | Self::WrapPos)
    }

    fn close(self) {
        // SAFETY: each of these ends what is open, which `Interface::open` keeps track of.
        unsafe {
            match self {
                Self::Window => igEnd(),
                Self::Child => igEndChild(),
                Self::Table => igEndTable(),
                Self::TabBar => igEndTabBar(),
                Self::TabItem => igEndTabItem(),
                Self::Combo => igEndCombo(),
                Self::ListBox => igEndListBox(),
                Self::MainMenuBar => igEndMainMenuBar(),
                Self::MenuBar => igEndMenuBar(),
                Self::Menu => igEndMenu(),
                Self::Popup => igEndPopup(),
                Self::Tooltip => igEndTooltip(),
                Self::Group => igEndGroup(),
                Self::Disabled => igEndDisabled(),
                Self::Tree => igTreePop(),
                Self::Id => igPopID(),
                Self::StyleColor => igPopStyleColor(1),
                Self::StyleVar => igPopStyleVar(1),
                Self::Font => igPopFont(),
                Self::ItemWidth => igPopItemWidth(),
                Self::WrapPos => igPopTextWrapPos(),
            }
        }
    }
}

/// A font file in one size.
#[derive(Clone, Copy, PartialEq)]
struct Font {
    file: usize,
    size: f32,
}

pub struct Interface {
    /// Kept in place, since the library reads them whenever it needs more letters.
    files: Vec<Rc<[u8]>>,
    file_names: HashMap<String, usize>,
    icons: Option<Rc<[u8]>>,
    fonts: Vec<Font>,
    has_new_fonts: bool,
    open: Vec<Open>,
    /// The titles of the open table's columns, which are only drawn later.
    columns: Vec<String>,
    pub is_overlay_shown: bool,
    /// Whether fingers use the windows, which makes them larger.
    pub is_touched: bool,
    scale: f32,
    pub notices: Vec<(String, String, [f32; 4], f32)>,
}

fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// A label without the codes that color its parts.
fn label(text: &str) -> CString {
    let plain: String = colored_parts(text).into_iter().map(|(part, _)| part).collect();
    c_text(&plain)
}

/// Color the letters of a label that is among the shapes in a range of corners. The library draws a
/// label in one color, but its letters in order, each with four corners. Return where they start.
///
/// # Safety
/// A frame must be open, and the list must belong to it.
unsafe fn paint(list: *mut ImDrawList, range: Range<usize>, text: &str) -> usize {
    let mut letters = Vec::new();
    for (part, color) in colored_parts(text) {
        for letter in part.chars() {
            // SAFETY: the font of an open frame always has a letter to stand in.
            let glyph = unsafe { &*ImFont_FindGlyph(igGetFont(), letter.into()) };
            // Spaces aren't drawn.
            if glyph.Visible() != 0 {
                letters.push(([glyph.U0, glyph.V0], color));
            }
        }
    }
    // SAFETY: the list has this many corners, and nothing else uses them during the call.
    let corners = unsafe {
        let corners = &(*list).VtxBuffer;
        match corners.Size {
            0 => &mut [],
            count => std::slice::from_raw_parts_mut(corners.Data, count as usize),
        }
    };
    let (start, end) = (range.start, range.end);
    let Some(drawn) = corners.get_mut(range) else { return end };
    let places: Vec<[f32; 2]> = drawn.iter().map(|corner| [corner.uv.x, corner.uv.y]).collect();
    let wanted: Vec<[f32; 2]> = letters.iter().map(|(place, _)| *place).collect();
    let Some((first, count)) = longest_match(&places, &wanted) else { return end };
    for (corners, (_, color)) in drawn[first..].as_chunks_mut::<4>().0.iter_mut().zip(&letters[..count]) {
        let Some(color) = color else { continue };
        let [red, green, blue] = color.map(|part| (part * 255.0).round() as u32);
        for corner in corners {
            corner.col = corner.col & 0xff00_0000 | blue << 16 | green << 8 | red;
        }
    }
    start + first
}

/// Where the most of the wanted letters follow each other, and how many. Their end can be cut off.
fn longest_match(corners: &[[f32; 2]], wanted: &[[f32; 2]]) -> Option<(usize, usize)> {
    let length = |first: usize| {
        let letters = corners[first..].as_chunks::<4>().0.iter().zip(wanted);
        letters.take_while(|(corners, wanted)| corners[0] == **wanted).count()
    };
    // The label comes after the value, so the last one counts.
    (0..corners.len())
        .map(|first| (first, length(first)))
        .filter(|(_, count)| *count > 0)
        .max_by_key(|(_, count)| *count)
}

/// The parts of a text and their colors. `\$f80` starts a color and `\$z` ends it.
pub fn colored_parts(text: &str) -> Vec<(String, Option<[f32; 3]>)> {
    let mut parts = vec![(String::new(), None)];
    let mut rest = text;
    while let Some(start) = rest.find("\\$") {
        parts.last_mut().expect("there is always a part").0.push_str(&rest[..start]);
        rest = &rest[start + 2..];
        let digits: Option<Vec<u32>> =
            rest.get(..3).and_then(|code| code.chars().map(|digit| digit.to_digit(16)).collect());
        if let Some(digits) = digits {
            let color = std::array::from_fn(|place| digits[place] as f32 / 15.0);
            parts.push((String::new(), Some(color)));
            rest = &rest[3..];
        } else if let Some(code) = rest.chars().next() {
            if matches!(code, 'z' | 'g') {
                parts.push((String::new(), None));
            }
            rest = &rest[code.len_utf8()..];
        }
    }
    parts.last_mut().expect("there is always a part").0.push_str(rest);
    parts.retain(|(part, _)| !part.is_empty());
    parts
}

fn im2([x, y]: [f32; 2]) -> ImVec2 {
    ImVec2 { x, y }
}

fn im4([x, y, z, w]: [f32; 4]) -> ImVec4 {
    ImVec4 { x, y, z, w }
}

fn out2(read: unsafe extern "C" fn(*mut ImVec2)) -> Value {
    let mut place = im2([0.0; 2]);
    // SAFETY: the function writes a vector to the valid address, inside of a frame.
    unsafe { read(&mut place) };
    Value::vec2([place.x, place.y])
}

fn size_at(call: &Call, place: usize) -> Result<ImVec2> {
    match call.arguments.get(place) {
        Some(Value::Vector(_, [x, y, ..])) => Ok(im2([*x, *y])),
        Some(_) => Ok(im2([call.number(place)?, call.number(place + 1)?])),
        None => Ok(im2([0.0; 2])),
    }
}

fn number_or(call: &Call, place: usize, other: f32) -> f32 {
    call.number(place).unwrap_or(other)
}

fn whole_or(call: &Call, place: usize, other: i32) -> i32 {
    call.whole(place).map_or(other, |number| number as i32)
}

fn text_or<'a>(call: &'a Call, place: usize, other: &'a str) -> &'a str {
    call.str(place).unwrap_or(other)
}

/// A number's format, unless it could read more than the number.
fn number_format(call: &Call, place: usize, other: &str) -> CString {
    let format = text_or(call, place, other);
    let letters: Vec<char> = format.replace("%%", "").chars().skip_while(|letter| *letter != '%').collect();
    let kind = letters.iter().skip(1).find(|letter| letter.is_alphabetic());
    let is_safe = letters.iter().filter(|letter| **letter == '%').count() <= 1
        && !letters.contains(&'*')
        && kind.is_none_or(
            |kind| if other.ends_with('d') { "dixX".contains(*kind) } else { "feg".contains(*kind) },
        );
    c_text(if is_safe { format } else { other })
}

impl Interface {
    pub fn new(font: Vec<u8>, icons: Option<Vec<u8>>) -> Self {
        // SAFETY: the player makes one context, on the thread that draws, and
        // every other call into the library follows on the same thread.
        unsafe {
            igCreateContext(null_mut());
            let io = &mut *igGetIO();
            io.IniFilename = null();
            io.LogFilename = null();
            io.BackendFlags |= ImGuiBackendFlags_RendererHasVtxOffset as i32;
            io.ConfigWindowsMoveFromTitleBarOnly = false;
        }
        set_style();
        Self {
            files: vec![font.into()],
            file_names: HashMap::new(),
            icons: icons.map(Into::into),
            fonts: vec![Font { file: 0, size: FONT_SIZE }],
            has_new_fonts: true,
            open: Vec::new(),
            columns: Vec::new(),
            is_overlay_shown: false,
            is_touched: false,
            scale: 1.0,
            notices: Vec::new(),
        }
    }

    pub fn font_file(&mut self, name: &str, read: impl FnOnce() -> Option<Vec<u8>>) -> Option<usize> {
        if let Some(file) = self.file_names.get(name) {
            return Some(*file);
        }
        self.files.push(read()?.into());
        self.file_names.insert(name.to_owned(), self.files.len() - 1);
        Some(self.files.len() - 1)
    }

    fn build_fonts(&mut self, painter: &mut Painter) {
        self.has_new_fonts = false;
        // SAFETY: this happens between frames. The atlas copies nothing and keeps
        // pointers to the font files and letter ranges, which outlive it.
        unsafe {
            let atlas = (*igGetIO()).Fonts;
            ImFontAtlas_Clear(atlas);
            for font in &self.fonts {
                let config = ImFontConfig_ImFontConfig();
                (*config).FontDataOwnedByAtlas = false;
                (*config).OversampleH = 2;
                (*config).OversampleV = 1;
                (*config).PixelSnapH = true;
                let add = |config: *const ImFontConfig, file: &[u8], letters: &'static [ImWchar]| {
                    let data = file.as_ptr().cast_mut().cast();
                    ImFontAtlas_AddFontFromMemoryTTF(
                        atlas,
                        data,
                        file.len() as i32,
                        font.size * self.scale,
                        config,
                        letters.as_ptr(),
                    );
                };
                add(config, &self.files[font.file], &LETTERS);
                if let Some(icons) = &self.icons {
                    (*config).MergeMode = true;
                    (*config).GlyphOffset = im2([0.0, (font.size * self.scale * 0.1).round()]);
                    add(config, icons, &ICON_LETTERS);
                }
                ImFontConfig_destroy(config);
            }
            let (mut pixels, mut width, mut height) = (null_mut(), 0, 0);
            ImFontAtlas_GetTexDataAsRGBA32(atlas, &mut pixels, &mut width, &mut height, null_mut());
            let length = (width * height * 4) as usize;
            let pixels = std::slice::from_raw_parts(pixels, length);
            painter.replace_texture(WINDOWS, [width as u32, height as u32], pixels);
            ImFontAtlas_SetTexID(atlas, WINDOWS as ImTextureID);
        }
    }

    /// How many pixels a unit of the windows has.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn begin(&mut self, painter: &mut Painter, size: [f32; 2], seconds: f32) {
        let scale = if self.is_touched { (size[1] / TOUCHED_HEIGHT).max(1.0) } else { 1.0 };
        self.has_new_fonts |= self.scale != scale;
        self.scale = scale;
        let size = size.map(|side| side / scale);
        if self.has_new_fonts {
            self.build_fonts(painter);
        }
        // SAFETY: the context exists and no frame is open.
        unsafe {
            let io = &mut *igGetIO();
            io.DisplaySize = im2(size);
            // The letters are as large as they are drawn, to stay sharp.
            io.FontGlobalScale = 1.0 / scale;
            if self.is_touched {
                let style = &mut *igGetStyle();
                (style.FramePadding.y, style.ScrollbarSize) = (TOUCHED_PADDING, TOUCHED_SCROLL_BAR);
            }
            io.DeltaTime = seconds.max(1e-4);
            if !self.is_overlay_shown {
                // Without the overlay the windows are only to look at.
                ImGuiIO_AddMousePosEvent(io, -f32::MAX, -f32::MAX);
            }
            igNewFrame();
        }
        self.draw_notices(size, seconds);
    }

    /// Hand the finished windows to the painter.
    pub fn finish(&mut self, painter: &mut Painter) {
        self.close_all();
        // SAFETY: the frame that `begin` opened ends here. The lists it returns
        // stay valid until the next frame, and are only read.
        unsafe {
            igRender();
            let data = &*igGetDrawData();
            for number in 0..data.CmdListsCount as usize {
                let list = &**data.CmdLists.add(number);
                let commands = std::slice::from_raw_parts(list.CmdBuffer.Data, list.CmdBuffer.Size as usize);
                let vertices = std::slice::from_raw_parts(list.VtxBuffer.Data, list.VtxBuffer.Size as usize);
                let indices = std::slice::from_raw_parts(list.IdxBuffer.Data, list.IdxBuffer.Size as usize);
                for command in commands.iter().filter(|command| command.UserCallback.is_none()) {
                    let start = command.IdxOffset as usize;
                    let used = &indices[start..start + command.ElemCount as usize];
                    let (Some(least), Some(most)) = (used.iter().min(), used.iter().max()) else { continue };
                    let first = command.VtxOffset as usize;
                    let corners = &vertices[first + *least as usize..=first + *most as usize];
                    let clip = &command.ClipRect;
                    painter.drawing.add(
                        command.TextureId as usize,
                        Some([clip.x, clip.y, clip.z, clip.w].map(|side| side * self.scale)),
                        corners.iter().map(|corner| Vertex {
                            place: [corner.pos.x, corner.pos.y].map(|side| side * self.scale),
                            at: [corner.uv.x, corner.uv.y],
                            inner: corner.col.to_le_bytes().map(|part| f32::from(part) / 255.0),
                            paint: PICTURE,
                            ..Default::default()
                        }),
                        used.iter().map(|index| u32::from(*index - *least)),
                    );
                }
            }
        }
    }

    /// Close what a plugin left open, so that the next one starts clean.
    pub fn close_all(&mut self) {
        while let Some(open) = self.open.pop() {
            open.close();
        }
    }

    pub fn notice(&mut self, title: &str, text: &str) {
        self.notices.push((title.to_owned(), text.to_owned(), [0.1, 0.1, 0.1, 0.9], 6.0));
    }

    /// Remember that what is open now belongs to the player, not to the plugin that comes next.
    pub fn mark(&self) -> usize {
        self.open.len()
    }

    /// Close what was opened since the mark.
    pub fn close_to(&mut self, mark: usize) {
        while self.open.len() > mark {
            if let Some(open) = self.open.pop() {
                open.close();
            }
        }
    }

    fn opened(&mut self, open: Open, is_open: bool) -> Value {
        if is_open {
            self.open.push(open);
        }
        Value::Bool(is_open)
    }

    fn close(&mut self, wanted: Open) -> Result<()> {
        let same = |open: &Open| if wanted.is_style() { *open == wanted } else { !open.is_style() };
        let place = self.open.iter().rposition(same).filter(|place| self.open[*place] == wanted);
        let place = place.with_context(|| format!("no {wanted:?} is open to end here"))?;
        self.open.remove(place).close();
        Ok(())
    }

    fn needs(&self, wanted: Open) -> Result<()> {
        // A table belongs to its own window, and not to one that was opened in it.
        let inner = self.open.iter().rev().find(|open| {
            matches!(
                open,
                Open::Table | Open::Window | Open::Child | Open::Popup | Open::Tooltip | Open::TabBar
            ) || **open == wanted
        });
        ensure!(inner == Some(&wanted), "this needs an open {wanted:?}");
        Ok(())
    }

    /// Windows of the player itself.
    pub fn window(&mut self, title: &str, is_open: &mut bool, flags: i32) -> bool {
        self.open.push(Open::Window);
        // SAFETY: a frame is open and both pointers are valid during the call.
        unsafe { igBegin(label(title).as_ptr(), is_open, flags) }
    }

    pub fn end_window(&mut self) {
        // It can only be missing after a plugin's mistake, which has closed it already.
        _ = self.close(Open::Window);
    }

    pub fn text(&mut self, text: &str) {
        let mut parts = colored_parts(text);
        if parts.is_empty() {
            parts.push((String::new(), None));
        }
        for (number, (part, color)) in parts.iter().enumerate() {
            // SAFETY: a frame is open, and the text ends with a zero.
            unsafe {
                if number > 0 {
                    igSameLine(0.0, 0.0);
                }
                if let Some([red, green, blue]) = *color {
                    igPushStyleColor_Vec4(ImGuiCol_Text as i32, im4([red, green, blue, 1.0]));
                }
                igTextUnformatted(c_text(part).as_ptr(), null());
                if color.is_some() {
                    igPopStyleColor(1);
                }
            }
        }
    }

    fn wrapped_text(&mut self, text: &str) {
        let plain = label(text);
        // SAFETY: a frame is open, and the text ends with a zero.
        unsafe {
            igPushTextWrapPos(0.0);
            igTextUnformatted(plain.as_ptr(), null());
            igPopTextWrapPos();
        }
    }

    fn font_number(&mut self, font: Font) -> usize {
        if let Some(number) = self.fonts.iter().position(|known| *known == font) {
            return number;
        }
        if self.fonts.len() < MOST_FONTS {
            self.fonts.push(font);
            self.has_new_fonts = true;
        }
        // Until the next frame the closest one stands in.
        let distance =
            |known: &Font| (known.size - font.size).abs() + if known.file == font.file { 0.0 } else { 4.0 };
        let known = self.fonts[..self.fonts.len() - usize::from(self.has_new_fonts)].iter().enumerate();
        known.min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b))).map_or(0, |(number, _)| number)
    }

    /// The library's font for a script's font and size.
    fn font(&mut self, value: Option<&Value>, size: Option<f32>) -> *mut ImFont {
        let own = match value {
            Some(Value::Native(native)) => Font {
                file: native.number as usize,
                size: native.data::<f32>().copied().unwrap_or(FONT_SIZE),
            },
            _ => self.fonts[0],
        };
        let size = size.filter(|size| *size > 0.0).unwrap_or(own.size).round().clamp(6.0, 120.0);
        let number = self.font_number(Font { size, ..own });
        // SAFETY: the atlas has as many fonts as were built, at least the first.
        unsafe {
            let fonts = &(*(*igGetIO()).Fonts).Fonts;
            *fonts.Data.add(number.min(fonts.Size as usize - 1))
        }
    }

    /// Do what the function `UI::<name>` does, with its label in colors.
    pub fn call(&mut self, name: &str, call: &mut Call) -> Result<Option<Value>> {
        match name {
            "BeginTable" => self.columns.clear(),
            "TableSetupColumn" => self.columns.push(call.str(0)?.to_owned()),
            _ => {}
        }
        let labels: Vec<String> = match name {
            "TableHeadersRow" => std::mem::take(&mut self.columns),
            "BeginCombo" => vec![call.str(1)?.to_owned(), call.str(0)?.to_owned()],
            _ => call.str(0).into_iter().map(str::to_owned).collect(),
        };
        if !labels.iter().any(|label| label.contains("\\$")) {
            return self.draw(name, call);
        }
        let opens_window = matches!(name, "Begin" | "BeginPopupModal");
        // SAFETY: plugins only draw while a frame is open. A new window has a list of its own;
        // everything else goes to the end of the list of the window that is open before.
        unsafe {
            let before = if opens_window { null_mut() } else { igGetWindowDrawList() };
            let start = if opens_window { 0 } else { (*before).VtxBuffer.Size as usize };
            let value = self.draw(name, call)?;
            let is_missing = name == "BeginPopupModal" && !value.as_ref().is_some_and(Value::is_true);
            if !is_missing {
                let list = if opens_window { igGetWindowDrawList() } else { before };
                // From the last one back, as each takes its last match.
                let mut end = (*list).VtxBuffer.Size as usize;
                for label in labels.iter().rev() {
                    end = paint(list, start..end, label);
                }
            }
            Ok(value)
        }
    }

    fn draw(&mut self, name: &str, call: &mut Call) -> Result<Option<Value>> {
        if let Some(value) = self.ending(name, call)? {
            return Ok(Some(value));
        }
        if let Some(value) = self.input(name, call)? {
            return Ok(Some(value));
        }
        // SAFETY: plugins only draw between `begin` and `finish`, so a frame is
        // open. Every text ends with a zero and outlives its call, and what
        // needs something open checks that it is.
        let value = unsafe {
            match name {
                "Begin" => {
                    let title = label(call.str(0)?);
                    let mut is_open = call.flag(1, true);
                    let has_button = matches!(call.arguments.get(1), Some(Value::Bool(_)));
                    let flags =
                        whole_or(call, 1 + usize::from(has_button), ImGuiWindowFlags_NoCollapse as i32);
                    if has_button && !is_open {
                        // Its contents still have to end the window.
                        self.open.push(Open::Window);
                        igSetNextWindowSize(im2([1.0; 2]), ImGuiCond_Always as i32);
                        igSetNextWindowPos(im2([-100.0; 2]), ImGuiCond_Always as i32, im2([0.0; 2]));
                        let hidden = (ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoInputs) as i32;
                        igBegin(c_text("##closed").as_ptr(), null_mut(), hidden);
                        return Ok(Some(Value::Bool(false)));
                    }
                    let button = if has_button { &raw mut is_open } else { null_mut() };
                    self.open.push(Open::Window);
                    let is_shown = igBegin(title.as_ptr(), button, flags);
                    if has_button {
                        call.returned.push((1, Value::Bool(is_open)));
                    }
                    Value::Bool(is_shown)
                }
                "BeginChild" => {
                    let has_border = whole_or(call, 2, 0) & 1 != 0;
                    self.open.push(Open::Child);
                    let id = c_text(call.str(0)?);
                    Value::Bool(igBeginChild_Str(
                        id.as_ptr(),
                        size_at(call, 1)?,
                        has_border,
                        whole_or(call, 3, 0),
                    ))
                }
                "BeginTable" => {
                    let columns = call.whole(1)?.clamp(1, 60) as i32;
                    let id = c_text(call.str(0)?);
                    let (flags, size) = (whole_or(call, 2, 0), size_at(call, 3)?);
                    let is_open = igBeginTable(id.as_ptr(), columns, flags, size, number_or(call, 4, 0.0));
                    self.opened(Open::Table, is_open)
                }
                "BeginTabBar" => {
                    let is_open = igBeginTabBar(c_text(call.str(0)?).as_ptr(), whole_or(call, 1, 0));
                    self.opened(Open::TabBar, is_open)
                }
                "BeginTabItem" => {
                    self.needs(Open::TabBar)?;
                    let title = label(call.str(0)?);
                    let has_button = matches!(call.arguments.get(1), Some(Value::Bool(_)));
                    let mut is_open = true;
                    let button = if has_button { &raw mut is_open } else { null_mut() };
                    let flags = whole_or(call, 1 + usize::from(has_button), 0);
                    let is_shown = igBeginTabItem(title.as_ptr(), button, flags);
                    if has_button {
                        call.returned.push((1, Value::Bool(is_open)));
                    }
                    self.opened(Open::TabItem, is_shown)
                }
                "BeginCombo" => {
                    let (title, chosen) = (label(call.str(0)?), label(call.str(1)?));
                    let is_open = igBeginCombo(title.as_ptr(), chosen.as_ptr(), whole_or(call, 2, 0));
                    self.opened(Open::Combo, is_open)
                }
                "BeginListBox" => {
                    let is_open = igBeginListBox(label(call.str(0)?).as_ptr(), size_at(call, 1)?);
                    self.opened(Open::ListBox, is_open)
                }
                "BeginMainMenuBar" => {
                    let is_open = igBeginMainMenuBar();
                    self.opened(Open::MainMenuBar, is_open)
                }
                "BeginMenuBar" => {
                    let is_open = igBeginMenuBar();
                    self.opened(Open::MenuBar, is_open)
                }
                "BeginMenu" => {
                    let is_open = igBeginMenu(label(call.str(0)?).as_ptr(), call.flag(1, true));
                    self.opened(Open::Menu, is_open)
                }
                "BeginPopup" => {
                    let is_open = igBeginPopup(c_text(call.str(0)?).as_ptr(), whole_or(call, 1, 0));
                    self.opened(Open::Popup, is_open)
                }
                "BeginPopupModal" => {
                    let has_button = matches!(call.arguments.get(1), Some(Value::Bool(_)));
                    let mut is_open = call.flag(1, true);
                    let button = if has_button { &raw mut is_open } else { null_mut() };
                    let flags = whole_or(call, 1 + usize::from(has_button), 0);
                    let is_shown = igBeginPopupModal(label(call.str(0)?).as_ptr(), button, flags);
                    if has_button {
                        call.returned.push((1, Value::Bool(is_open)));
                    }
                    self.opened(Open::Popup, is_shown)
                }
                "BeginPopupContextItem" => {
                    let id = c_text(text_or(call, 0, "context"));
                    let is_open = igBeginPopupContextItem(id.as_ptr(), 1);
                    self.opened(Open::Popup, is_open)
                }
                "BeginTooltip" => {
                    igBeginTooltip();
                    self.opened(Open::Tooltip, true)
                }
                "BeginItemTooltip" => {
                    let is_hovered = igIsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled as i32);
                    if is_hovered {
                        igBeginTooltip();
                    }
                    self.opened(Open::Tooltip, is_hovered)
                }
                "BeginGroup" => {
                    igBeginGroup();
                    self.opened(Open::Group, true)
                }
                "BeginDisabled" => {
                    igBeginDisabled(call.flag(0, true));
                    self.opened(Open::Disabled, true)
                }
                "TreeNode" => {
                    let is_open = igTreeNodeEx_Str(label(call.str(0)?).as_ptr(), whole_or(call, 1, 0));
                    let stays = whole_or(call, 1, 0) & ImGuiTreeNodeFlags_NoTreePushOnOpen as i32 == 0;
                    if stays { self.opened(Open::Tree, is_open) } else { Value::Bool(is_open) }
                }
                "CollapsingHeader" => {
                    let flags = whole_or(call, 1, 0);
                    Value::Bool(igCollapsingHeader_TreeNodeFlags(label(call.str(0)?).as_ptr(), flags))
                }
                "Columns" => {
                    let count = (call.whole(0).unwrap_or(1) as i32).clamp(1, 64);
                    igColumns(count, c_text(text_or(call, 1, "columns")).as_ptr(), call.flag(2, true));
                    Value::Void
                }
                "NextColumn" => {
                    igNextColumn();
                    Value::Void
                }
                "PushID" => {
                    let id = match call.get(0)? {
                        Value::Object(object) => format!("{:p}", Rc::as_ptr(object)),
                        Value::Native(native) => format!("{}{}", native.class, native.number),
                        value => value.text(),
                    };
                    igPushID_Str(c_text(&id).as_ptr());
                    self.opened(Open::Id, true)
                }
                "PushStyleColor" => {
                    let color = (call.whole(0)? as i32).clamp(0, ImGuiCol_COUNT as i32 - 1);
                    igPushStyleColor_Vec4(color, im4(call.get(1)?.vector()?));
                    self.opened(Open::StyleColor, true)
                }
                "PushStyleVar" => {
                    self.push_style(call.whole(0)? as i32, call.get(1)?)?;
                    self.opened(Open::StyleVar, true)
                }
                "PushFont" => {
                    let font = self.font(call.arguments.first(), call.number(1).ok());
                    igPushFont(font);
                    self.opened(Open::Font, true)
                }
                "PushFontSize" => {
                    let font = self.font(None, Some(call.number(0)?));
                    igPushFont(font);
                    self.opened(Open::Font, true)
                }
                "PushItemWidth" => {
                    igPushItemWidth(call.number(0)?);
                    self.opened(Open::ItemWidth, true)
                }
                "PushTextWrapPos" => {
                    igPushTextWrapPos(number_or(call, 0, 0.0));
                    self.opened(Open::WrapPos, true)
                }
                "TableNextRow" => {
                    self.needs(Open::Table)?;
                    igTableNextRow(whole_or(call, 0, 0), number_or(call, 1, 0.0));
                    Value::Void
                }
                "TableNextColumn" => {
                    self.needs(Open::Table)?;
                    Value::Bool(igTableNextColumn())
                }
                "TableSetColumnIndex" => {
                    self.needs(Open::Table)?;
                    let column = call.whole(0)? as i32;
                    ensure!(
                        (0..igTableGetColumnCount()).contains(&column),
                        "the table has no column {column}"
                    );
                    Value::Bool(igTableSetColumnIndex(column))
                }
                "TableSetupColumn" => {
                    self.needs(Open::Table)?;
                    let (flags, width) = (whole_or(call, 1, 0), number_or(call, 2, 0.0));
                    igTableSetupColumn(
                        label(call.str(0)?).as_ptr(),
                        flags,
                        width,
                        whole_or(call, 3, 0) as u32,
                    );
                    Value::Void
                }
                "TableSetupScrollFreeze" => {
                    self.needs(Open::Table)?;
                    igTableSetupScrollFreeze(call.whole(0)? as i32, call.whole(1)? as i32);
                    Value::Void
                }
                "TableHeadersRow" => {
                    self.needs(Open::Table)?;
                    igTableHeadersRow();
                    Value::Void
                }
                "TableGetSortSpecs" => return self.sorting().map(Some),
                "SameLine" => {
                    igSameLine(number_or(call, 0, 0.0), number_or(call, 1, -1.0));
                    Value::Void
                }
                "NewLine" => {
                    igNewLine();
                    Value::Void
                }
                "Separator" => {
                    igSeparator();
                    Value::Void
                }
                "SeparatorText" => {
                    self.text(call.str(0)?);
                    igSeparator();
                    Value::Void
                }
                "Dummy" => {
                    igDummy(size_at(call, 0)?);
                    Value::Void
                }
                "Indent" => {
                    igIndent(number_or(call, 0, 0.0));
                    Value::Void
                }
                "Unindent" => {
                    igUnindent(number_or(call, 0, 0.0));
                    Value::Void
                }
                "AlignTextToFramePadding" => {
                    igAlignTextToFramePadding();
                    Value::Void
                }
                "SetNextWindowPos" => {
                    let place = im2([call.number(0)?, call.number(1)?]);
                    let pivot = im2([number_or(call, 3, 0.0), number_or(call, 4, 0.0)]);
                    igSetNextWindowPos(place, whole_or(call, 2, ImGuiCond_Appearing as i32), pivot);
                    Value::Void
                }
                "SetNextWindowSize" => {
                    let size = im2([call.number(0)?, call.number(1)?]);
                    igSetNextWindowSize(size, whole_or(call, 2, ImGuiCond_Appearing as i32));
                    Value::Void
                }
                "SetNextWindowContentSize" => {
                    igSetNextWindowContentSize(size_at(call, 0)?);
                    Value::Void
                }
                "SetNextWindowBgAlpha" => {
                    igSetNextWindowBgAlpha(call.number(0)?);
                    Value::Void
                }
                "SetNextWindowFocus" => {
                    igSetNextWindowFocus();
                    Value::Void
                }
                "SetNextItemWidth" => {
                    igSetNextItemWidth(call.number(0)?);
                    Value::Void
                }
                "SetNextItemOpen" => {
                    igSetNextItemOpen(call.flag(0, true), whole_or(call, 1, 0));
                    Value::Void
                }
                "SetItemDefaultFocus" => {
                    igSetItemDefaultFocus();
                    Value::Void
                }
                "SetKeyboardFocusHere" => {
                    igSetKeyboardFocusHere(whole_or(call, 0, 0));
                    Value::Void
                }
                "SetItemTooltip" | "SetTooltip" => {
                    if name == "SetTooltip" || igIsItemHovered(ImGuiHoveredFlags_AllowWhenDisabled as i32) {
                        igBeginTooltip();
                        self.text(call.str(0)?);
                        igEndTooltip();
                    }
                    Value::Void
                }
                "OpenPopup" => {
                    igOpenPopup_Str(c_text(call.str(0)?).as_ptr(), 0);
                    Value::Void
                }
                "CloseCurrentPopup" => {
                    self.needs(Open::Popup)?;
                    igCloseCurrentPopup();
                    Value::Void
                }
                "GetWindowPos" => out2(igGetWindowPos),
                "GetWindowSize" => out2(igGetWindowSize),
                "GetWindowContentRegionMin" => out2(igGetWindowContentRegionMin),
                "GetWindowContentRegionMax" => out2(igGetWindowContentRegionMax),
                "GetWindowContentRegionWidth" => {
                    let (mut least, mut most) = (im2([0.0; 2]), im2([0.0; 2]));
                    igGetWindowContentRegionMin(&mut least);
                    igGetWindowContentRegionMax(&mut most);
                    Value::Float(most.x - least.x)
                }
                "GetContentRegionAvail" => out2(igGetContentRegionAvail),
                "GetContentRegionMax" => out2(igGetContentRegionMax),
                "GetCursorPos" => out2(igGetCursorPos),
                "GetCursorScreenPos" => out2(igGetCursorScreenPos),
                "GetCursorStartPos" => out2(igGetCursorStartPos),
                "GetItemRectSize" => out2(igGetItemRectSize),
                "GetMousePos" => out2(igGetMousePos),
                "GetItemRect" => {
                    let (mut least, mut size) = (im2([0.0; 2]), im2([0.0; 2]));
                    igGetItemRectMin(&mut least);
                    igGetItemRectSize(&mut size);
                    Value::vec4([least.x, least.y, size.x, size.y])
                }
                "SetCursorPos" => {
                    igSetCursorPos(size_at(call, 0)?);
                    Value::Void
                }
                "SetCursorPosX" => {
                    igSetCursorPosX(call.number(0)?);
                    Value::Void
                }
                "SetCursorPosY" => {
                    igSetCursorPosY(call.number(0)?);
                    Value::Void
                }
                "GetScrollY" => Value::Float(igGetScrollY()),
                "GetScrollMaxY" => Value::Float(igGetScrollMaxY()),
                "SetScrollHereY" => {
                    igSetScrollHereY(number_or(call, 0, 0.5));
                    Value::Void
                }
                "GetTextLineHeight" => Value::Float(igGetTextLineHeight()),
                "GetTextLineHeightWithSpacing" => Value::Float(igGetTextLineHeightWithSpacing()),
                "GetFrameHeight" => Value::Float(igGetFrameHeight()),
                "GetFrameHeightWithSpacing" => Value::Float(igGetFrameHeightWithSpacing()),
                "GetFontSize" => Value::Float(igGetFontSize()),
                "GetScale" => Value::Float(1.0),
                "MeasureString" => {
                    let font = self.font(call.arguments.get(1), call.number(2).ok());
                    igPushFont(font);
                    let mut size = im2([0.0; 2]);
                    let text = label(call.str(0)?);
                    igCalcTextSize(&mut size, text.as_ptr(), null(), false, number_or(call, 3, 0.0));
                    igPopFont();
                    Value::vec2([size.x, size.y])
                }
                "GetStyleColor" => {
                    let color =
                        *igGetStyleColorVec4((call.whole(0)? as i32).clamp(0, ImGuiCol_COUNT as i32 - 1));
                    Value::vec4([color.x, color.y, color.z, color.w])
                }
                "GetStyleVarVec2" => {
                    let style = &*igGetStyle();
                    let size = match call.whole(0)? as u32 {
                        ImGuiStyleVar_WindowPadding => style.WindowPadding,
                        ImGuiStyleVar_FramePadding => style.FramePadding,
                        ImGuiStyleVar_ItemInnerSpacing => style.ItemInnerSpacing,
                        ImGuiStyleVar_CellPadding => style.CellPadding,
                        _ => style.ItemSpacing,
                    };
                    Value::vec2([size.x, size.y])
                }
                "GetDefaultWindowFlags" => Value::int(ImGuiWindowFlags_NoCollapse.into()),
                "IsItemHovered" => Value::Bool(igIsItemHovered(whole_or(call, 0, 0))),
                "IsItemClicked" => Value::Bool(igIsItemClicked(whole_or(call, 0, 0).clamp(0, 2))),
                "IsItemActive" => Value::Bool(igIsItemActive()),
                "IsItemFocused" => Value::Bool(igIsItemFocused()),
                "IsItemEdited" => Value::Bool(igIsItemEdited()),
                "IsItemDeactivatedAfterEdit" => Value::Bool(igIsItemDeactivatedAfterEdit()),
                "IsItemVisible" => Value::Bool(igIsItemVisible()),
                "IsWindowAppearing" => Value::Bool(igIsWindowAppearing()),
                "IsWindowHovered" => Value::Bool(igIsWindowHovered(whole_or(call, 0, 0))),
                "IsWindowFocused" => Value::Bool(igIsWindowFocused(whole_or(call, 0, 0))),
                "IsAnyItemActive" => Value::Bool(igIsAnyItemActive()),
                "IsMouseDown" => Value::Bool(igIsMouseDown(whole_or(call, 0, 0).clamp(0, 2))),
                "IsMouseClicked" => Value::Bool(igIsMouseClicked(whole_or(call, 0, 0).clamp(0, 2), false)),
                "IsKeyDown" | "IsKeyPressed" => Value::Bool(false),
                "WantCaptureKeyboard" => Value::Bool((*igGetIO()).WantTextInput),
                "WantCaptureMouse" => Value::Bool((*igGetIO()).WantCaptureMouse),
                // The pointer always looks the same.
                "SetMouseCursor" => Value::Void,
                "TableSetColumnEnabled" => {
                    self.needs(Open::Table)?;
                    igTableSetColumnEnabled(call.whole(0)? as i32, call.flag(1, true));
                    Value::Void
                }
                "IsOverlayShown" => Value::Bool(self.is_overlay_shown),
                "GetWindowDrawList" => Native::value("UI::DrawList", 1, ()),
                "HSV" => {
                    let [mut red, mut green, mut blue] = [0.0; 3];
                    let [hue, saturation, value] = [call.number(0)?, call.number(1)?, call.number(2)?];
                    igColorConvertHSVtoRGB(hue, saturation, value, &mut red, &mut green, &mut blue);
                    Value::vec4([red, green, blue, 1.0])
                }
                "ToHSV" => {
                    let [mut hue, mut saturation, mut value] = [0.0; 3];
                    let [red, green, blue] = [call.number(0)?, call.number(1)?, call.number(2)?];
                    igColorConvertRGBtoHSV(red, green, blue, &mut hue, &mut saturation, &mut value);
                    Value::vec3([hue, saturation, value])
                }
                "ProgressBar" => {
                    let size = if call.has(1) { size_at(call, 1)? } else { im2([-1.0, 0.0]) };
                    let words = c_text(call.str(2).unwrap_or_default());
                    let words = if call.has(2) { words.as_ptr() } else { null() };
                    igProgressBar(call.number(0)?, size, words);
                    Value::Void
                }
                "Image" => {
                    let Value::Native(texture) = call.get(0)? else { bail!("there is no picture") };
                    let own = texture.data::<[f32; 2]>().context("this is no picture")?;
                    let size = if call.has(1) { size_at(call, 1)? } else { im2(*own) };
                    let white = ImVec4 { x: 1.0, y: 1.0, z: 1.0, w: 1.0 };
                    let none = ImVec4 { x: 0.0, y: 0.0, z: 0.0, w: 0.0 };
                    let number = texture.number as usize as ImTextureID;
                    igImage(number, size, im2([0.0; 2]), im2([1.0; 2]), white, none);
                    Value::Void
                }
                "ShowNotification" => {
                    let texts: Vec<String> = call
                        .arguments
                        .iter()
                        .filter_map(|value| value.str().ok())
                        .map(str::to_owned)
                        .collect();
                    let color = call.arguments.iter().find_map(|value| match value {
                        Value::Vector(_, color) => Some(*color),
                        _ => None,
                    });
                    let time = call.arguments.last().and_then(|value| value.whole().ok()).unwrap_or(5000);
                    let (title, text) = match &texts[..] {
                        [title, text, ..] => (title.clone(), text.clone()),
                        [text] => (String::new(), text.clone()),
                        [] => bail!("a notice needs a text"),
                    };
                    let color = color.unwrap_or([0.1, 0.1, 0.1, 0.9]);
                    self.notices.truncate(20);
                    self.notices.push((title, text, color, time as f32 / 1000.0));
                    Value::Void
                }
                _ => return Ok(None),
            }
        };
        Ok(Some(value))
    }

    fn ending(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        let open = match name {
            "End" => Open::Window,
            "EndChild" => Open::Child,
            "EndTable" => Open::Table,
            "EndTabBar" => Open::TabBar,
            "EndTabItem" => Open::TabItem,
            "EndCombo" => Open::Combo,
            "EndListBox" => Open::ListBox,
            "EndMainMenuBar" => Open::MainMenuBar,
            "EndMenuBar" => Open::MenuBar,
            "EndMenu" => Open::Menu,
            "EndPopup" => Open::Popup,
            "EndTooltip" => Open::Tooltip,
            "EndGroup" => Open::Group,
            "EndDisabled" => Open::Disabled,
            "TreePop" => Open::Tree,
            "PopID" => Open::Id,
            "PopStyleColor" => Open::StyleColor,
            "PopStyleVar" => Open::StyleVar,
            "PopFont" | "PopFontSize" => Open::Font,
            "PopItemWidth" => Open::ItemWidth,
            "PopTextWrapPos" => Open::WrapPos,
            _ => return Ok(None),
        };
        for _ in 0..whole_or(call, 0, 1) {
            self.close(open)?;
        }
        Ok(Some(Value::Void))
    }

    /// Buttons, texts and everything that changes a value.
    fn input(&mut self, name: &str, call: &mut Call) -> Result<Option<Value>> {
        let title = match call.arguments.first() {
            Some(Value::Text(text)) => label(text),
            _ => return Ok(None),
        };
        let title = title.as_ptr();
        // SAFETY: as in `call`. The values are local and have the sizes that are passed along.
        let value = unsafe {
            match name {
                "Text" => {
                    self.text(call.str(0)?);
                    Value::Void
                }
                "TextWrapped" => {
                    self.wrapped_text(call.str(0)?);
                    Value::Void
                }
                "TextDisabled" => {
                    igPushStyleColor_Vec4(
                        ImGuiCol_Text as i32,
                        *igGetStyleColorVec4(ImGuiCol_TextDisabled as i32),
                    );
                    self.text(call.str(0)?);
                    igPopStyleColor(1);
                    Value::Void
                }
                "Markdown" => {
                    self.markdown(call.str(0)?);
                    Value::Void
                }
                "TextLinkOpenURL" => {
                    self.link(call.str(0)?, call.str(1).or_else(|_| call.str(0))?);
                    Value::Void
                }
                "BulletText" => {
                    igBullet();
                    self.text(call.str(0)?);
                    Value::Void
                }
                "LabelText" => {
                    self.text(&format!("{} {}", call.str(1)?, call.str(0)?));
                    Value::Void
                }
                "Button" | "ButtonColored" => Value::Bool(match name {
                    "ButtonColored" => {
                        let mut color = im4([0.0, 0.0, 0.0, 1.0]);
                        let (hue, value) = (call.number(1)?, number_or(call, 3, 0.6));
                        let saturation = number_or(call, 2, 0.6);
                        igColorConvertHSVtoRGB(
                            hue,
                            saturation,
                            value,
                            &mut color.x,
                            &mut color.y,
                            &mut color.z,
                        );
                        igPushStyleColor_Vec4(ImGuiCol_Button as i32, color);
                        let is_pressed = igButton(title, size_at(call, 4)?);
                        igPopStyleColor(1);
                        is_pressed
                    }
                    _ => igButton(title, size_at(call, 1)?),
                }),
                "SmallButton" => Value::Bool(igSmallButton(title)),
                "InvisibleButton" => {
                    let size = size_at(call, 1)?;
                    ensure!(size.x > 0.0 && size.y > 0.0, "a button needs a size");
                    Value::Bool(igInvisibleButton(title, size, 0))
                }
                "MenuItem" => {
                    let shortcut = c_text(text_or(call, 1, ""));
                    Value::Bool(igMenuItem_Bool(
                        title,
                        shortcut.as_ptr(),
                        call.flag(2, false),
                        call.flag(3, true),
                    ))
                }
                "Selectable" => {
                    let size = size_at(call, 3)?;
                    Value::Bool(igSelectable_Bool(title, call.flag(1, false), whole_or(call, 2, 0), size))
                }
                "RadioButton" => Value::Bool(igRadioButton_Bool(title, call.flag(1, false))),
                "Checkbox" => {
                    let mut value = call.flag(1, false);
                    igCheckbox(title, &mut value);
                    Value::Bool(value)
                }
                "SliderFloat" | "DragFloat" => {
                    let mut value = call.number(1)?;
                    if name == "SliderFloat" {
                        let (least, most) = (call.number(2)?, call.number(3)?);
                        let format = number_format(call, 4, "%.3f");
                        igSliderFloat(title, &mut value, least, most, format.as_ptr(), whole_or(call, 5, 0));
                    } else {
                        let format = number_format(call, 5, "%.3f");
                        let (least, most) = (number_or(call, 3, 0.0), number_or(call, 4, 0.0));
                        igDragFloat(
                            title,
                            &mut value,
                            number_or(call, 2, 1.0),
                            least,
                            most,
                            format.as_ptr(),
                            0,
                        );
                    }
                    Value::Float(value)
                }
                "SliderInt" | "DragInt" => {
                    let mut value = call.whole(1)? as i32;
                    if name == "SliderInt" {
                        let format = number_format(call, 4, "%d");
                        let (least, most) = (call.whole(2)? as i32, call.whole(3)? as i32);
                        igSliderInt(title, &mut value, least, most, format.as_ptr(), whole_or(call, 5, 0));
                    } else {
                        let format = number_format(call, 5, "%d");
                        let (least, most) = (whole_or(call, 3, 0), whole_or(call, 4, 0));
                        igDragInt(
                            title,
                            &mut value,
                            number_or(call, 2, 1.0),
                            least,
                            most,
                            format.as_ptr(),
                            0,
                        );
                    }
                    Value::int(value.into())
                }
                "InputInt" => {
                    let mut value = call.whole(1)? as i32;
                    igInputInt(title, &mut value, whole_or(call, 2, 1), 100, 0);
                    Value::int(value.into())
                }
                "InputFloat" => {
                    let mut value = call.number(1)?;
                    igInputFloat(title, &mut value, number_or(call, 2, 0.0), 0.0, c"%.3f".as_ptr(), 0);
                    Value::Float(value)
                }
                "InputFloat2" | "InputFloat3" | "InputFloat4" | "DragFloat2" | "SliderFloat2" => {
                    let Value::Vector(kind, mut parts) = *call.get(1)? else {
                        bail!("{name} needs a vector")
                    };
                    match kind.size {
                        2 => igInputFloat2(title, parts.as_mut_ptr(), c"%.3f".as_ptr(), 0),
                        3 => igInputFloat3(title, parts.as_mut_ptr(), c"%.3f".as_ptr(), 0),
                        _ => igInputFloat4(title, parts.as_mut_ptr(), c"%.3f".as_ptr(), 0),
                    };
                    Value::Vector(kind, parts)
                }
                "InputColor3" | "InputColor4" => {
                    let Value::Vector(kind, mut parts) = *call.get(1)? else { bail!("{name} needs a color") };
                    let flags = whole_or(call, 2, 0);
                    match kind.size {
                        3 => igColorEdit3(title, parts.as_mut_ptr(), flags),
                        _ => igColorEdit4(title, parts.as_mut_ptr(), flags),
                    };
                    Value::Vector(kind, parts)
                }
                "InputText" | "InputTextMultiline" | "InputTextWithHint" => {
                    return self.input_text(name, call).map(Some);
                }
                _ => return Ok(None),
            }
        };
        Ok(Some(value))
    }

    fn input_text(&mut self, name: &str, call: &mut Call) -> Result<Value> {
        let title = label(call.str(0)?);
        let text_place = if name == "InputTextWithHint" { 2 } else { 1 };
        let mut next = text_place + 1;
        let returns_change = matches!(call.arguments.get(next), Some(Value::Bool(_)));
        next += usize::from(returns_change);
        let mut buffer = call.str(text_place)?.replace('\0', "").into_bytes();
        buffer.resize(buffer.len() + LONGEST_INPUT, 0);
        let pointer = buffer.as_mut_ptr().cast();
        // SAFETY: the buffer is as long as the library is told and ends with a zero.
        let has_changed = unsafe {
            match name {
                "InputTextMultiline" => {
                    let size = size_at(call, next)?;
                    let flags = whole_or(call, next + 1, 0);
                    igInputTextMultiline(title.as_ptr(), pointer, buffer.len(), size, flags, None, null_mut())
                }
                "InputTextWithHint" => {
                    let (hint, flags) = (c_text(call.str(1)?), whole_or(call, next, 0));
                    let length = buffer.len();
                    igInputTextWithHint(
                        title.as_ptr(),
                        hint.as_ptr(),
                        pointer,
                        length,
                        flags,
                        None,
                        null_mut(),
                    )
                }
                _ => {
                    let flags = whole_or(call, next, 0);
                    igInputText(title.as_ptr(), pointer, buffer.len(), flags, None, null_mut())
                }
            }
        };
        if returns_change {
            call.returned.push((next - 1, Value::Bool(has_changed)));
        }
        let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
        Ok(Value::Text(String::from_utf8_lossy(&buffer[..end]).into()))
    }

    fn push_style(&self, number: i32, value: &Value) -> Result<()> {
        let takes_two = matches!(
            number as u32,
            ImGuiStyleVar_WindowPadding
                | ImGuiStyleVar_WindowMinSize
                | ImGuiStyleVar_WindowTitleAlign
                | ImGuiStyleVar_FramePadding
                | ImGuiStyleVar_ItemSpacing
                | ImGuiStyleVar_ItemInnerSpacing
                | ImGuiStyleVar_CellPadding
                | ImGuiStyleVar_ButtonTextAlign
                | ImGuiStyleVar_SelectableTextAlign
        );
        ensure!((0..ImGuiStyleVar_COUNT as i32).contains(&number), "no such style");
        // SAFETY: a frame is open, and the style takes as many numbers as are given.
        unsafe {
            match value {
                Value::Vector(_, [x, y, ..]) if takes_two => igPushStyleVar_Vec2(number, im2([*x, *y])),
                value if !takes_two => igPushStyleVar_Float(number, value.number()? as f32),
                _ => bail!("this style needs a vec2"),
            }
        }
        Ok(())
    }

    fn sorting(&self) -> Result<Value> {
        self.needs(Open::Table)?;
        // SAFETY: a table is open. The library returns null or valid orders, whose
        // count matches the array.
        let (is_dirty, orders) = unsafe {
            let sorting = igTableGetSortSpecs();
            if sorting.is_null() {
                return Ok(Value::Null);
            }
            let is_dirty = std::mem::replace(&mut (*sorting).SpecsDirty, false);
            let orders = match (*sorting).SpecsCount {
                0 => &[],
                count => std::slice::from_raw_parts((*sorting).Specs, count as usize),
            };
            let order = |order: &ImGuiTableColumnSortSpecs| (order.ColumnIndex.into(), order.SortDirection());
            (is_dirty, orders.iter().map(order).collect())
        };
        Ok(Native::value("UI::TableSortSpecs", 0, Sorting { is_dirty, orders }))
    }

    /// What a plugin does with a window's own list of shapes.
    pub fn draw_list(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        ensure!(
            self.open.iter().any(|open| matches!(open, Open::Window | Open::MainMenuBar)),
            "no window is open"
        );
        let color = |place: usize| -> Result<u32> {
            // SAFETY: only turns a color into a number.
            Ok(unsafe { igGetColorU32_Vec4(im4(call.get(place)?.vector()?)) })
        };
        let two = |place: usize| call.get(place)?.vector().map(|[x, y, ..]| im2([x, y]));
        // SAFETY: a frame and a window are open, so the list exists.
        unsafe {
            let list = igGetWindowDrawList();
            match name {
                "AddText" => {
                    let text = label(call.str(2)?);
                    let start = (*list).VtxBuffer.Size as usize;
                    ImDrawList_AddText_Vec2(list, two(0)?, color(1)?, text.as_ptr(), null());
                    paint(list, start..(*list).VtxBuffer.Size as usize, call.str(2)?);
                }
                "AddLine" => ImDrawList_AddLine(list, two(0)?, two(1)?, color(2)?, number_or(call, 3, 1.0)),
                "AddRect" | "AddRectFilled" => {
                    let [x, y, width, height] = call.get(0)?.vector()?;
                    let (least, most) = (im2([x, y]), im2([x + width, y + height]));
                    let rounding = number_or(call, 2, 0.0);
                    match name {
                        "AddRect" => {
                            ImDrawList_AddRect(
                                list,
                                least,
                                most,
                                color(1)?,
                                rounding,
                                0,
                                number_or(call, 3, 1.0),
                            );
                        }
                        _ => ImDrawList_AddRectFilled(list, least, most, color(1)?, rounding, 0),
                    }
                }
                "AddCircle" | "AddCircleFilled" => {
                    ImDrawList_AddCircleFilled(list, two(0)?, call.number(1)?, color(2)?, 0);
                }
                // A forgotten clip would outlive its window, so it is left out.
                "PushClipRect" | "PushClipRectFullScreen" | "PopClipRect" => {}
                _ => return Ok(None),
            }
        }
        Ok(Some(Value::Void))
    }

    fn draw_notices(&mut self, [width, height]: [f32; 2], seconds: f32) {
        self.notices.retain_mut(|(.., left)| {
            *left -= seconds;
            *left > 0.0
        });
        let mut bottom = height - 20.0;
        for (number, (title, text, color, _)) in self.notices.clone().iter().enumerate() {
            let flags = ImGuiWindowFlags_NoDecoration
                | ImGuiWindowFlags_NoInputs
                | ImGuiWindowFlags_AlwaysAutoResize
                | ImGuiWindowFlags_NoFocusOnAppearing;
            // SAFETY: a frame is open, and the window and the color end below.
            unsafe {
                let pivot = im2([1.0, 1.0]);
                igSetNextWindowPos(im2([width - 20.0, bottom]), ImGuiCond_Always as i32, pivot);
                igPushStyleColor_Vec4(ImGuiCol_WindowBg as i32, im4(*color));
                igBegin(c_text(&format!("##notice{number}")).as_ptr(), null_mut(), flags as i32);
                if !title.is_empty() {
                    self.text(title);
                }
                self.text(text);
                let mut size = im2([0.0; 2]);
                igGetWindowSize(&mut size);
                bottom -= size.y + 10.0;
                igEnd();
                igPopStyleColor(1);
            }
        }
    }

    /// Stay at the end of a list that grows, unless the user scrolled away from it.
    pub fn follow_end(&mut self) {
        // SAFETY: a window is open.
        unsafe {
            if igGetScrollY() >= igGetScrollMaxY() {
                igSetScrollHereY(1.0);
            }
        }
    }

    /// The windows of the library itself, which show how it works.
    pub fn show_debug_windows(&mut self, demo: &mut bool, metrics: &mut bool) {
        // SAFETY: a frame is open, and the values outlive the calls.
        unsafe {
            if *demo {
                igShowDemoWindow(demo);
            }
            if *metrics {
                igShowMetricsWindow(metrics);
            }
        }
    }

    /// A text that opens a page in the user's browser.
    fn link(&mut self, words: &str, address: &str) {
        self.wrapped_text(&format!("\\$59f{words}"));
        // SAFETY: a window is open, and the text before is its last item.
        let is_clicked = unsafe { igIsItemClicked(0) };
        if is_clicked && let Err(error) = super::network::browse(address) {
            self.notice("The page can't be opened", &format!("{error:#}"));
        }
    }

    /// The most common parts of Markdown: headings, lists, code and links.
    fn markdown(&mut self, source: &str) {
        for line in source.lines() {
            let line = line.trim_end();
            let (words, links) = plain_markdown(line);
            let heading = words.trim_start_matches('#');
            if heading.len() < words.len() && heading.starts_with(' ') {
                let size = if words.len() - heading.len() == 1 { 26.0 } else { 20.0 };
                let font = self.font(None, Some(size));
                // SAFETY: a window is open, and the font is taken back at once.
                unsafe { igPushFont(font) };
                self.wrapped_text(heading.trim());
                // SAFETY: as above.
                unsafe { igPopFont() };
            } else if let Some(item) =
                words.trim_start().strip_prefix(['-', '*']).filter(|item| item.starts_with(' '))
            {
                self.wrapped_text(&format!("  •{item}"));
            } else if words.is_empty() && links.is_empty() {
                // SAFETY: a window is open.
                unsafe { igSpacing() };
            } else if !matches!(&links[..], [(only, _)] if *only == words) {
                self.wrapped_text(&words);
            }
            for (words, address) in &links {
                self.link(words, address);
            }
        }
    }

    /// Whether the windows want what is typed.
    pub fn wants_keys(&self) -> bool {
        // SAFETY: only reads the context, which exists.
        self.is_overlay_shown && unsafe { (*igGetIO()).WantTextInput }
    }

    pub fn wants_mouse(&self) -> bool {
        // SAFETY: only reads the context, which exists.
        self.is_overlay_shown && unsafe { (*igGetIO()).WantCaptureMouse }
    }

    pub fn move_mouse(&mut self, [x, y]: [f32; 2]) {
        // SAFETY: the context exists, and events may come at any time on its thread.
        unsafe { ImGuiIO_AddMousePosEvent(igGetIO(), x / self.scale, y / self.scale) };
    }

    pub fn press_mouse(&mut self, button: i32, is_down: bool) {
        // SAFETY: as in `move_mouse`, and the buttons are among the first three.
        unsafe { ImGuiIO_AddMouseButtonEvent(igGetIO(), button.clamp(0, 2), is_down) };
    }

    pub fn turn_wheel(&mut self, lines: f32) {
        // SAFETY: as in `move_mouse`.
        unsafe { ImGuiIO_AddMouseWheelEvent(igGetIO(), 0.0, lines) };
    }

    pub fn press_key(&mut self, key: KeyCode, is_down: bool, text: &str) {
        let number = match key {
            KeyCode::Tab => ImGuiKey_Tab,
            KeyCode::ArrowLeft => ImGuiKey_LeftArrow,
            KeyCode::ArrowRight => ImGuiKey_RightArrow,
            KeyCode::ArrowUp => ImGuiKey_UpArrow,
            KeyCode::ArrowDown => ImGuiKey_DownArrow,
            KeyCode::Home => ImGuiKey_Home,
            KeyCode::End => ImGuiKey_End,
            KeyCode::Delete => ImGuiKey_Delete,
            KeyCode::Backspace => ImGuiKey_Backspace,
            KeyCode::Enter => ImGuiKey_Enter,
            KeyCode::NumpadEnter => ImGuiKey_KeypadEnter,
            KeyCode::Escape => ImGuiKey_Escape,
            KeyCode::ControlLeft | KeyCode::ControlRight => ImGuiMod_Ctrl,
            KeyCode::ShiftLeft | KeyCode::ShiftRight => ImGuiMod_Shift,
            KeyCode::KeyA => ImGuiKey_A,
            _ => ImGuiKey_None,
        };
        // SAFETY: as in `move_mouse`, with a key that the library knows.
        unsafe {
            let io = igGetIO();
            if number != ImGuiKey_None {
                ImGuiIO_AddKeyEvent(io, number as _, is_down);
            }
            if is_down && !text.chars().any(char::is_control) {
                ImGuiIO_AddInputCharactersUTF8(io, c_text(text).as_ptr());
            }
        }
    }
}

/// A line of Markdown without its marks, and the names and addresses of its links.
fn plain_markdown(line: &str) -> (String, Vec<(String, String)>) {
    let mut words = String::new();
    let mut links = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('[') {
        let link = rest[start + 1..].split_once("](").and_then(|(name, after)| {
            let (address, after) = after.split_once(')')?;
            (!name.contains('[')).then_some((name, address, after))
        });
        let Some((name, address, after)) = link else { break };
        // A picture is only shown by its name.
        words.push_str(rest[..start].trim_end_matches('!'));
        words.push_str(name);
        links.push((name.to_owned(), address.to_owned()));
        rest = after;
    }
    words.push_str(rest);
    (words.replace("**", "").replace('`', ""), links)
}

/// How the player sorted a table.
pub struct Sorting {
    pub is_dirty: bool,
    /// Each column with its direction.
    pub orders: Vec<(i64, i32)>,
}

/// Openplanet's look, from its `DefaultStyle.toml`.
fn set_style() {
    let colors = [
        (ImGuiCol_Text, 0xffffffff_u32),
        (ImGuiCol_TextDisabled, 0x7f7f7fff),
        (ImGuiCol_WindowBg, 0x202020fd),
        (ImGuiCol_ChildBg, 0xffffff00),
        (ImGuiCol_PopupBg, 0x1c1c1cfd),
        (ImGuiCol_Border, 0xcacaca00),
        (ImGuiCol_BorderShadow, 0x0f0f0f19),
        (ImGuiCol_FrameBg, 0x0f0f0fef),
        (ImGuiCol_FrameBgHovered, 0x566aff66),
        (ImGuiCol_FrameBgActive, 0x566affaa),
        (ImGuiCol_TitleBg, 0x1a1a1aff),
        (ImGuiCol_TitleBgActive, 0x282828ff),
        (ImGuiCol_MenuBarBg, 0x282828ff),
        (ImGuiCol_ScrollbarBg, 0x15151587),
        (ImGuiCol_ScrollbarGrab, 0x666666ff),
        (ImGuiCol_CheckMark, 0x566affff),
        (ImGuiCol_SliderGrab, 0x5767ffff),
        (ImGuiCol_SliderGrabActive, 0x566affff),
        (ImGuiCol_Button, 0x566aff66),
        (ImGuiCol_ButtonHovered, 0x566affff),
        (ImGuiCol_ButtonActive, 0x394cabff),
        (ImGuiCol_Header, 0x566aff4f),
        (ImGuiCol_HeaderHovered, 0x566affcc),
        (ImGuiCol_HeaderActive, 0x566affff),
        (ImGuiCol_Separator, 0xbabababf),
        (ImGuiCol_Tab, 0x424cb1db),
        (ImGuiCol_TabHovered, 0x566affcc),
        (ImGuiCol_TabActive, 0x4a57ceff),
        (ImGuiCol_TableHeaderBg, 0x0f0f0fa5),
        (ImGuiCol_TableBorderStrong, 0x0f0f0fff),
        (ImGuiCol_TableRowBg, 0x2b2b2ba0),
        (ImGuiCol_TableRowBgAlt, 0x242424a0),
    ];
    // SAFETY: the context was just made, and the colors are below the library's count.
    unsafe {
        let style = &mut *igGetStyle();
        for (color, value) in colors {
            style.Colors[color as usize] = im4(value.to_be_bytes().map(|part| f32::from(part) / 255.0));
        }
        style.WindowPadding = im2([16.0; 2]);
        style.WindowRounding = 3.0;
        style.ChildRounding = 2.0;
        style.FrameRounding = 3.0;
        style.GrabRounding = 2.0;
        style.WindowBorderSize = 0.0;
        style.ScrollbarSize = 14.0;
        style.ScrollbarRounding = 2.0;
        style.ItemSpacing = im2([10.0, 6.0]);
        style.FramePadding = im2([7.0, 4.0]);
        style.IndentSpacing = 22.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letters_of_a_label_are_found_among_other_shapes() {
        let letter = |place: f32| [[place, 0.0], [place, 1.0], [place, 2.0], [place, 3.0]];
        // A frame with three corners, a value, and a label whose end is cut off.
        let mut corners = vec![[0.0, 0.0]; 3];
        [5.0, 7.0, 5.0, 6.0].iter().for_each(|place| corners.extend(letter(*place)));
        let wanted = [[5.0, 0.0], [6.0, 0.0], [8.0, 0.0]];
        assert_eq!(longest_match(&corners, &wanted), Some((11, 2)));
        assert_eq!(longest_match(&corners, &[[9.0, 0.0]]), None);
    }
}
