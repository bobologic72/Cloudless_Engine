use serde::{Serialize, Deserialize};
use std::collections::HashMap;
use crate::assets::{Handle, Texture, AssetServer};
use crate::slots::Slots;
use crate::ewd::InstanceData;
use glam::{Mat4, Quat, Vec3};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
pub struct Glyph {
    pub offset: [f32; 2],
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
struct FontAtlasData {
    glyphs: HashMap<char, Glyph>,
    glyph_size: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontAtlas {
    pub glyphs: HashMap<char, Glyph>,
    pub glyph_size: [f32; 2],
    pub texture: Handle<Texture>,
}

impl FontAtlas {
    pub fn get_glyph(&self, c: char) -> Option<&Glyph> {
        self.glyphs.get(&c)
    }
}

pub struct LoadedFont {
    pub font: FontAtlas,
    pub path: String,
}

pub struct FontServer {
    slots: Slots<LoadedFont>,
    path_cache: HashMap<String, Handle<FontAtlas>>,
}

impl FontServer {
    pub fn new() -> Self {
        Self {
            slots: Slots::new(),
            path_cache: HashMap::new(),
        }
    }

    pub fn load_font(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        asset_server: &mut AssetServer,
        ron_path: &str,
        texture_path: &str,
    ) -> Handle<FontAtlas> {
        if let Some(handle) = self.path_cache.get(ron_path) {
            return handle.clone();
        }

        let contents = std::fs::read_to_string(ron_path).unwrap();
        let data: FontAtlasData = ron::from_str(&contents).unwrap();

        let texture = asset_server.load_texture(device, queue, texture_path);

        let font = FontAtlas {
            glyphs: data.glyphs,
            glyph_size: data.glyph_size,
            texture,
        };

        let (index, generation) = self.slots.allocate();
        self.slots.insert(index, LoadedFont { font, path: ron_path.to_string() });
        let handle = Handle {
            index,
            generation,
            _marker: std::marker::PhantomData,
        };
        self.path_cache.insert(ron_path.to_string(), handle.clone());

        handle
    }

    pub fn get_font(&self, handle: Handle<FontAtlas>) -> Option<&FontAtlas> {
        self.slots.get(handle.index, handle.generation).map(|loaded| &loaded.font)
    }

    pub fn unload_font(&mut self, handle: Handle<FontAtlas>) {
        if let Some(loaded) = self.slots.free(handle.index, handle.generation) {
            self.path_cache.remove(&loaded.path);
        }
    }
}

fn write_test_font(ron_path: &str) {
    let mut glyphs = HashMap::new();
    // 4-column grid, cell size 0.25 x 1.0 — matches the same UV-space
    // convention Frame/AnimationClip already uses (0..1 normalized).
    glyphs.insert('A', Glyph { offset: [0.0, 0.0] });
    glyphs.insert('B', Glyph { offset: [0.25, 0.0] });
    glyphs.insert('C', Glyph { offset: [0.5, 0.0] });

    let data = FontAtlasData {
        glyphs,
        glyph_size: [0.25, 1.0],
    };

    let ron_string = ron::to_string(&data).unwrap();
    std::fs::write(ron_path, ron_string).unwrap();
}

pub fn string_to_quads(
    text: &str,
    font: &FontAtlas,
    start_pos: [f32; 2],
    char_size: [f32; 2],
) -> Vec<InstanceData> {
    let mut instances = Vec::new();
    let mut cursor_x = start_pos[0];

    for c in text.chars() {
        if let Some(glyph) = font.get_glyph(c) {
            let transform = Mat4::from_scale_rotation_translation(
                Vec3::new(char_size[0], -char_size[1], 1.0),
                Quat::IDENTITY,
                Vec3::new(cursor_x, start_pos[1], 0.0)
            );

            instances.push(InstanceData {
                transform: transform.to_cols_array_2d(),
                uv_offset: glyph.offset,
                uv_scale: font.glyph_size,
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }

        cursor_x += char_size[0];
    }

    instances
}

#[test]
fn load_font_and_lookup_glyph_uv_rect() {
    let ron_path = "test_font.ron";
    write_test_font(ron_path);

    let (device, queue) = crate::assets::test_device();
    let mut asset_server = AssetServer::new(&device);
    let mut font_server = FontServer::new();

    let handle = font_server.load_font(
        &device,
        &queue,
        &mut asset_server,
        ron_path,
        "assets/placeholder.png",
    );

    let font = font_server.get_font(handle).unwrap();

    assert_eq!(font.glyph_size, [0.25, 1.0]);

    let glyph_b = font.get_glyph('B').unwrap();
    assert_eq!(glyph_b.offset, [0.25, 0.0]);

    // character not in the map — expected to be absent, not panic
    assert!(font.get_glyph('Z').is_none());
}

#[test]
fn load_font_caches_by_ron_path() {
    let ron_path = "test_font_cache.ron";
    write_test_font(ron_path);

    let (device, queue) = crate::assets::test_device();
    let mut asset_server = AssetServer::new(&device);
    let mut font_server = FontServer::new();

    let handle_1 = font_server.load_font(&device, &queue, &mut asset_server, ron_path, "assets/placeholder.png");
    let handle_2 = font_server.load_font(&device, &queue, &mut asset_server, ron_path, "assets/placeholder.png");

    assert_eq!(handle_1, handle_2);
}

#[test]
fn unload_then_reload_font_produces_different_handle() {
    let ron_path = "test_font_reload.ron";
    write_test_font(ron_path);

    let (device, queue) = crate::assets::test_device();
    let mut asset_server = AssetServer::new(&device);
    let mut font_server = FontServer::new();

    let handle_1 = font_server.load_font(&device, &queue, &mut asset_server, ron_path, "assets/placeholder.png");
    font_server.unload_font(handle_1.clone());

    assert!(font_server.get_font(handle_1.clone()).is_none());

    let handle_2 = font_server.load_font(&device, &queue, &mut asset_server, ron_path, "assets/placeholder.png");
    assert!(font_server.get_font(handle_2.clone()).is_some());

    assert_ne!(handle_1, handle_2);
    assert_eq!(handle_1.index, handle_2.index);
}

#[test]
fn string_to_quads_produces_expected_count_and_uv_offsets() {
    let ron_path = "test_font_stq.ron";
    write_test_font(ron_path);

    let (device, queue) = crate::assets::test_device();
    let mut asset_server = AssetServer::new(&device);
    let mut font_server = FontServer::new();

    let handle = font_server.load_font(&device, &queue, &mut asset_server, ron_path, "assets/placeholder.png");
    let font = font_server.get_font(handle).unwrap();

    let instances = string_to_quads("ABC", font, [0.0, 0.0], [0.1, 0.2]);

    assert_eq!(instances.len(), 3);
    assert_eq!(instances[0].uv_offset, [0.0, 0.0]);   // 'A'
    assert_eq!(instances[1].uv_offset, [0.25, 0.0]);  // 'B'
    assert_eq!(instances[2].uv_offset, [0.5, 0.0]);   // 'C'

    for instance in &instances {
        assert_eq!(instance.uv_scale, [0.25, 1.0]); // font.glyph_size, not char_size
    }
}

#[test]
fn string_to_quads_skips_unmapped_chars_but_still_advances_cursor() {
    let ron_path = "test_font_stq_skip.ron";
    write_test_font(ron_path);

    let (device, queue) = crate::assets::test_device();
    let mut asset_server = AssetServer::new(&device);
    let mut font_server = FontServer::new();

    let handle = font_server.load_font(&device, &queue, &mut asset_server, ron_path, "assets/placeholder.png");
    let font = font_server.get_font(handle).unwrap();

    let char_size = [0.1, 0.2];
    let instances = string_to_quads("A B", font, [0.0, 0.0], char_size);

    // space isn't in the glyph map — only 'A' and 'B' produce quads
    assert_eq!(instances.len(), 2);

    // translation lives in column 3 of the (column-major) 4x4 matrix
    let a_x = instances[0].transform[3][0];
    let b_x = instances[1].transform[3][0];

    assert!((a_x - 0.0).abs() < 0.0001);
    // 'B' sits two cursor-steps over: A's step, then the skipped space's step
    assert!((b_x - 2.0 * char_size[0]).abs() < 0.0001);
}

#[test]
fn generate_placeholder_font() {
    let mut glyphs = HashMap::new();
    // reuse the existing 2x2 placeholder.png (same one used for animation)
    // as a stand-in glyph atlas — cycle digits through its four quadrants
    let quadrants: [[f32; 2]; 4] = [[0.0, 0.0], [0.5, 0.0], [0.0, 0.5], [0.5, 0.5]];
    for i in 0..10u32 {
        let c = char::from_digit(i, 10).unwrap();
        glyphs.insert(c, Glyph { offset: quadrants[(i % 4) as usize] });
    }

    let data = FontAtlasData {
        glyphs,
        glyph_size: [0.5, 0.5], // matches placeholder.png's quadrant size
    };

    let ron_string = ron::to_string(&data).unwrap();
    std::fs::write("assets/placeholder_font.ron", ron_string).unwrap();
}

#[test]
fn generate_white_pixel_texture() {
    let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 255, 255, 255]));
    img.save("assets/white_pixel.png").unwrap();
}

#[test]
fn generate_jetbrains_mono_font() {
    let font_bytes = std::fs::read("assets/JetBrainsMonoNL-Regular.ttf").unwrap();
    let font = fontdue::Font::from_bytes(font_bytes, fontdue::FontSettings::default()).unwrap();

    const PX_SIZE: f32 = 32.0;
    const PADDING: i32 = 2;

    let chars: Vec<char> = (32u8..=126u8).map(|b| b as char).collect();

    let rasterized: Vec<(char, fontdue::Metrics, Vec<u8>)> = chars.iter()
        .map(|&c| {
            let (metrics, bitmap) = font.rasterize(c, PX_SIZE);
            (c, metrics, bitmap)
        })
        .collect();

    let max_w = rasterized.iter().map(|(_, m, _)| m.width as i32).max().unwrap_or(1);

    // Shared baseline: how far above the baseline the tallest ascender reaches,
    // and how far below the baseline the deepest descender reaches.
    let ascent = rasterized.iter()
        .map(|(_, m, _)| m.ymin + m.height as i32)
        .max()
        .unwrap_or(0);
    let min_ymin = rasterized.iter()
        .map(|(_, m, _)| m.ymin)
        .min()
        .unwrap_or(0);

    let cell_w = (max_w + PADDING) as u32;
    let cell_h = (ascent - min_ymin + PADDING) as u32;

    let columns = (chars.len() as f32).sqrt().ceil() as u32;
    let rows = (chars.len() as u32 + columns - 1) / columns;

    let atlas_w = columns * cell_w;
    let atlas_h = rows * cell_h;

    let mut atlas = image::RgbaImage::from_pixel(atlas_w, atlas_h, image::Rgba([255, 255, 255, 0]));

    let mut glyphs = HashMap::new();

    for (i, (c, metrics, bitmap)) in rasterized.iter().enumerate() {
        let col = (i as u32) % columns;
        let row = (i as u32) / columns;
        let cell_x = col * cell_w;
        let cell_y = row * cell_h;

        // Row within the cell where this glyph's bitmap top should start,
        // so its baseline lands at the same shared row as every other glyph.
        let top_offset = ascent - (metrics.ymin + metrics.height as i32);
        let top_offset = top_offset.max(0) as u32;

        for y in 0..metrics.height {
            for x in 0..metrics.width {
                let coverage = bitmap[y * metrics.width + x];
                atlas.put_pixel(
                    cell_x + x as u32,
                    cell_y + top_offset + y as u32,
                    image::Rgba([255, 255, 255, coverage]),
                );
            }
        }

        glyphs.insert(*c, Glyph {
            offset: [cell_x as f32 / atlas_w as f32, cell_y as f32 / atlas_h as f32],
        });
    }

    atlas.save("assets/jetbrains_mono_atlas.png").unwrap();

    let data = FontAtlasData {
        glyphs,
        glyph_size: [cell_w as f32 / atlas_w as f32, cell_h as f32 / atlas_h as f32],
    };

    let ron_string = ron::to_string(&data).unwrap();
    std::fs::write("assets/jetbrains_mono_font.ron", ron_string).unwrap();
}