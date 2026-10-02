use crate::slots::Slots;
use serde::{Serialize, Deserialize};
use crate::ecs::{Position, Velocity, World, Entity};
use crate::scene::{ComponentRegistry, save_scene, load_scene,};

#[derive(Debug, Copy, PartialEq, Eq, Hash, Clone, Serialize, Deserialize)]
pub struct Handle<T> {
    pub index: u32,
    pub generation: u32,
    pub _marker: std::marker::PhantomData<T>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    pub texture: Handle<Texture>
}

#[derive(Clone, Copy, PartialEq, Debug, Eq, Hash)]
pub struct Texture;

struct LoadedTexture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    path: String,
}

pub struct AssetServer {
    slots: Slots<LoadedTexture>,
    path_cache: std::collections::HashMap<String, Handle<Texture>>,
    bind_group_layout: wgpu::BindGroupLayout,
}

impl AssetServer {
    pub fn bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.bind_group_layout
    }
    pub fn new(device: &wgpu::Device) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Texture Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true},
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ]
        });
        Self {
            slots: Slots::new(),
            path_cache: std::collections::HashMap::new(),
            bind_group_layout,
        }
    }

    pub fn load_texture(
        &mut self, 
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        path: &str,
    ) -> Handle<Texture> {
        
        if let Some(&handle) = self.path_cache.get(path) {
            return handle
        }

        let img = image::open(path).unwrap().to_rgba8();
        let (img_width, img_height) = img.dimensions();

        let texture_size = wgpu::Extent3d {
            width: img_width,
            height: img_height,
            depth_or_array_layers: 1,
        };

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Sprite Texture"),
            size: texture_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[]
        });

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &img,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * img_width),
                rows_per_image: Some(img_height),
            },
            texture_size,
        );

        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let texture_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Texture Bind Group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let loaded = LoadedTexture {
            texture,
            view: texture_view,
            sampler,
            bind_group: texture_bind_group,
            path: path.to_string()
        };

        let (index, generation) = self.slots.allocate();
        self.slots.insert(index, loaded);

        let handle = Handle {
            index, 
            generation,
            _marker: std::marker::PhantomData,
        };
        self.path_cache.insert(path.to_string(), handle);

        handle
    }

    pub fn get(&self, handle: Handle<Texture>) -> Option<&LoadedTexture> {
        self.slots.get(handle.index, handle.generation)
    }

    pub fn unload_texture(&mut self, handle: Handle<Texture>) {
        if let Some(loaded) = self.slots.free(handle.index, handle.generation) {
            self.path_cache.remove(&loaded.path);
        }
    }
    
    pub fn get_path(&self, handle: Handle<Texture>) -> Option<&str> {
        self.slots.get(handle.index, handle.generation).map(|loaded| loaded.path.as_str())
    }

    pub fn get_bind_group(&self, handle: Handle<Texture>) -> Option<&wgpu::BindGroup> {
        self.slots.get(handle.index, handle.generation).map(|loaded| &loaded.bind_group)
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq,)]
pub struct DrawOrder(pub i32);

pub(crate) fn test_device() -> (wgpu::Device, wgpu::Queue) {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap()
}

#[test]
fn load_texture_caches_by_path() {
    let (device, queue) = test_device();
    let mut server = AssetServer::new(&device);

    let handle_1 = server.load_texture(&device, &queue, "assets/placeholder.png");
    let handle_2 = server.load_texture(&device, &queue, "assets/placeholder.png");

    assert_eq!(handle_1, handle_2);
}

#[test]
fn unload_then_reload_produces_different_handle() {
    let (device, queue) = test_device();
    let mut server = AssetServer::new(&device);

    let handle_1 = server.load_texture(&device, &queue, "assets/placeholder.png");
    server.unload_texture(handle_1);

    assert!(server.get(handle_1).is_none());

    // now load again — same or different path, your call — and assert
    // the new handle differs from handle_1
    let handle_2 = server.load_texture(&device, &queue, "assets/placeholder.png");
    assert!(server.get(handle_2).is_some());

    let handle_2 = server.load_texture(&device, &queue, "assets/placeholder.png");
    assert!(server.get(handle_2).is_some());

    assert_ne!(handle_1, handle_2);              // different handle overall
    assert_eq!(handle_1.index, handle_2.index);  // but same slot, reused
}

#[test]
fn draw_order_sorts_lower_values_first() {
    let mut world = World::new();

    let a = world.spawn();
    world.insert(a, DrawOrder(5));

    let b = world.spawn();
    world.insert(b, DrawOrder(-3));

    let c = world.spawn();
    world.insert(c, DrawOrder(1));

    let mut results: Vec<(Entity, DrawOrder)> = world.query1::<DrawOrder>()
        .map(|(entity, draw_order)| (entity, *draw_order))
        .collect();

    results.sort_by_key(|(_, draw_order)| draw_order.0);

    // expected order: b (-3), c (1), a (5)
    assert_eq!(results[0].0, b);
    assert_eq!(results[1].0, c);
    assert_eq!(results[2].0, a);
}

#[test]
fn old_scene_without_draw_order_loads_cleanly_with_new_registry() {
    // Simulates a scene file saved BEFORE DrawOrder existed as a component —
    // registry at save time only knows about Position/Velocity.
    let mut old_registry = ComponentRegistry::new();
    old_registry.register::<Position>("Position");
    old_registry.register::<Velocity>("Velocity");

    let (device, queue) = crate::assets::test_device();
    let asset_server = AssetServer::new(&device);
    let mut asset_server = asset_server;

    let mut world_a = World::new();
    let e1 = world_a.spawn();
    world_a.insert(e1, Position { x: 3.0, y: 4.0 });
    world_a.insert(e1, Velocity { x: 0.0, y: 0.0 });

    let scene = save_scene(&world_a, &old_registry, &[e1], &asset_server, &device, &queue);

    // Loading registry is "newer" — it knows about DrawOrder now, even
    // though the scene file predates it and has no "DrawOrder" key at all.
    let mut new_registry = ComponentRegistry::new();
    new_registry.register::<Position>("Position");
    new_registry.register::<Velocity>("Velocity");
    new_registry.register::<crate::assets::DrawOrder>("DrawOrder");

    let mut world_b = World::new();
    let (spawned, errors) = load_scene(&mut world_b, &new_registry, &scene, &mut asset_server, &device, &queue);

    assert!(errors.is_empty()); // old file loads with zero errors, no edits needed
    assert_eq!(spawned.len(), 1);

    let entity = spawned[0];
    assert_eq!(world_b.get::<Position>(entity), world_a.get::<Position>(e1));
    assert_eq!(world_b.get::<Velocity>(entity), world_a.get::<Velocity>(e1));

    // The real point of this test: no DrawOrder key existed in the file,
    // so no DrawOrder component gets inserted — this is the "missing means
    // default(0)" case that rendering will need to handle via world.get()
    // returning None, not a deserialize error or a fabricated default value.
    assert!(world_b.get::<crate::assets::DrawOrder>(entity).is_none());
}