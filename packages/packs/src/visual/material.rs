use super::decode::{chunk, cursor};
use super::*;
use crate::prefab::{Ctx, NodeLink};
use anyhow::{Context, ensure};
use gearbox_gbx::map::ColorPalette;

fn role(s: &str) -> TextureRole {
    let name = s.to_ascii_lowercase();
    if name.contains("normal") || name == "n" || name.ends_with("_n.dds") {
        TextureRole::Normal
    } else if name.contains("diffuse")
        || name.contains("albedo")
        || name.contains("basecolor")
        || name == "d"
        || name == "basediffuse"
        || name.ends_with("_d.dds")
    {
        TextureRole::Albedo
    } else if name.contains("specular")
        || name.contains("roughness")
        || name.contains("roughmetal")
        || name == "s"
        || name.ends_with("_s.dds")
    {
        TextureRole::Specular
    } else if name.contains("emiss") || name.contains("illum") || name == "i" || name.ends_with("_i.dds") {
        TextureRole::Emissive
    } else {
        TextureRole::Other
    }
}
const COLOR_TABLE: &str = ".colortable.gbx.json";

/// The colors for materials whose own table lacks a palette.
const DEFAULT_COLOR_TABLE: &str = "Stadium\\Media\\ColorTargetTables\\Default.ColorTable.gbx.json";

/// A palette's colors in a table for map colors, written as `#rrggbb` with an unused `00`, or None
/// when the table lacks it.
fn paints(table: &[u8], palette: ColorPalette) -> Result<Option<[[f32; 3]; 5]>> {
    // The game writes a comma after the last entry, which JSON does not allow.
    let text = std::str::from_utf8(table)?;
    ensure!(text.contains("\"Colors\""), "no colors");
    let Some((_, colors)) = text.split_once(&format!("\"{}\"", palette.name())) else { return Ok(None) };
    let list = colors.split(['[', ']']).nth(1).context("no list of colors")?;
    let paints: Vec<[f32; 3]> = list
        .split(',')
        .map(|color| {
            let hex = color.trim().trim_matches('"').trim_start_matches('#');
            let value = u32::from_str_radix(hex.get(..6).context("short color")?, 16)?;
            Ok([16, 8, 0].map(|shift| (value >> shift & 0xFF) as f32 / 255.0))
        })
        .collect::<Result<_>>()?;
    paints.try_into().map(Some).map_err(|other: Vec<_>| anyhow::anyhow!("{} colors", other.len()))
}

/// A setting of a material that is one number. After its name come how many numbers it has, and two more words.
fn setting(file: &[u8], name: &str) -> Option<f32> {
    let name = [&(name.len() as u32).to_le_bytes(), name.as_bytes()].concat();
    let start = file.windows(name.len()).position(|bytes| bytes == name)? + name.len();
    let word = |at: usize| file.get(start + at..)?.first_chunk().copied();
    (u32::from_le_bytes(word(0)?) == 1).then_some(())?;
    Some(f32::from_le_bytes(word(12)?)).filter(|value| value.is_finite())
}

impl VisualCache {
    /// Color the materials read from here on with a map's palette.
    pub(super) fn set_palette(&mut self, palette: ColorPalette) {
        self.palette = palette;
        let colors = self.read(DEFAULT_COLOR_TABLE).and_then(|table| paints(&table, palette));
        self.default_paints = colors.unwrap_or_else(|error| {
            self.report("color-table", DEFAULT_COLOR_TABLE, format!("{error:#}"));
            None
        });
    }

    pub fn material(&mut self, path: &str) -> Result<MaterialId> {
        let key = norm(path);
        if let Some(&i) = self.material_ids.get(&key) {
            return Ok(i);
        }
        let b = self.read(path)?;
        let ids = crate::material::material_ids(&b).ok();
        let mut mat = Material {
            name: path.into(),
            surface_id: ids.map(|i| i.surface),
            gameplay_id: ids.map(|i| i.gameplay),
            light_scale: setting(&b, "SelfIllum_Scale"),
            ..Default::default()
        };
        mat.terrain = self.file_terrain(path, &b)?;
        self.texture_graph(path, &mut mat, 0, &mut std::collections::HashSet::new())?;
        if mat.terrain.is_none() && super::terrain::names_layers(path, &b)? {
            mat.ground_layer = self.ground_layer(path, &mat);
        }
        let i = self.materials.len();
        self.materials.push(mat);
        self.material_ids.insert(key, i);
        Ok(i)
    }
    fn file_terrain(&mut self, path: &str, bytes: &[u8]) -> Result<Option<Terrain>> {
        let layout = crate::nodes::layout(bytes)?;
        let ctx = Ctx { buf: bytes, layout: &layout, path };
        for start in super::terrain::custom_materials(&ctx) {
            if let Some(terrain) = self.terrain(&ctx, start)? {
                return Ok(Some(terrain));
            }
        }
        Ok(None)
    }
    pub(super) fn texture_graph(
        &mut self,
        path: &str,
        mat: &mut Material,
        depth: usize,
        seen: &mut std::collections::HashSet<String>,
    ) -> Result<()> {
        ensure!(depth < 24, "material graph recursion");
        if !seen.insert(norm(path)) {
            return Ok(());
        }
        let b = self.read(path)?;
        let l = crate::nodes::layout(&b)?;
        let ctx = Ctx { buf: &b, layout: &l, path };
        let (mut bitmap_usage, mut laid) = (None, None);
        if l.head.class_id == 0x09011000 {
            if let Ok(p) = chunk(&ctx, l.head.body_start, 0x09011025) {
                let mut r = cursor(&b, p)?;
                let [repeats, _, across, down, turn] = std::array::from_fn(|_| r.f32());
                laid = Some(super::Laid { repeats: repeats?.abs(), shift: [across?, down?], turn: turn? });
            }
            for id in [0x09011014, 0x09011015, 0x09011018, 0x09011022] {
                if let Ok(p) = chunk(&ctx, l.head.body_start, id) {
                    let mut r = cursor(&b, p)?;
                    ctx.noderef(&mut r, |c, r, _| c.skip_node(r))?;
                    bitmap_usage = Some((r.u32()? >> 8) as u8);
                    break;
                }
            }
        }
        let mut named = std::collections::HashMap::new();
        for n in &l.nodes {
            if n.class_id != 0x0903a000 {
                continue;
            }
            for id in [0x0903a013, 0x0903a006] {
                let Ok(p) = chunk(&ctx, n.start, id) else { continue };
                let mut r = cursor(&b, p)?;
                if id == 0x0903a013 {
                    r.u32()?;
                }
                for _ in 0..r.len()? {
                    let (raw, name) = crate::crystal::id(&mut r)?;
                    r.u32()?;
                    let reference = ctx.noderef(&mut r, |c, r, _| c.skip_node(r))?;
                    if let NodeLink::External(p) = reference {
                        named.insert(norm(&p), name.unwrap_or_else(|| format!("sampler-id-{raw:#x}")));
                    }
                    if id == 0x0903a013 {
                        r.skip(8)?;
                    }
                }
            }
        }
        let mut refs: Vec<_> = l.head.ref_files.keys().filter_map(|&i| l.head.ref_path(path, i)).collect();
        refs.sort();
        refs.dedup();
        for p in refs {
            let lower = norm(&p);
            if mat.terrain.is_some() && lower.ends_with(".texturearray.gbx") {
                continue;
            }
            if lower.ends_with(COLOR_TABLE) {
                match self.read(&p).and_then(|table| paints(&table, self.palette)) {
                    Ok(paints) => mat.paints = paints.or(self.default_paints),
                    Err(e) => self.report("color-table", &p, format!("{e:#}")),
                }
                continue;
            }
            let sampler =
                named.get(&lower).cloned().unwrap_or_else(|| crate::assets::block_name(&p).to_string());
            let p = self.array_picture(&p).unwrap_or(p);
            let lower = norm(&p);
            let texture = [".dds", ".png", ".webp", ".tga"].iter().any(|kind| lower.ends_with(kind));
            if texture {
                match self.texture(&p) {
                    Ok(texture) => {
                        let mut kind = role(&sampler);
                        if kind == TextureRole::Other {
                            kind = role(&p);
                        }
                        if !mat.textures.iter().any(|b| b.texture == texture && b.sampler == sampler) {
                            mat.textures.push(TextureBinding {
                                sampler,
                                role: kind,
                                texture,
                                bitmap_usage,
                                laid,
                            });
                        }
                    }
                    Err(e) => self.report("texture", &p, format!("{e:#}")),
                }
            } else {
                let cid = self.packs.find(&p).map(|r| self.packs.paks[r.pak].files[r.file].class_id);
                if matches!(
                    cid,
                    Some(0x09011000 | 0x09002000 | 0x09079000 | 0x0903a000 | 0x090f0000 | 0x0914c000)
                ) || lower.ends_with(".bitmap.gbx")
                    || lower.ends_with(".mat.gbx")
                {
                    let mut child = Material::default();
                    match self.texture_graph(&p, &mut child, depth + 1, seen) {
                        Ok(()) => {
                            for mut binding in child.textures {
                                if named.contains_key(&lower) {
                                    if !sampler.starts_with("sampler-id-") {
                                        binding.role = role(&sampler);
                                    }
                                    binding.sampler = sampler.clone();
                                }
                                if !mat
                                    .textures
                                    .iter()
                                    .any(|b| b.texture == binding.texture && b.sampler == binding.sampler)
                                {
                                    mat.textures.push(binding);
                                }
                            }
                        }
                        Err(e) => self.report("material-graph", &p, format!("{e:#}")),
                    }
                }
            }
        }
        Ok(())
    }
    /// The picture that a texture file takes from an array, which goes by the same name.
    fn array_picture(&mut self, path: &str) -> Option<String> {
        let folder_and_name = norm(path);
        let (folder, name) = folder_and_name.strip_suffix(".texture.gbx")?.rsplit_once('\\')?;
        let bytes = self.read(path).ok()?;
        let head = crate::unpack::parse_head(&bytes)?.ok()?;
        let in_array = head
            .ref_files
            .keys()
            .filter_map(|&i| head.ref_path(path, i))
            .any(|file| norm(&file).ends_with(".texturearray.gbx"));
        let picture = format!("{folder}\\image\\{name}.dds");
        (in_array && self.packs.find(&picture).is_some()).then_some(picture)
    }
    pub(super) fn material_ref(&mut self, ctx: &Ctx<'_>, m: NodeLink<usize>) -> Result<MaterialId> {
        match m {
            NodeLink::External(p) => self.material_or_diagnostic(&p),
            NodeLink::Null => Ok(self.intern_material(format!("{}#null", ctx.path), Material::default())),
            NodeLink::Inline(p) => self.inline_material(ctx, p),
            NodeLink::Earlier(i) => self.inline_material(
                ctx,
                ctx.layout.nodes.iter().find(|n| n.index == i).context("material node")?.start,
            ),
        }
    }
    fn inline_material(&mut self, ctx: &Ctx<'_>, p: usize) -> Result<MaterialId> {
        let n = ctx.layout.nodes.iter().find(|n| n.start == p).context("inline material")?;
        if n.class_id == 0x090fd000 {
            return self.user_material(ctx, p);
        }
        let end = n.end.context("material end")?;
        let ids = crate::material::material_ids(&ctx.buf[p..end]).ok();
        let terrain = self.terrain(ctx, p)?;
        Ok(self.intern_material(
            format!("{}#material{p}", ctx.path),
            Material {
                surface_id: ids.map(|i| i.surface),
                gameplay_id: ids.map(|i| i.gameplay),
                terrain,
                ..Default::default()
            },
        ))
    }
    pub(super) fn material_or_diagnostic(&mut self, path: &str) -> Result<MaterialId> {
        match self.material(path) {
            Ok(i) => Ok(i),
            Err(e) => {
                self.report("material", path, format!("{e:#}"));
                Ok(self.intern_material(path.into(), Material::default()))
            }
        }
    }
    pub(super) fn named_material(&mut self, name: String) -> MaterialId {
        self.intern_material(name.clone(), Material { name, ..Default::default() })
    }
    pub(super) fn intern_unassigned(&mut self, path: &str) -> MaterialId {
        self.intern_material(format!("{path}#unassigned"), Material::default())
    }
    pub(super) fn intern_material(&mut self, key: String, mut mat: Material) -> MaterialId {
        let key = norm(&key);
        if let Some(&i) = self.material_ids.get(&key) {
            return i;
        }
        if mat.name.is_empty() {
            mat.name = key.clone();
        }
        let i = self.materials.len();
        self.materials.push(mat);
        self.material_ids.insert(key, i);
        i
    }
    pub(super) fn user_material(&mut self, ctx: &Ctx<'_>, start: usize) -> Result<MaterialId> {
        let key = format!("{}#user{start}", ctx.path);
        if let Some(&i) = self.material_ids.get(&norm(&key)) {
            return Ok(i);
        }
        let mut r = cursor(ctx.buf, start)?;
        ensure!(r.u32()? == 0x090fd000, "user material chunk");
        let version = r.u32()?;
        ensure!((10..=11).contains(&version), "user material version {version}");
        let game = version >= 11 && r.bool8()?;
        let (_, name) = crate::crystal::id(&mut r)?;
        let (_, model) = crate::crystal::id(&mut r)?;
        let base = r.string()?;
        let surface_id = Some(r.u8()?);
        let gameplay_id = Some(r.u8()?);
        let link = if game || version == 10 { Some(r.string()?) } else { crate::crystal::id(&mut r)?.1 };
        let mut mat = Material {
            name: name.unwrap_or_else(|| key.clone()),
            surface_id,
            gameplay_id,
            ..Default::default()
        };
        for _ in 0..r.len()? {
            crate::crystal::id(&mut r)?;
            crate::crystal::id(&mut r)?;
            r.u32()?;
        }
        let colors = (0..r.len()?).map(|_| r.i32()).collect::<Result<Vec<_>>>()?;
        if colors.len() == 3 && colors.iter().all(|&v| (0..=255).contains(&v)) {
            mat.base_color =
                Some([colors[0] as f32 / 255., colors[1] as f32 / 255., colors[2] as f32 / 255., 1.]);
        }
        if let Some(link) = link.filter(|s| !s.is_empty()) {
            let path = crate::material::material_link_path(&link);
            match self.material(&path) {
                Ok(i) => {
                    mat.textures = self.materials[i].textures.clone();
                    mat.terrain = self.materials[i].terrain.clone();
                    mat.ground_layer = self.materials[i].ground_layer.clone();
                    mat.paints = self.materials[i].paints;
                    mat.light_scale = self.materials[i].light_scale;
                    mat.link = Some(path);
                }
                Err(e) => self.report("user-material", &key, format!("link {path}: {e:#}")),
            }
        } else if !base.is_empty() {
            self.report(
                "user-material",
                &key,
                format!("custom texture base {base:?}, model {model:?}; user texture slots not decoded"),
            );
        }
        Ok(self.intern_material(key, mat))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_follows_its_name() {
        let words = |words: [u32; 4]| words.map(u32::to_le_bytes).concat();
        let one = [&[7; 5], &5u32.to_le_bytes()[..], b"Scale", &words([1, 1, 0, 8f32.to_bits()])].concat();
        assert_eq!(setting(&one, "Scale"), Some(8.0));
        assert_eq!(setting(&one, "Rough"), None);
        let two = [&5u32.to_le_bytes()[..], b"Scale", &words([2, 1, 0, 0])].concat();
        assert_eq!(setting(&two, "Scale"), None);
    }

    #[test]
    fn color_tables_list_white_green_blue_red_and_black() {
        let table = br##"{ "ClassId" : "X", "Colors" : [], "Classic" : ["#ff000000", "#00ff0000", "#0000ff", "#33333300", "#00000000" ], "Stunt" : ["#ffffff00" ], }"##;
        let paints = |palette| paints(table, ColorPalette(palette));
        assert!(paints(1).is_err());
        assert!(paints(8).unwrap().is_none());
        let paints = paints(0).unwrap().unwrap();
        assert_eq!(paints[..3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_eq!(paints[3], [0.2; 3]);
    }
}
