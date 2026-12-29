use super::*;
use anyhow::ensure;
use std::io::Cursor;

#[derive(Clone, Debug)]
pub enum TextureData {
    Dds { format: image_dds::ImageFormat, mipmaps: u32, layers: u32, depth: u32, blocks: Vec<u8> },
    Encoded { format: image::ImageFormat, file: Vec<u8> },
}
#[derive(Clone, Debug)]
pub struct Texture {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// The width before finer levels were left out, see [`write_full_width`].
    pub full_width: u32,
    pub data: TextureData,
}
impl Texture {
    pub fn decode(name: &str, bytes: Vec<u8>) -> Result<Self> {
        if bytes.starts_with(b"DDS ") {
            let dds = image_dds::ddsfile::Dds::read(Cursor::new(&bytes))?;
            let surface = image_dds::Surface::from_dds(&dds)?;
            let (format, mipmaps, layers, depth) =
                (surface.image_format, surface.mipmaps, surface.layers, surface.depth);
            Ok(Self {
                name: name.into(),
                width: dds.get_width(),
                height: dds.get_height(),
                full_width: full_width(&bytes).unwrap_or(dds.get_width()),
                data: TextureData::Dds { format, mipmaps, layers, depth, blocks: dds.data },
            })
        } else {
            // Targa files have no signature. The packs hold small tables as such.
            let format = image::guess_format(&bytes).unwrap_or(image::ImageFormat::Tga);
            ensure!(
                matches!(
                    format,
                    image::ImageFormat::Png
                        | image::ImageFormat::Jpeg
                        | image::ImageFormat::WebP
                        | image::ImageFormat::Tga
                ),
                "texture image format {format:?}"
            );
            let reader = image::ImageReader::with_format(Cursor::new(&bytes), format);
            let (width, height) = reader.into_dimensions()?;
            let data = TextureData::Encoded { format, file: bytes };
            Ok(Self { name: name.into(), width, height, full_width: width, data })
        }
    }
    pub fn rgba8(&self) -> Result<image::RgbaImage> {
        match &self.data {
            TextureData::Dds { format, mipmaps, layers, depth, blocks } => Ok(image_dds::Surface {
                width: self.width,
                height: self.height,
                depth: *depth,
                layers: *layers,
                mipmaps: *mipmaps,
                image_format: *format,
                data: blocks.as_slice(),
            }
            .decode_layers_mipmaps_rgba8(0..*layers, 0..1)?
            .to_image(0)?),
            TextureData::Encoded { format, file } => {
                Ok(image::load_from_memory_with_format(file, *format)?.to_rgba8())
            }
        }
    }
    /// The faces of a cube map at its smallest level of at least `least` pixels a side:
    /// that side, and the pixels as four linear channels.
    pub fn small_faces(&self, least: u32) -> Result<(u32, Vec<f32>)> {
        let TextureData::Dds { format, mipmaps, layers, depth, blocks } = &self.data else {
            anyhow::bail!("{} is no cube map", self.name);
        };
        ensure!(*layers == 6, "{} has {layers} faces", self.name);
        let level = (0..*mipmaps).take_while(|level| self.width >> level >= least).last().unwrap_or(0);
        let surface = image_dds::Surface {
            width: self.width,
            height: self.height,
            depth: *depth,
            layers: *layers,
            mipmaps: *mipmaps,
            image_format: *format,
            data: blocks.as_slice(),
        };
        let faces = surface.decode_layers_mipmaps_rgbaf32(0..6, level..level + 1)?;
        Ok((faces.width, faces.data))
    }
}
/// Marks a texture without its finest levels, in a part of the header that has no use.
const REDUCED: &[u8; 4] = b"GBXR";
const REDUCED_AT: usize = 32;

/// Note how wide a DDS file was before its finest levels were left out.
pub fn write_full_width(file: &mut [u8], width: u32) {
    // It may have lost levels before.
    if full_width(file).is_some() {
        return;
    }
    file[REDUCED_AT..REDUCED_AT + 4].copy_from_slice(REDUCED);
    file[REDUCED_AT + 4..REDUCED_AT + 8].copy_from_slice(&width.to_le_bytes());
}

fn full_width(file: &[u8]) -> Option<u32> {
    let width = file.get(REDUCED_AT..REDUCED_AT + 8)?.strip_prefix(REDUCED)?;
    Some(u32::from_le_bytes(width.try_into().ok()?))
}

impl VisualCache {
    pub fn texture(&mut self, path: &str) -> Result<TextureId> {
        let regional = self.regional(path);
        let path = regional.as_deref().unwrap_or(path);
        let key = norm(path);
        if let Some(&i) = self.texture_ids.get(&key) {
            return Ok(i);
        }
        let bytes = self.read(path)?;
        self.files.remove(&key);
        Ok(self.add_texture(key, Texture::decode(path, bytes)?))
    }

    pub(super) fn add_texture(&mut self, key: String, texture: Texture) -> TextureId {
        let i = self.textures.len();
        self.textures.push(texture);
        self.texture_ids.insert(key, i);
        i
    }

    /// A region's own version of a stadium picture, such as the logo on the road of a start.
    fn regional(&self, path: &str) -> Option<String> {
        const STADIUM_PICTURES: &str = "stadium\\media\\texture\\image\\";
        let key = norm(path);
        let name = key.strip_prefix(STADIUM_PICTURES)?;
        let own = format!("{}\\Media\\Texture\\Image\\{name}", self.region);
        self.packs.find(&own).map(|_| own)
    }

    /// Forget what was read for another region.
    pub(super) fn enter_region(&mut self, region: &str) {
        if self.region == region {
            return;
        }
        self.region = region.into();
        self.decoded.clear();
        self.material_ids.clear();
        self.texture_ids.clear();
        self.cars.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bc1_dds_upload_payload_and_rgba_agree() {
        let mut b = vec![0; 136];
        b[..4].copy_from_slice(b"DDS ");
        for (offset, value) in
            [(4, 124u32), (8, 0x81007), (12, 4), (16, 4), (20, 8), (76, 32), (80, 4), (108, 0x1000)]
        {
            b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        b[84..88].copy_from_slice(b"DXT1");
        b[128..130].copy_from_slice(&0xf800u16.to_le_bytes());
        let t = Texture::decode("fixture.dds", b).unwrap();
        assert_eq!((t.width, t.height), (4, 4));
        let TextureData::Dds { blocks, .. } = &t.data else { panic!("DDS payload lost") };
        assert_eq!(&blocks[..2], &[0, 248]);
        let image = t.rgba8().unwrap();
        assert!(image.pixels().all(|p| p.0 == [255, 0, 0, 255]));
    }
}
