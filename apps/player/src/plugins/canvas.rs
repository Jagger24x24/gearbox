//! Openplanet's `nvg` functions: shapes, texts and pictures drawn straight onto the screen.

use std::collections::HashMap;

use ab_glyph::{Font as _, FontRef, FontVec, GlyphId, ScaleFont};
use anyhow::{Context, Result, bail, ensure};
use gearbox_script::{Call, Native, Value};
use glam::{Affine2, Vec2};
use lyon_tessellation::math::point;
use lyon_tessellation::path::Path;
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex, LineCap, LineJoin, StrokeOptions,
    StrokeTessellator, StrokeVertex, VertexBuffers,
};

use super::painter::{Drawing, GRADIENT, LETTER, LETTERS, PICTURE, Painter, Vertex, WHITE};

const ATLAS: u32 = 1024;
/// The largest size at which letters are kept, in pixels. Larger ones are stretched.
const LARGEST_LETTER: f32 = 220.0;
const CIRCLE_STEPS: usize = 64;
const CURVE_STEPS: usize = 24;

// The game's numbers for where a text is from its place.
const CENTER: i64 = 2;
const RIGHT: i64 = 4;
const TOP: i64 = 8;
const MIDDLE: i64 = 16;
const BOTTOM: i64 = 32;

const HOLE: i64 = 2;

#[derive(Clone, Copy)]
pub enum Paint {
    Color([f32; 4]),
    Gradient { to_shape: Affine2, shape: [f32; 4], inner: [f32; 4], outer: [f32; 4] },
    Picture { to_picture: Affine2, texture: usize, color: [f32; 4] },
}

#[derive(Clone, Copy)]
struct State {
    transform: Affine2,
    fill: Paint,
    stroke: Paint,
    width: f32,
    cap: LineCap,
    join: LineJoin,
    miter: f32,
    alpha: f32,
    scissor: Option<[f32; 4]>,
    font: usize,
    size: f32,
    align: i64,
    line_height: f32,
    letter_spacing: f32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            transform: Affine2::IDENTITY,
            fill: Paint::Color([1.0; 4]),
            stroke: Paint::Color([0.0, 0.0, 0.0, 1.0]),
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            alpha: 1.0,
            scissor: None,
            font: 0,
            size: 16.0,
            align: 0,
            line_height: 1.0,
            letter_spacing: 0.0,
        }
    }
}

#[derive(Default)]
struct Line {
    points: Vec<Vec2>,
    is_closed: bool,
    is_hole: bool,
}

struct Letter {
    /// In the atlas, or missing if the letter is empty.
    source: Option<[f32; 4]>,
    /// The left top corner and the size, from the letter's place on the line.
    area: [f32; 4],
}

type LetterKey = (usize, GlyphId, u32);

#[derive(Default)]
pub struct Canvas {
    fonts: Vec<FontVec>,
    state: State,
    saved: Vec<State>,
    path: Vec<Line>,
    letters: HashMap<LetterKey, Letter>,
    pixels: Vec<u8>,
    /// The next free place in the atlas, and the height of its row.
    shelf: [u32; 3],
    has_new_letters: bool,
    is_full: bool,
    icons: Option<usize>,
}

/// NanoVG's sizes are those of a letter's square, but only for the letters: lines and the places on them go
/// by the size as the whole height, just like here.
fn em_scale(font: &FontVec) -> f32 {
    font.units_per_em().map_or(1.0, |units| font.height_unscaled() / units)
}

fn point_at(call: &Call, place: usize) -> Result<(Vec2, usize)> {
    match call.get(place)? {
        Value::Vector(_, [x, y, ..]) => Ok((Vec2::new(*x, *y), place + 1)),
        _ => Ok((Vec2::new(call.number(place)?, call.number(place + 1)?), place + 2)),
    }
}

fn paint_value(paint: Paint) -> Value {
    Native::value("nvg::Paint", 0, paint)
}

impl Canvas {
    /// The first font is the one that texts have at first.
    pub fn new(font: Vec<u8>, icons: Option<Vec<u8>>) -> Result<Self> {
        let mut canvas = Self::default();
        canvas.add_font(font)?;
        canvas.icons = icons.and_then(|icons| canvas.add_font(icons).ok());
        canvas.clear_letters();
        Ok(canvas)
    }

    pub fn add_font(&mut self, data: Vec<u8>) -> Result<usize> {
        self.fonts.push(FontVec::try_from_vec(data).context("not a font")?);
        Ok(self.fonts.len() - 1)
    }

    /// Every plugin starts with a fresh state.
    pub fn begin(&mut self) {
        self.state = State::default();
        self.saved.clear();
        self.path.clear();
    }

    /// Bring new letters to the graphics card, once the plugins are done.
    pub fn finish(&mut self, painter: &mut Painter) {
        if self.has_new_letters {
            painter.replace_texture(LETTERS, [ATLAS, ATLAS], &self.pixels);
            self.has_new_letters = false;
        }
        if self.is_full {
            self.clear_letters();
        }
    }

    fn clear_letters(&mut self) {
        self.letters.clear();
        self.pixels = vec![0; (ATLAS * ATLAS * 4) as usize];
        self.shelf = [0, 0, 0];
        self.is_full = false;
    }

    /// Do what the function `nvg::<name>` does.
    pub fn call(&mut self, drawing: &mut Drawing, name: &str, call: &mut Call) -> Result<Option<Value>> {
        let state = &mut self.state;
        match name {
            "Save" => {
                ensure!(self.saved.len() < 100, "too many saved states");
                self.saved.push(*state);
            }
            "Restore" => *state = self.saved.pop().unwrap_or_default(),
            "Reset" => *state = State::default(),
            "ResetTransform" => state.transform = Affine2::IDENTITY,
            "Translate" => state.transform *= Affine2::from_translation(point_at(call, 0)?.0),
            "Rotate" => state.transform *= Affine2::from_angle(call.number(0)?),
            "Scale" => {
                let scale = match call.arguments.len() {
                    1 if !matches!(call.get(0)?, Value::Vector(..)) => Vec2::splat(call.number(0)?),
                    _ => point_at(call, 0)?.0,
                };
                state.transform *= Affine2::from_scale(scale);
            }
            "SkewX" => {
                let skew = glam::Mat2::from_cols(Vec2::X, Vec2::new(call.number(0)?.tan(), 1.0));
                state.transform *= Affine2::from_mat2(skew);
            }
            "SkewY" => {
                let skew = glam::Mat2::from_cols(Vec2::new(1.0, call.number(0)?.tan()), Vec2::Y);
                state.transform *= Affine2::from_mat2(skew);
            }
            "CurrentTransform" => return Ok(Some(Native::value("mat3", 0, state.transform))),
            "Transform" | "SetTransform" => {
                let Value::Native(native) = call.get(0)? else { bail!("not a matrix") };
                let transform = *native.data::<Affine2>().context("not a matrix")?;
                state.transform = if name == "Transform" { state.transform * transform } else { transform };
            }
            "GlobalAlpha" => state.alpha = call.number(0)?,
            "FillColor" => state.fill = Paint::Color(call.get(0)?.vector()?),
            "StrokeColor" => state.stroke = Paint::Color(call.get(0)?.vector()?),
            "FillPaint" => state.fill = Self::placed_paint(state, call)?,
            "StrokePaint" => state.stroke = Self::placed_paint(state, call)?,
            "StrokeWidth" => state.width = call.number(0)?,
            "MiterLimit" => state.miter = call.number(0)?.max(1.0),
            "LineCap" => {
                state.cap = match call.whole(0)? {
                    1 => LineCap::Round,
                    2 => LineCap::Square,
                    _ => LineCap::Butt,
                };
            }
            "LineJoin" => {
                state.join = match call.whole(0)? {
                    1 => LineJoin::Round,
                    3 => LineJoin::Bevel,
                    _ => LineJoin::Miter,
                };
            }
            "Scissor" | "IntersectScissor" => {
                let (start, next) = point_at(call, 0)?;
                let (size, _) = point_at(call, next)?;
                let area = Self::placed_area(state, start, size);
                state.scissor = Some(match state.scissor {
                    Some(old) if name == "IntersectScissor" => {
                        [area[0].max(old[0]), area[1].max(old[1]), area[2].min(old[2]), area[3].min(old[3])]
                    }
                    _ => area,
                });
            }
            "ResetScissor" => state.scissor = None,
            "LinearGradient" | "RadialGradient" | "BoxGradient" => return gradient(name, call).map(Some),
            "TexturePattern" => {
                let (origin, next) = point_at(call, 0)?;
                let (size, next) = point_at(call, next)?;
                let Value::Native(native) = call.get(next + 1)? else { bail!("no texture") };
                let (angle, texture) = (call.number(next)?, native.number as usize);
                let placed = Affine2::from_scale_angle_translation(size, angle, origin);
                let color = [1.0, 1.0, 1.0, call.number(next + 2)?];
                return Ok(Some(paint_value(Paint::Picture {
                    to_picture: placed.inverse(),
                    texture,
                    color,
                })));
            }
            "FontFace" => state.font = call.whole(0)?.clamp(0, self.fonts.len() as i64 - 1) as usize,
            "FontSize" => state.size = call.number(0)?,
            "FontBlur" => {}
            "TextAlign" => state.align = call.whole(0)?,
            "TextLineHeight" => state.line_height = call.number(0)?,
            "TextLetterSpacing" => state.letter_spacing = call.number(0)?,
            "Text" => {
                let (place, next) = point_at(call, 0)?;
                let width = self.text(drawing, place, call.str(next)?);
                return Ok(Some(Value::Float(place.x + width)));
            }
            "TextBox" => {
                let (place, next) = point_at(call, 0)?;
                let (width, text) = (call.number(next)?, call.str(next + 1)?);
                self.text_box(drawing, place, width, text);
            }
            "TextBounds" => {
                let text = call.arguments.last().context("no text")?.str()?;
                let size = Vec2::new(self.text_width(text), self.line_height());
                return Ok(Some(Value::vec2(size.into())));
            }
            "TextBoxBounds" => {
                let (width, text) = (call.number(0)?, call.str(1)?);
                let lines = self.wrapped(text, width);
                let widest = lines.iter().map(|line| self.text_width(line)).fold(0.0, f32::max);
                let height = lines.len() as f32 * self.line_height() * self.state.line_height;
                return Ok(Some(Value::vec2([widest, height])));
            }
            "Fill" => self.fill(drawing)?,
            "Stroke" => self.stroke(drawing)?,
            _ => return self.path_call(name, call),
        }
        Ok(Some(Value::Void))
    }

    fn path_call(&mut self, name: &str, call: &Call) -> Result<Option<Value>> {
        match name {
            "BeginPath" => self.path.clear(),
            "ClosePath" => {
                if let Some(line) = self.path.last_mut() {
                    line.is_closed = true;
                }
            }
            "PathWinding" => {
                let is_hole = call.whole(0)? == HOLE;
                if let Some(line) = self.path.last_mut() {
                    line.is_hole = is_hole;
                }
            }
            "MoveTo" => {
                let (place, _) = point_at(call, 0)?;
                self.start_line([place], false);
            }
            "LineTo" => {
                let (place, _) = point_at(call, 0)?;
                self.extend_line([place]);
            }
            "BezierTo" | "QuadTo" => {
                let (first, next) = point_at(call, 0)?;
                let (second, next) = point_at(call, next)?;
                let from = self.pen();
                let (a, b, to) = match name {
                    "BezierTo" => (first, second, point_at(call, next)?.0),
                    _ => (from.lerp(first, 2.0 / 3.0), second.lerp(first, 2.0 / 3.0), second),
                };
                let curve = |step: usize| {
                    let t = step as f32 / CURVE_STEPS as f32;
                    let s = 1.0 - t;
                    from * (s * s * s) + a * (3.0 * s * s * t) + b * (3.0 * s * t * t) + to * (t * t * t)
                };
                self.extend_line((1..=CURVE_STEPS).map(curve));
            }
            "Arc" => {
                let (center, next) = point_at(call, 0)?;
                let (radius, from) = (call.number(next)?, call.number(next + 1)?);
                let is_clockwise = call.whole(next + 3)? == HOLE;
                let turn = std::f32::consts::TAU;
                let mut sweep = call.number(next + 2)? - from;
                sweep = match is_clockwise {
                    _ if sweep.abs() >= turn => turn.copysign(if is_clockwise { 1.0 } else { -1.0 }),
                    true => sweep.rem_euclid(turn),
                    false => -(-sweep).rem_euclid(turn),
                };
                let steps = 2 + (sweep.abs() / turn * CIRCLE_STEPS as f32) as usize;
                let place = |step: usize| {
                    center + Vec2::from_angle(from + sweep * step as f32 / steps as f32) * radius
                };
                self.extend_line((0..=steps).map(place));
            }
            "Rect" => {
                let (start, next) = point_at(call, 0)?;
                let (size, _) = point_at(call, next)?;
                let corners = [start, start + Vec2::Y * size.y, start + size, start + Vec2::X * size.x];
                self.start_line(corners, true);
            }
            "RoundedRect" | "RoundedRectVarying" => {
                let (start, next) = point_at(call, 0)?;
                let (size, next) = point_at(call, next)?;
                let mut radii = [call.number(next)?; 4];
                if name == "RoundedRectVarying" {
                    for (place, radius) in radii.iter_mut().enumerate() {
                        *radius = call.number(next + place)?;
                    }
                }
                self.start_line(rounded(start, size, radii), true);
            }
            "Circle" | "Ellipse" => {
                let (center, next) = point_at(call, 0)?;
                let radii = match call.arguments.len() - next {
                    1 if !matches!(call.get(next)?, Value::Vector(..)) => Vec2::splat(call.number(next)?),
                    _ => point_at(call, next)?.0,
                };
                let angle = |step: usize| std::f32::consts::TAU * step as f32 / CIRCLE_STEPS as f32;
                self.start_line(
                    (0..CIRCLE_STEPS).map(|step| center + Vec2::from_angle(angle(step)) * radii),
                    true,
                );
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::Void))
    }

    fn placed_paint(state: &State, call: &Call) -> Result<Paint> {
        let Value::Native(native) = call.get(0)? else { bail!("not a paint") };
        let back = state.transform.inverse();
        Ok(match *native.data::<Paint>().context("not a paint")? {
            Paint::Gradient { to_shape, shape, inner, outer } => {
                Paint::Gradient { to_shape: to_shape * back, shape, inner, outer }
            }
            Paint::Picture { to_picture, texture, color } => {
                Paint::Picture { to_picture: to_picture * back, texture, color }
            }
            color => color,
        })
    }

    fn placed_area(state: &State, start: Vec2, size: Vec2) -> [f32; 4] {
        let corners = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE]
            .map(|corner| state.transform.transform_point2(start + corner * size));
        let least = corners.into_iter().fold(Vec2::INFINITY, Vec2::min);
        let most = corners.into_iter().fold(Vec2::NEG_INFINITY, Vec2::max);
        [least.x, least.y, most.x, most.y]
    }

    /// Where the path is, before its transform.
    fn pen(&self) -> Vec2 {
        let last = self.path.last().and_then(|line| line.points.last()).copied().unwrap_or_default();
        self.state.transform.inverse().transform_point2(last)
    }

    fn start_line(&mut self, points: impl IntoIterator<Item = Vec2>, is_closed: bool) {
        self.path.push(Line { is_closed, ..Default::default() });
        self.extend_line(points);
    }

    fn extend_line(&mut self, points: impl IntoIterator<Item = Vec2>) {
        if self.path.is_empty() {
            self.path.push(Line::default());
        }
        let Some(line) = self.path.last_mut() else { return };
        let transform = self.state.transform;
        let points = points.into_iter().map(|place| transform.transform_point2(place));
        line.points.extend(points.filter(|place| place.is_finite()));
    }

    fn lyon_path(&self, turns: bool) -> Path {
        let mut builder = Path::builder();
        for line in &self.path {
            let mut points = line.points.clone();
            if turns {
                // Lines that go the other way around cut holes.
                let next = points.iter().cycle().skip(1);
                let area: f32 = points.iter().zip(next).map(|(a, b)| a.perp_dot(*b)).sum();
                if (area > 0.0) == line.is_hole {
                    points.reverse();
                }
            }
            let Some((first, rest)) = points.split_first() else { continue };
            builder.begin(point(first.x, first.y));
            rest.iter().for_each(|place| _ = builder.line_to(point(place.x, place.y)));
            builder.end(line.is_closed);
        }
        builder.build()
    }

    fn fill(&self, drawing: &mut Drawing) -> Result<()> {
        let paint = self.state.fill;
        let mut buffers = VertexBuffers::<Vertex, u32>::new();
        let mut output = BuffersBuilder::new(&mut buffers, |vertex: FillVertex| {
            self.painted(paint, Vec2::from(vertex.position().to_array()))
        });
        let options = FillOptions::default().with_fill_rule(FillRule::NonZero).with_tolerance(0.2);
        let result = FillTessellator::new().tessellate_path(&self.lyon_path(true), &options, &mut output);
        result.map_err(|error| anyhow::anyhow!("a shape can't be filled: {error:?}"))?;
        self.add(drawing, paint, buffers);
        Ok(())
    }

    fn stroke(&self, drawing: &mut Drawing) -> Result<()> {
        let state = &self.state;
        let width = state.width * self.scale();
        if width <= 0.0 {
            return Ok(());
        }
        // A line thinner than a pixel is a fainter one of a pixel.
        let mut paint = state.stroke;
        if let (Paint::Color(color), true) = (&mut paint, width < 1.0) {
            color[3] *= width;
        }
        let mut buffers = VertexBuffers::<Vertex, u32>::new();
        let mut output = BuffersBuilder::new(&mut buffers, |vertex: StrokeVertex| {
            self.painted(paint, Vec2::from(vertex.position().to_array()))
        });
        let options = StrokeOptions::default()
            .with_line_width(width.max(1.0))
            .with_line_cap(state.cap)
            .with_line_join(state.join)
            .with_miter_limit(state.miter)
            .with_tolerance(0.2);
        let result = StrokeTessellator::new().tessellate_path(&self.lyon_path(false), &options, &mut output);
        result.map_err(|error| anyhow::anyhow!("a line can't be drawn: {error:?}"))?;
        self.add(drawing, paint, buffers);
        Ok(())
    }

    fn add(&self, drawing: &mut Drawing, paint: Paint, buffers: VertexBuffers<Vertex, u32>) {
        let texture = match paint {
            Paint::Picture { texture, .. } => texture,
            _ => WHITE,
        };
        drawing.add(texture, self.state.scissor, buffers.vertices, buffers.indices);
    }

    /// How much the transform enlarges things.
    fn scale(&self) -> f32 {
        self.state.transform.matrix2.determinant().abs().sqrt()
    }

    fn faded(&self, [red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
        [red, green, blue, alpha * self.state.alpha]
    }

    fn painted(&self, paint: Paint, place: Vec2) -> Vertex {
        let vertex = Vertex { place: place.into(), ..Default::default() };
        match paint {
            Paint::Color(color) => Vertex { inner: self.faded(color), paint: PICTURE, ..vertex },
            Paint::Gradient { to_shape, shape, inner, outer } => Vertex {
                at: to_shape.transform_point2(place).into(),
                inner: self.faded(inner),
                outer: self.faded(outer),
                shape,
                paint: GRADIENT,
                ..vertex
            },
            Paint::Picture { to_picture, color, .. } => Vertex {
                at: to_picture.transform_point2(place).into(),
                inner: self.faded(color),
                paint: PICTURE,
                ..vertex
            },
        }
    }

    /// The font that has a letter, and the letter's number in it.
    fn find_letter(&self, letter: char) -> (usize, GlyphId) {
        let fonts = [Some(self.state.font), self.icons, Some(0)];
        let has = |font: usize| Some((font, self.fonts[font].glyph_id(letter))).filter(|(_, id)| id.0 != 0);
        fonts.into_iter().flatten().find_map(has).unwrap_or((self.state.font, GlyphId(0)))
    }

    /// Go through the letters of a text with their places on the line.
    fn each_letter(&self, text: &str, mut visit: impl FnMut(usize, GlyphId, f32)) -> f32 {
        let mut x = 0.0;
        let mut before: Option<(usize, GlyphId)> = None;
        for letter in text.chars().filter(|letter| !letter.is_control()) {
            let (font, id) = self.find_letter(letter);
            let scaled = self.fonts[font].as_scaled(self.state.size * em_scale(&self.fonts[font]));
            if let Some((_, last)) = before.filter(|(other, _)| *other == font) {
                x += scaled.kern(last, id);
            }
            visit(font, id, x);
            x += scaled.h_advance(id) + self.state.letter_spacing;
            before = Some((font, id));
        }
        x
    }

    fn text_width(&self, text: &str) -> f32 {
        self.each_letter(text, |_, _, _| {})
    }

    fn line_height(&self) -> f32 {
        let scaled = self.fonts[self.state.font].as_scaled(self.state.size);
        scaled.height() + scaled.line_gap()
    }

    /// Draw a line of text and return its width.
    fn text(&mut self, drawing: &mut Drawing, place: Vec2, text: &str) -> f32 {
        let mut letters = Vec::new();
        let width = self.each_letter(text, |font, id, x| letters.push((font, id, x)));
        let state = self.state;
        let scaled = self.fonts[state.font].as_scaled(state.size);
        let start = match state.align {
            align if align & CENTER != 0 => -width / 2.0,
            align if align & RIGHT != 0 => -width,
            _ => 0.0,
        };
        let baseline = match state.align {
            align if align & TOP != 0 => scaled.ascent(),
            align if align & MIDDLE != 0 => (scaled.ascent() + scaled.descent()) / 2.0,
            align if align & BOTTOM != 0 => scaled.descent(),
            _ => 0.0,
        };
        let origin = place + Vec2::new(start, baseline);
        let color = match state.fill {
            Paint::Color(color) => self.faded(color),
            Paint::Gradient { inner, .. } => self.faded(inner),
            Paint::Picture { color, .. } => self.faded(color),
        };
        let pixels = (state.size * self.scale()).clamp(1.0, LARGEST_LETTER);
        // Sizes that hardly differ share their letters.
        let pixels = (pixels * 4.0).round() / 4.0;
        for (font, id, x) in letters {
            let key = (font, id, (pixels * 4.0) as u32);
            if !self.letters.contains_key(&key) {
                self.add_letter(key, pixels);
            }
            let Some(Letter { source: Some(source), area }) = self.letters.get(&key) else { continue };
            let stretch = state.size / pixels;
            let corner = |side: [usize; 2]| {
                let offset = Vec2::new(area[side[0] * 2], area[1 + side[1] * 2]) * stretch;
                let at = [source[side[0] * 2], source[1 + side[1] * 2]];
                let place = state.transform.transform_point2(origin + Vec2::X * x + offset);
                Vertex { place: place.into(), at, inner: color, paint: LETTER, ..Default::default() }
            };
            let corners = [corner([0, 0]), corner([1, 0]), corner([1, 1]), corner([0, 1])];
            drawing.add(LETTERS, state.scissor, corners, [0, 1, 2, 0, 2, 3]);
        }
        width
    }

    fn add_letter(&mut self, key: LetterKey, pixels: f32) {
        let (font, id, _) = key;
        let Some(outline) =
            self.fonts[font].outline_glyph(id.with_scale(pixels * em_scale(&self.fonts[font])))
        else {
            self.letters.insert(key, Letter { source: None, area: [0.0; 4] });
            return;
        };
        let bounds = outline.px_bounds();
        // A free pixel on every side keeps the letters apart.
        let [width, height] = [bounds.width() as u32 + 2, bounds.height() as u32 + 2];
        let [mut x, mut y, mut row] = self.shelf;
        if x + width > ATLAS {
            [x, y, row] = [0, y + row, 0];
        }
        if y + height > ATLAS {
            // It is drawn again from the next frame on.
            self.is_full = true;
            return;
        }
        outline.draw(|column, line, coverage| {
            let at = ((y + 1 + line) * ATLAS + x + 1 + column) as usize * 4;
            if let Some(pixel) = self.pixels.get_mut(at) {
                *pixel = (coverage * 255.0) as u8;
            }
        });
        self.shelf = [x + width, y, row.max(height)];
        self.has_new_letters = true;
        let source = [x, y, x + width, y + height].map(|side| side as f32 / ATLAS as f32);
        let area = [bounds.min.x - 1.0, bounds.min.y - 1.0, bounds.max.x + 1.0, bounds.max.y + 1.0];
        self.letters.insert(key, Letter { source: Some(source), area });
    }

    fn wrapped(&self, text: &str, width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split(' ') {
                let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
                if !line.is_empty() && self.text_width(&longer) > width {
                    lines.push(std::mem::replace(&mut line, word.to_owned()));
                } else {
                    line = longer;
                }
            }
            lines.push(line);
        }
        lines
    }

    fn text_box(&mut self, drawing: &mut Drawing, place: Vec2, width: f32, text: &str) {
        let start = match self.state.align {
            align if align & CENTER != 0 => width / 2.0,
            align if align & RIGHT != 0 => width,
            _ => 0.0,
        };
        let height = self.line_height() * self.state.line_height;
        for (number, line) in self.wrapped(text, width).iter().enumerate() {
            self.text(drawing, place + Vec2::new(start, height * number as f32), line);
        }
    }
}

fn rounded(start: Vec2, size: Vec2, radii: [f32; 4]) -> Vec<Vec2> {
    let most = size.x.abs().min(size.y.abs()) / 2.0;
    let steps = CIRCLE_STEPS / 4;
    let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut points = Vec::with_capacity(4 * (steps + 1));
    for (number, (corner, radius)) in corners.into_iter().zip(radii).enumerate() {
        let radius = radius.clamp(0.0, most);
        let corner = Vec2::from(corner);
        let center = start + corner * size + (Vec2::ONE - corner * 2.0) * size.signum() * radius;
        let angle =
            |step: usize| std::f32::consts::FRAC_PI_2 * (2.0 + number as f32 + step as f32 / steps as f32);
        points
            .extend((0..=steps).map(|step| center + Vec2::from_angle(angle(step)) * size.signum() * radius));
    }
    points
}

/// The widest and highest that a picture is kept, in pixels.
const LARGEST_PICTURE: u32 = 1024;

/// The same shapes as in NanoVG: a gradient is the blurred edge of a box with round corners.
fn gradient(name: &str, call: &Call) -> Result<Value> {
    let (first, next) = point_at(call, 0)?;
    let far = 1e5;
    let (to_shape, shape, next) = match name {
        "LinearGradient" => {
            let (second, next) = point_at(call, next)?;
            let way = second - first;
            let length = way.length();
            let direction = if length > 1e-4 { way / length } else { Vec2::Y };
            let across = Vec2::new(direction.y, -direction.x);
            let matrix = glam::Mat2::from_cols(across, direction);
            let placed = Affine2::from_mat2_translation(matrix, first - direction * far);
            (placed.inverse(), [far, far + length / 2.0, 0.0, length.max(1.0)], next)
        }
        "RadialGradient" => {
            let (inner, outer) = (call.number(next)?, call.number(next + 1)?);
            let radius = (inner + outer) / 2.0;
            let shape = [radius, radius, radius, (outer - inner).max(1.0)];
            (Affine2::from_translation(-first), shape, next + 2)
        }
        _ => {
            let (size, next) = point_at(call, next)?;
            let shape = [size.x / 2.0, size.y / 2.0, call.number(next)?, call.number(next + 1)?.max(1.0)];
            (Affine2::from_translation(-(first + size / 2.0)), shape, next + 2)
        }
    };
    let (inner, outer) = (call.get(next)?.vector()?, call.get(next + 1)?.vector()?);
    Ok(paint_value(Paint::Gradient { to_shape, shape, inner, outer }))
}

/// Whether the bytes are a font that can be drawn.
pub fn is_font(data: &[u8]) -> bool {
    FontRef::try_from_slice(data).is_ok()
}

/// A texture that a plugin loaded.
pub fn load_texture(painter: &mut Painter, data: &[u8]) -> Result<Value> {
    let mut picture = image::load_from_memory(data)?;
    if picture.width().max(picture.height()) > LARGEST_PICTURE {
        picture = picture.thumbnail(LARGEST_PICTURE, LARGEST_PICTURE);
    }
    let picture = picture.into_rgba8();
    let size = [picture.width(), picture.height()];
    let number = painter.add_texture(size, picture.as_raw()) as u64;
    Ok(Native::value("nvg::Texture", number, size.map(|side| side as f32)))
}
