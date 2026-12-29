//! Makes the controls of a page.

use std::collections::HashMap;

use crate::control::{Control, Kind};
use crate::markup::Element;
use crate::world::World;

#[derive(Default)]
struct Patterns<'a> {
    models: HashMap<&'a str, &'a Element>,
    /// What each class of the style sheet sets.
    styles: HashMap<&'a str, Vec<&'a Element>>,
}

/// Fill the root of a layer with the controls of a page.
pub fn build(world: &mut World, layer: u32, root: u32, source: &Element) {
    let mut patterns = Patterns::default();
    collect(source, &mut patterns);
    let mut frame = Control::new(Kind::Frame, "frame", layer, 0);
    frame.horizontal = 0;
    frame.vertical = 0;
    world.controls.insert(root, frame);
    let page = source.children.iter().find(|element| element.name == "manialink").unwrap_or(source);
    add_all(world, &patterns, layer, root, &page.children, 0);
}

fn collect<'a>(element: &'a Element, patterns: &mut Patterns<'a>) {
    for child in &element.children {
        let named = |name: &str| {
            child.attributes.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
        };
        match child.name.as_str() {
            "framemodel" => drop(patterns.models.insert(named("id").unwrap_or_default(), child)),
            "style" => {
                for class in named("class").unwrap_or_default().split_whitespace() {
                    patterns.styles.entry(class).or_default().push(child);
                }
            }
            _ => {}
        }
        collect(child, patterns);
    }
}

/// Deeper than this, models contain themselves.
const DEEPEST: usize = 60;

fn add_all(
    world: &mut World,
    patterns: &Patterns<'_>,
    layer: u32,
    parent: u32,
    elements: &[Element],
    depth: usize,
) {
    if depth > DEEPEST {
        return;
    }
    for element in elements {
        let kind = match element.name.as_str() {
            "frame" | "frameinstance" => Kind::Frame,
            "quad" => Kind::Quad,
            "label" => Kind::Label,
            "entry" | "textedit" => Kind::Entry,
            "camera" => Kind::Camera,
            "video" | "audio" | "gauge" | "graph" | "fileentry" => Kind::Other,
            _ => continue,
        };
        let mut control = Control::new(kind, &element.name, layer, parent);
        let classes = element.attributes.iter().find(|(name, _)| name == "class");
        for class in classes.iter().flat_map(|(_, classes)| classes.split_whitespace()) {
            for style in patterns.styles.get(class).into_iter().flatten() {
                let looks = style.attributes.iter().filter(|(name, _)| name != "class");
                looks.for_each(|(name, value)| control.set(name, value));
            }
        }
        let model = element.attributes.iter().find(|(name, _)| name == "modelid");
        let model = model.and_then(|(_, name)| patterns.models.get(name.as_str()));
        // What the model has holds for each of its instances, unless they say otherwise.
        let given = model.into_iter().flat_map(|model| &model.attributes).filter(|(name, _)| name != "id");
        given.for_each(|(name, value)| control.set(name, value));
        let given_classes = std::mem::take(&mut control.classes);
        element.attributes.iter().for_each(|(name, value)| control.set(name, value));
        control.classes.extend(given_classes);
        let inside = model.map_or(&element.children, |model| &model.children);
        let id = world.new_id();
        world.controls.insert(id, control);
        if let Some(parent) = world.controls.get_mut(&parent) {
            parent.children.push(id);
        }
        add_all(world, patterns, layer, id, inside, depth + 1);
    }
}
