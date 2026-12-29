//! Turns the controls that are visible into what to draw.

use gearbox_maniascript::library::translated;

use crate::Outside;
use crate::control::{Control, Fit, Kind};
use crate::world::World;

/// How far a screen of 16 by 9 reaches from its middle, in units of the menu.
const HALF_SCREEN: [f32; 2] = [160., 90.];
/// How much higher than its size a line of text is.
const LINE_EXTRA: f32 = 2.;
/// How far below the middle of a line that of its capital letters is, in lines.
const CAPITALS_BELOW: f32 = 0.0235;

/// The left bottom corner and the right top one, in units of the menu.
pub type Area = [f32; 4];

#[derive(Clone, Debug)]
pub struct Picture {
    /// From the left top corner clockwise.
    pub corners: [[f32; 2]; 4],
    /// Empty for a plain colour.
    pub image: String,
    pub mask: String,
    pub fit: Fit,
    /// The size of the area before it is turned, for keeping the ratio.
    pub size: [f32; 2],
    pub is_added: bool,
    /// Whether only the shape of the picture counts, painted in the colour.
    pub is_painted: bool,
    pub color: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    /// The left end of the line, half way up its capital letters.
    pub place: [f32; 2],
    pub size: f32,
    /// How wide the letters are of what they should be. Long lines get narrow ones.
    pub stretch: f32,
    pub rotation: f32,
    pub font: String,
    pub slope: f32,
    pub color: [f32; 4],
    pub has_shadow: bool,
}

#[derive(Clone, Debug)]
pub enum Shape {
    Picture(Picture),
    Line(Line),
    /// A view of a menu scene, by the control that shows it.
    Scene(u32, Area),
}

#[derive(Clone, Debug)]
pub struct Drawn {
    pub shape: Shape,
    pub clip: Option<Area>,
}

/// Something under the pointer that a script hears about.
pub struct Hot {
    pub control: u32,
    corners: [[f32; 2]; 4],
    clip: Option<Area>,
}

impl Hot {
    pub fn contains(&self, [x, y]: [f32; 2]) -> bool {
        let is_clipped = self
            .clip
            .is_some_and(|[left, bottom, right, top]| x < left || x > right || y < bottom || y > top);
        let is_inside = (0..4).all(|at| {
            let ([ax, ay], [bx, by]) = (self.corners[at], self.corners[(at + 1) % 4]);
            (bx - ax) * (y - ay) - (by - ay) * (x - ax) <= 0.
        });
        is_inside && !is_clipped
    }
}

/// Where a control's insides are.
#[derive(Clone, Copy)]
struct Space {
    origin: [f32; 2],
    scale: f32,
    /// Clockwise, in degrees.
    rotation: f32,
    opacity: f32,
    clip: Option<Area>,
    view: View,
}

/// The part of the screen that a page is for.
#[derive(Clone, Copy)]
struct View {
    middle: [f32; 2],
    /// How far it reaches from its middle.
    reach: [f32; 2],
}

impl View {
    /// The whole screen, or the part of one of those who share it, counted from one.
    fn new([right, top]: [f32; 2], screens: usize, screen: usize) -> Self {
        if screen == 0 || screens < 2 {
            return Self { middle: [0.; 2], reach: [right, top] };
        }
        let (column, row) = ((screen - 1) % 2, (screen - 1) / 2);
        let x = if column == 0 { -right / 2. } else { right / 2. };
        if screens == 2 {
            return Self { middle: [x, 0.], reach: [right / 2., top] };
        }
        let y = if row == 0 { top / 2. } else { -top / 2. };
        Self { middle: [x, y], reach: [right / 2., top / 2.] }
    }

    fn area(&self) -> Area {
        let ([x, y], [right, top]) = (self.middle, self.reach);
        [x - right, y - top, x + right, y + top]
    }

    /// Stretch a place from a screen of 16 by 9 to this one. A picture as large as the screen is cut to it.
    fn stretch(&self, corners: [[f32; 2]; 4], is_picture: bool) -> [[f32; 2]; 4] {
        let [mut x, mut y] = [self.reach[0] / HALF_SCREEN[0], self.reach[1] / HALF_SCREEN[1]];
        let [left, bottom, right, top] = bounds(corners);
        let covers = right - left >= HALF_SCREEN[0] * 2. && top - bottom >= HALF_SCREEN[1] * 2.;
        if is_picture && covers {
            (x, y) = (x.max(y), x.max(y));
        }
        let [middle_x, middle_y] = self.middle;
        corners.map(|corner| [middle_x + (corner[0] - middle_x) * x, middle_y + (corner[1] - middle_y) * y])
    }
}

impl Space {
    fn at(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let (sin, cos) = (-self.rotation).to_radians().sin_cos();
        let (x, y) = (x * self.scale, y * self.scale);
        [self.origin[0] + x * cos - y * sin, self.origin[1] + x * sin + y * cos]
    }
}

/// Everything to draw from back to front, and what the pointer can touch from front to back.
pub fn draw(world: &mut World, edges: [f32; 2]) -> (Vec<Drawn>, Vec<Hot>) {
    let mut canvas = Canvas { drawn: Vec::new(), hot: Vec::new() };
    let screens = world.playground.as_ref().map_or(0, |playground| playground.screens);
    let mut outermost = Vec::new();
    for layer in world.layers.iter().filter(|layer| world.shows(layer)) {
        let Some(root) = world.controls.get(&layer.root) else { continue };
        let view = View::new(edges, screens, layer.screen);
        let clip = (view.middle != [0.; 2]).then(|| view.area());
        let space = Space { origin: view.middle, scale: 1., rotation: 0., opacity: 1., clip, view };
        outermost.extend(root.children.iter().map(|control| (*control, space)));
    }
    canvas.pile(world, outermost);
    let Canvas { drawn, mut hot } = canvas;
    hot.reverse();
    (drawn, hot)
}

struct Canvas {
    drawn: Vec<Drawn>,
    hot: Vec<Hot>,
}

impl Canvas {
    /// Draw what is on the same level. Whatever is in a frame stays together with it.
    fn pile(&mut self, world: &mut World, mut controls: Vec<(u32, Space)>) {
        let depth = |id: &u32| world.controls.get(id).map_or(0., |control| control.z);
        controls.sort_by(|(a, _), (b, _)| depth(a).total_cmp(&depth(b)));
        for (control, space) in controls {
            self.control(world, control, space);
        }
    }

    fn control(&mut self, world: &mut World, id: u32, outer: Space) {
        let Some(control) = world.controls.get(&id).filter(|control| control.is_visible) else {
            return;
        };
        let mut space = Space {
            origin: outer.at(control.position),
            scale: outer.scale * control.scale,
            rotation: outer.rotation + control.rotation,
            ..outer
        };
        if control.is_frame() {
            space.opacity *= control.opacity;
            if control.size != [0.; 2] {
                space.clip = Some(narrowed(space.clip, bounds(corners(control, &space))));
                if space.clip.is_some_and(|[left, bottom, right, top]| left >= right || bottom >= top) {
                    return;
                }
            }
            let [left, up] = control.shown_scroll;
            space.origin = space.at([-left, up]);
            let children = control.children.iter().map(|child| (*child, space)).collect();
            return self.pile(world, children);
        }
        let control = control.clone();
        let mut corners = corners(&control, &space);
        if control.is_fullscreen {
            corners = space.view.stretch(corners, !control.image.is_empty());
        }
        let area = bounds(corners);
        let is_outside = space.clip.is_some_and(|[left, bottom, right, top]| {
            area[2] < left || area[0] > right || area[3] < bottom || area[1] > top
        });
        if is_outside && control.kind != Kind::Label {
            return;
        }
        if control.has_events || control.kind == Kind::Entry {
            self.hot.push(Hot { control: id, corners, clip: space.clip });
        }
        if space.opacity * control.opacity <= 0.001 {
            return;
        }
        match control.kind {
            Kind::Quad => self.quad(world, id, &control, corners, &space),
            Kind::Label | Kind::Entry => self.label(world, id, &control, &space),
            // The small ones show cars that nobody has here.
            Kind::Camera if control.is_fullscreen => self.push(Shape::Scene(id, area), &space),
            _ => {}
        }
    }

    fn push(&mut self, shape: Shape, space: &Space) {
        self.drawn.push(Drawn { shape, clip: space.clip });
    }

    fn quad(&mut self, world: &World, id: u32, control: &Control, corners: [[f32; 2]; 4], space: &Space) {
        let is_focused = world.focused == id;
        let opacity = control.opacity * space.opacity;
        let picture = |image: &str, is_painted: bool, [r, g, b]: [f32; 3], opacity: f32| Picture {
            corners,
            image: image.into(),
            mask: control.mask.clone(),
            fit: control.fit,
            size: control.size,
            is_added: control.is_added,
            is_painted,
            color: [r, g, b, opacity],
        };
        let background = control.focus_background.filter(|_| is_focused).or(control.background);
        if let Some([r, g, b, cover]) = background
            && control.image.is_empty()
        {
            self.push(Shape::Picture(picture("", false, [r, g, b], cover * opacity)), space);
        }
        let image =
            if is_focused && !control.focus_image.is_empty() { &control.focus_image } else { &control.image };
        if !image.is_empty() {
            let color = control.colorize.unwrap_or(control.modulate);
            self.push(Shape::Picture(picture(image, control.colorize.is_some(), color, opacity)), space);
        }
    }

    fn label(&mut self, world: &mut World, id: u32, control: &Control, space: &Space) {
        let mut text = control.text.clone();
        if control.format.as_str().to_lowercase().ends_with("password") {
            text = "•".repeat(text.chars().count());
        }
        if control.kind == Kind::Entry && world.focused == id && world.now / 500 % 2 == 0 {
            text.push('|');
        }
        let text = translated(&text);
        if text.is_empty() {
            return;
        }
        let lines = lines(&mut *world.outside, control, text);
        let line_height = line_height(control);
        let [share_x, share_y] = control.anchor();
        let height = line_height * lines.len() as f32;
        let top = height * (1. - share_y);
        let [r, g, b] = control.text_color;
        for (at, line) in lines.into_iter().enumerate() {
            let width = world.outside.text_width(&control.font, &line, control.text_size);
            let mut y = top - (at as f32 + 0.5) * line_height;
            if !control.is_letter_centered {
                y -= CAPITALS_BELOW * line_height;
            }
            let limit = control.size[0];
            let stretch = if limit > 0. && width > limit { limit / width } else { 1. };
            let place = space.at([-width * stretch * share_x, y]);
            self.push(
                Shape::Line(Line {
                    text: line,
                    place,
                    // The whole height is scaled, with what the game adds to the size.
                    size: (control.text_size + LINE_EXTRA) * space.scale - LINE_EXTRA,
                    stretch,
                    rotation: space.rotation,
                    font: control.font.clone(),
                    slope: control.slope,
                    color: [r, g, b, control.opacity * space.opacity],
                    has_shadow: control.has_shadow,
                }),
                space,
            );
        }
    }
}

/// The height of a line of a label, in units of the menu.
pub fn line_height(control: &Control) -> f32 {
    (control.text_size + LINE_EXTRA) * control.line_spacing.max(0.1)
}

pub fn text_size(outside: &mut dyn Outside, control: &Control, text: &str) -> [f32; 2] {
    let text = format!("{}{}", control.prefix, translated(text));
    let widths = text.split('\n').map(|line| outside.text_width(&control.font, line, control.text_size));
    let width = widths.fold(0., f32::max);
    let count =
        if control.breaks_lines { lines(outside, control, &text).len() } else { text.split('\n').count() };
    [width, count as f32 * line_height(control)]
}

/// The lines of a label, broken where they get longer than it is wide.
pub fn lines(outside: &mut dyn Outside, control: &Control, text: &str) -> Vec<String> {
    let limit = control.size[0];
    let prefix = &control.prefix;
    let mut width =
        |text: &str| outside.text_width(&control.font, &format!("{prefix}{text}"), control.text_size);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if !control.breaks_lines || limit <= 0. {
            lines.push(paragraph.to_owned());
            continue;
        }
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if !line.is_empty() && width(&longer) > limit {
                lines.push(std::mem::replace(&mut line, word.to_owned()));
            } else {
                line = longer;
            }
        }
        lines.push(line);
    }
    let most =
        if control.breaks_lines && control.most_lines <= 1 { usize::MAX } else { control.most_lines.max(1) };
    let is_cut = lines.len() > most;
    lines.truncate(most);
    let last = lines.len().saturating_sub(1);
    for (at, line) in lines.iter_mut().enumerate() {
        let is_shortened = control.ends_with_dots && limit > 0.;
        if is_shortened && (width(line) > limit || (is_cut && at == last)) {
            while !line.is_empty() && width(&format!("{line}…")) > limit {
                line.pop();
            }
            line.truncate(line.trim_end().len());
            line.push('…');
        }
        line.insert_str(0, prefix);
    }
    lines
}

/// The corners of a control's area from the left top one clockwise.
fn corners(control: &Control, space: &Space) -> [[f32; 2]; 4] {
    let [width, height] = control.size;
    let [share_x, share_y] = control.anchor();
    let (left, bottom) = (-width * share_x, -height * share_y);
    let spots = [[0., 1.], [1., 1.], [1., 0.], [0., 0.]];
    let mut corners = [[0.; 2]; 4];
    for (at, [x, y]) in spots.into_iter().enumerate() {
        let spot = match control.corners {
            Some(pins) => [width / 2. * pins[at][0], height / 2. * pins[at][1]],
            None => [left + width * x, bottom + height * y],
        };
        corners[at] = space.at(spot);
    }
    corners
}

fn bounds(corners: [[f32; 2]; 4]) -> Area {
    let mut area = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for [x, y] in corners {
        area = [area[0].min(x), area[1].min(y), area[2].max(x), area[3].max(y)];
    }
    area
}

fn narrowed(clip: Option<Area>, area: Area) -> Area {
    match clip {
        Some(clip) => {
            [area[0].max(clip[0]), area[1].max(clip[1]), area[2].min(clip[2]), area[3].min(clip[3])]
        }
        None => area,
    }
}
