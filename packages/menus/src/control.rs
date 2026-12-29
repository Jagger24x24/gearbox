//! What pages are made of.

use gearbox_maniascript::Symbol;
use gearbox_maniascript::library;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Frame,
    Quad,
    Label,
    Entry,
    /// A view of a scene.
    Camera,
    /// Something that is only there to be asked about.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Stretch,
    /// Show all of the picture inside the area.
    Inside,
    /// Fill the area and cut off the rest.
    Cut,
}

#[derive(Clone, Debug)]
pub struct Control {
    pub kind: Kind,
    pub class: Symbol,
    pub layer: u32,
    pub parent: u32,
    pub children: Vec<u32>,
    pub name: String,
    pub classes: Vec<String>,
    /// The `data-` attributes, without `data-`.
    pub data: Vec<(String, String)>,

    pub position: [f32; 2],
    pub z: f32,
    pub size: [f32; 2],
    pub scale: f32,
    /// Clockwise, in degrees.
    pub rotation: f32,
    /// -1 for left, 0 for the middle and 1 for right.
    pub horizontal: i8,
    /// 1 for top, 0 for the middle and -1 for the bottom.
    pub vertical: i8,
    /// Whether the middle is that of the small letters.
    pub is_letter_centered: bool,
    pub is_visible: bool,
    pub is_fullscreen: bool,
    pub has_events: bool,

    pub image: String,
    pub focus_image: String,
    pub mask: String,
    pub fit: Fit,
    pub is_added: bool,
    pub colorize: Option<[f32; 3]>,
    pub modulate: [f32; 3],
    pub background: Option<[f32; 4]>,
    pub focus_background: Option<[f32; 4]>,
    pub opacity: f32,
    /// How far the corners are from where they would be, for shapes that aren't rectangles.
    pub corners: Option<[[f32; 2]; 4]>,

    /// How far a frame's insides are moved to the left and up, and how far that is shown so far.
    pub scroll: [f32; 2],
    pub shown_scroll: [f32; 2],
    pub scroll_limits: [[f32; 2]; 2],
    /// How far one step goes.
    pub scroll_grid: [f32; 2],

    pub text: String,
    pub text_size: f32,
    pub text_color: [f32; 3],
    pub font: String,
    pub prefix: String,
    pub most_lines: usize,
    pub breaks_lines: bool,
    pub has_shadow: bool,
    pub slope: f32,
    pub line_spacing: f32,
    pub ends_with_dots: bool,
    pub format: Symbol,
}

impl Control {
    pub fn new(kind: Kind, tag: &str, layer: u32, parent: u32) -> Self {
        let class = match (kind, tag) {
            (Kind::Frame, _) => "CMlFrame",
            (Kind::Quad, _) => "CMlQuad",
            (Kind::Label, _) => "CMlLabel",
            (Kind::Entry, "textedit") => "CMlTextEdit",
            (Kind::Entry, _) => "CMlEntry",
            (Kind::Camera, _) => "CMlCamera",
            (Kind::Other, _) => "CMlControl",
        };
        Self {
            kind,
            class: Symbol::new(class),
            layer,
            parent,
            children: Vec::new(),
            name: String::new(),
            classes: Vec::new(),
            data: Vec::new(),
            position: [0.; 2],
            z: 0.,
            size: [0.; 2],
            scale: 1.,
            rotation: 0.,
            horizontal: -1,
            vertical: 1,
            is_letter_centered: false,
            is_visible: true,
            is_fullscreen: false,
            has_events: false,
            image: String::new(),
            focus_image: String::new(),
            mask: String::new(),
            fit: Fit::Stretch,
            is_added: false,
            colorize: None,
            modulate: [1.; 3],
            background: None,
            focus_background: None,
            opacity: 1.,
            corners: None,
            scroll: [0.; 2],
            shown_scroll: [0.; 2],
            scroll_limits: [[0.; 2]; 2],
            scroll_grid: [1.; 2],
            text: String::new(),
            text_size: 3.,
            text_color: [1.; 3],
            font: String::new(),
            prefix: String::new(),
            most_lines: 1,
            breaks_lines: false,
            has_shadow: false,
            slope: 0.,
            line_spacing: 1.,
            ends_with_dots: false,
            format: Symbol::new("ETextFormat::Basic"),
        }
    }

    /// Take over an attribute of the page. Unknown ones don't matter for what is shown.
    pub fn set(&mut self, name: &str, value: &str) {
        if let Some(name) = name.strip_prefix("data-") {
            self.set_data(name, value);
            return;
        }
        match name {
            "id" => self.name = value.into(),
            "class" => self.classes = value.split_whitespace().map(Into::into).collect(),
            "pos" | "posn" => {
                let parts = numbers(value);
                if let [x, y, ..] = parts[..] {
                    self.position = [x, y];
                }
                if let [_, _, z] = parts[..] {
                    self.z = z;
                }
            }
            "z-index" => self.z = number(value),
            "size" | "sizen" => {
                if let [width, height, ..] = numbers(value)[..] {
                    self.size = [width, height];
                }
            }
            "scale" => self.scale = number(value),
            "rot" => self.rotation = number(value),
            "halign" => self.horizontal = horizontal(value),
            "valign" => {
                self.vertical = vertical(value);
                self.is_letter_centered = value == "center2";
            }
            "hidden" => self.is_visible = !is_on(value),
            "fullscreen" => self.is_fullscreen = is_on(value),
            "scriptevents" => self.has_events = is_on(value),
            "image" => self.image = value.into(),
            "imagefocus" => self.focus_image = value.into(),
            "alphamask" => self.mask = value.into(),
            "keepratio" => self.fit = fit(value),
            "blend" => self.is_added = value == "add",
            "colorize" => self.colorize = (!value.is_empty()).then(|| color(value)),
            "modulatecolor" => self.modulate = color(value),
            "bgcolor" => self.background = background(value),
            "bgcolorfocus" => self.focus_background = background(value),
            "opacity" => self.opacity = number(value),
            "pincorners" => self.corners = corners(value),
            "text" | "default" => self.text = value.into(),
            "textsize" => self.text_size = number(value),
            "textcolor" => self.text_color = color(value),
            "textfont" => self.font = value.into(),
            "textprefix" => self.prefix = value.into(),
            "maxline" | "maxlength_lines" => self.most_lines = number(value) as usize,
            "autonewline" => self.breaks_lines = is_on(value),
            "textemboss" => self.has_shadow = is_on(value),
            "italicslope" => self.slope = number(value),
            "linespacing" => self.line_spacing = number(value),
            "appendellipsis" => self.ends_with_dots = is_on(value),
            "textformat" => {
                let name = value[..value.len().min(1)].to_uppercase() + value.get(1..).unwrap_or_default();
                self.format = Symbol::new(&format!("ETextFormat::{name}"));
            }
            _ => {}
        }
    }

    pub fn scroll_to(&mut self, place: [f32; 2]) {
        let [least, most] = self.scroll_limits;
        self.scroll = [0, 1].map(|axis| place[axis].min(most[axis]).max(least[axis]));
    }

    /// Bring what is shown closer to where the scrolling goes.
    pub fn follow_scroll(&mut self) {
        for (shown, wanted) in self.shown_scroll.iter_mut().zip(self.scroll) {
            let rest = wanted - *shown;
            *shown = if rest.abs() < 0.05 { wanted } else { *shown + rest * 0.25 };
        }
    }

    pub fn data(&self, name: &str) -> Option<&str> {
        self.data.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }

    pub fn set_data(&mut self, name: &str, value: &str) {
        match self.data.iter_mut().find(|(known, _)| known == name) {
            Some((_, known)) => *known = value.into(),
            None => self.data.push((name.into(), value.into())),
        }
    }

    /// Where the anchor is in the area, from its left bottom corner, as shares of the size.
    pub fn anchor(&self) -> [f32; 2] {
        [f32::from(self.horizontal + 1) / 2., f32::from(self.vertical + 1) / 2.]
    }
}

/// A color like `f80`, or like `<1., 0.5, 0.>` as scripts write one.
fn color(text: &str) -> [f32; 3] {
    let Some(parts) = text.trim().strip_prefix('<').and_then(|rest| rest.strip_suffix('>')) else {
        return library::color(text);
    };
    let mut parts = parts.split(',').map(number);
    std::array::from_fn(|_| parts.next().unwrap_or(0.))
}

pub fn number(text: &str) -> f32 {
    text.trim().parse().unwrap_or(0.)
}

pub fn numbers(text: &str) -> Vec<f32> {
    text.split_whitespace().map(number).collect()
}

pub fn is_on(text: &str) -> bool {
    matches!(text.trim(), "1" | "true" | "True")
}

pub fn horizontal(name: &str) -> i8 {
    match name {
        "center" | "HCenter" => 0,
        "right" | "Right" => 1,
        _ => -1,
    }
}

pub fn vertical(name: &str) -> i8 {
    match name {
        "center" | "center2" | "VCenter" | "VCenter2" => 0,
        "bottom" | "Bottom" => -1,
        _ => 1,
    }
}

pub fn fit(name: &str) -> Fit {
    match name {
        "fit" | "Fit" => Fit::Inside,
        "clip" | "Clip" => Fit::Cut,
        _ => Fit::Stretch,
    }
}

/// A colour with a fourth part, which is how much it covers.
pub fn background(text: &str) -> Option<[f32; 4]> {
    let digits = text.trim();
    if digits.is_empty() {
        return None;
    }
    let cover = match digits.len() {
        4 => u8::from_str_radix(&digits[3..], 16).map(|digit| f32::from(digit) / 15.),
        8 => u8::from_str_radix(&digits[6..], 16).map(|digits| f32::from(digits) / 255.),
        _ => Ok(1.),
    };
    let [r, g, b] = color(if digits.len() == 4 { &digits[..3] } else { digits });
    Some([r, g, b, cover.unwrap_or(1.)])
}

/// `<x,y>:<x,y>:<x,y>:<x,y>`, from the left top corner clockwise, in halves of the size.
fn corners(text: &str) -> Option<[[f32; 2]; 4]> {
    let mut corners = [[0.; 2]; 4];
    let mut parts = text.split(':');
    for corner in &mut corners {
        let (x, y) = parts.next()?.trim_matches(['<', '>']).split_once(',')?;
        *corner = [number(x), number(y)];
    }
    Some(corners)
}
