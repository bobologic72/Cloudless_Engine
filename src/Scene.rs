use serde::{Serialize, Deserialize};
use std::collections::HashMap;
use crate::ecs::{World, Entity, Position, Velocity};
use crate::physics::{Collider, ColliderShape};
use crate::assets::{Sprite, AssetServer};

type SerializeFn = fn(&World, Entity) -> Option<String>;
type DeserializeFn = fn(&mut World, Entity, String);

pub struct ComponentRegistry {
    pub entries: HashMap<&'static str, (SerializeFn, DeserializeFn)>,
}

impl ComponentRegistry {
    pub fn new() -> Self {
        Self { entries: HashMap::new() }
    }

    pub fn register<T>(&mut self, name: &'static str)
    where
        T: 'static + Clone + Serialize + for<'de> Deserialize<'de>,
    {
        let serialize: SerializeFn = |world, entity| {
            let component = world.get::<T>(entity)?;
            ron::to_string(component).ok()
        };
        let deserialize: DeserializeFn = |world, entity, value| {
            if let Ok(component) = ron::from_str::<T>(&value) {
                world.insert(entity, component);
            }
        };
        self.entries.insert(name, (serialize, deserialize));
    }

}

#[derive(Serialize, Deserialize)]
pub struct SceneEntity {
    pub components: HashMap<String, String>,
    pub texture_path: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Scene {
    pub entities: Vec<SceneEntity>
}

pub fn save_scene(
    world: &World,
    registry: &ComponentRegistry,
    entities: &[Entity],
    asset_server: &AssetServer,
    _device: &wgpu::Device,
    _queue: &wgpu::Queue,
) -> Scene {
    let mut scene = Scene { entities: Vec::new() };

    for &entity in entities {
        let mut components = HashMap::new();
        let texture_path: Option<String> = world.get::<Sprite>(entity)
            .and_then(|sprite| asset_server.get_path(sprite.texture))
            .map(|path| path.to_string());

        for (name, (serialize, _deserialize)) in &registry.entries {
            if let Some(value) = serialize(world, entity) {
                components.insert(name.to_string(), value);
            }
        }
        scene.entities.push( SceneEntity { components, texture_path });
    }
    scene
}

pub fn load_scene(
    world: &mut World,
    registry: &ComponentRegistry,
    scene: &Scene,
    asset_server: &mut AssetServer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (Vec<Entity>, Vec<String>) {
    let mut spawned = Vec::new();
    let mut errors = Vec::new();

    for scene_entity in &scene.entities {
        let entity = world.spawn();
        for (name, value) in &scene_entity.components {
            if let Some((_serialize, deserialize)) = registry.entries.get(name.as_str()) {
                deserialize(world, entity, value.clone());
            } else {
                errors.push(format!("Unknown component {}", name))
            }
        }

        if let Some(path) = &scene_entity.texture_path {
            let handle = asset_server.load_texture(device, queue, path);
            world.insert(entity, Sprite { texture: handle });
        }

        spawned.push(entity);
    }
    (spawned, errors)
}

pub fn spawn_prefab(
    world: &mut World,
    registry: &ComponentRegistry,
    prefab: &Scene,
    at: [f32; 2],
    asset_server: &mut AssetServer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> Vec<Entity> {
    let (spawned, errors) = load_scene(world, registry, prefab, asset_server, device, queue);
    for error in errors {
        eprintln!("Spawn prefabs: {}", error)
    }

    for &entity in &spawned {
        if let Some(position) = world.get_mut::<Position>(entity) {
            position.x = at[0];
            position.y = at[1];
        }
    }
    spawned
}

pub struct NotSaveable;

#[test]
fn registry_serialize_deserialize_round_trip() {
    let mut registry = ComponentRegistry::new();
    registry.register::<Position>("Position");
    registry.register::<Velocity>("Velocity");

    let mut world_a = World::new();
    let entity_a = world_a.spawn();
    world_a.insert(entity_a, Position { x: 1.0, y: 2.0 });
    world_a.insert(entity_a, Velocity { x: 0.5, y: -0.5 });

    let (pos_serialize, _) = registry.entries.get("Position").unwrap();
    let pos_value = pos_serialize(&world_a, entity_a);
    println!("{:?}", pos_value);
    assert!(pos_value.is_some());

    let (vel_serialize, _) = registry.entries.get("Velocity").unwrap();
    let vel_value = vel_serialize(&world_a, entity_a);
    println!("{:?}", vel_value);
    assert!(vel_value.is_some());

    let mut world_b = World::new();
    let entity_b = world_b.spawn();

    let (_, pos_deserialize) = registry.entries.get("Position").unwrap();
    pos_deserialize(&mut world_b, entity_b, pos_value.unwrap());

    let (_, vel_deserialize) = registry.entries.get("Velocity").unwrap();
    vel_deserialize(&mut world_b, entity_b, vel_value.unwrap());

    assert_eq!(world_b.get::<Position>(entity_b), world_a.get::<Position>(entity_a));
    assert_eq!(world_b.get::<Velocity>(entity_b), world_a.get::<Velocity>(entity_a));
}

#[test]
fn save_scene_produces_readable_ron() {
    let mut registry = ComponentRegistry::new();
    registry.register::<Position>("Position");
    registry.register::<Velocity>("Velocity");
    registry.register::<Collider>("Collider");

    let (device, queue) = crate::assets::test_device();
    let asset_server = AssetServer::new(&device);

    let mut world = World::new();

    let e1 = world.spawn();
    world.insert(e1, Position { x: 1.0, y: 1.0 });
    world.insert(e1, Velocity { x: 1.0, y: 0.0 });
    world.insert(e1, Collider {
        shape: ColliderShape::Aabb{ half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let e2 = world.spawn();
    world.insert(e2, Position { x: 5.0, y: 0.0 });
    world.insert(e2, Velocity { x: -1.0, y: 0.0 });
    world.insert(e2, Collider {
        shape: ColliderShape::Circle{ radius: 0.5 },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let scene = save_scene(&world, &registry, &[e1, e2], &asset_server, &device, &queue);

    let pretty_string = ron::ser::PrettyConfig::default();
    let ron_string = ron::ser::to_string_pretty(&scene, pretty_string).unwrap();
    println!("{}", ron_string);

    std::fs::write("test_scene.ron", &ron_string).unwrap();

    assert_eq!(scene.entities.len(), 2);
}

#[test]
fn load_scene_round_trips_saved_scene(){
    let mut registry = ComponentRegistry::new();
    registry.register::<Position>("Position");
    registry.register::<Velocity>("Velocity");
    registry.register::<Collider>("Collider");

    let (device, queue) = crate::assets::test_device();
    let asset_server = AssetServer::new(&device);
    let mut asset_server = asset_server; // needs to be mut for load_scene

    let mut world_a = World::new();

    let e1 = world_a.spawn();
    world_a.insert(e1, Position { x: 1.0, y: 1.0});
    world_a.insert(e1, Velocity { x: 1.0, y: 1.0});
    world_a.insert(e1, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let scene = save_scene(&world_a, &registry, &[e1], &asset_server, &device, &queue);

    let mut world_b = World::new();
    let (spawned, errors) = load_scene(&mut world_b, &registry, &scene, &mut asset_server, &device, &queue);

    assert!(errors.is_empty());
    assert_eq!(spawned.len(), 1);
    assert_eq!(world_b.get::<Position>(spawned[0]), world_a.get::<Position>(e1));
    assert_eq!(world_b.get::<Velocity>(spawned[0]), world_a.get::<Velocity>(e1));
    assert_eq!(world_b.get::<Collider>(spawned[0]), world_a.get::<Collider>(e1));
}

#[test]
fn load_scene_report_unregistered_entity() {
    let mut registry = ComponentRegistry::new();
    registry.register::<Position>("Position");
    registry.register::<Velocity>("Velocity");

    let (device, queue) = crate::assets::test_device();
    let asset_server = AssetServer::new(&device);
    let mut asset_server = asset_server;

    let mut world_a = World::new();

    let e1 = world_a.spawn();
    world_a.insert(e1, Position { x: 1.0, y: 1.0 });
    world_a.insert(e1, Velocity { x: 1.0, y: 0.0 });

    let scene = save_scene(&world_a, &registry, &[e1], &asset_server, &device, &queue);

    let mut partial_registry = ComponentRegistry::new();
    partial_registry.register::<Position>("Position");

    let mut world_b = World::new();
    let (spawned, errors) = load_scene(&mut world_b, &partial_registry, &scene, &mut asset_server, &device, &queue);

    assert!(!errors.is_empty());
    assert_eq!(world_b.get::<Position>(spawned[0]), world_a.get::<Position>(e1));
    assert!(errors[0].contains("Velocity"));
}

#[test]
fn loading_prefab_multiple_times_creates_independent_entities() {
    let mut registry = ComponentRegistry::new();
    registry.register::<Position>("Position");
    registry.register::<Velocity>("Velocity");
    registry.register::<Collider>("Collider");

    let (device, queue) = crate::assets::test_device();
    let mut asset_server = AssetServer::new(&device);

    let mut world = World::new();
    let template = world.spawn();
    world.insert(template, Position { x: 0.0, y: 0.0 });
    world.insert(template, Velocity { x: 1.0, y: 0.0 });
    world.insert(template, Collider {
        shape: ColliderShape::Aabb{ half_extents: [0.5, 0.5]},
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let prefab = save_scene(&world, &registry, &[template], &asset_server, &device, &queue);

    let (spawned_1, errors_1) = load_scene(&mut world, &registry, &prefab, &mut asset_server, &device, &queue);
    let (spawned_2, errors_2) = load_scene(&mut world, &registry, &prefab, &mut asset_server, &device, &queue);
    let (spawned_3, errors_3) = load_scene(&mut world, &registry, &prefab, &mut asset_server, &device, &queue);

    assert!(errors_1.is_empty());
    assert!(errors_2.is_empty());
    assert!(errors_3.is_empty());

    let e1 = spawned_1[0];
    let e2 = spawned_2[0];
    let e3 = spawned_3[0];

    assert_ne!(e1, e2);
    assert_ne!(e2, e3);
    assert_ne!(e1, e3);

    assert_eq!(world.get::<Position>(e1), world.get::<Position>(template));
    assert_eq!(world.get::<Position>(e2), world.get::<Position>(template));
    assert_eq!(world.get::<Position>(e3), world.get::<Position>(template));
}

#[test]
fn spawn_prefab_positions_entity_correctly() {
    let mut registry = ComponentRegistry::new();
    registry.register::<Position>("Position");
    registry.register::<Velocity>("Velocity");
    registry.register::<Collider>("Collider");

    let (device, queue) = crate::assets::test_device();
    let mut asset_server = AssetServer::new(&device);

    // build a template entity and save it as a prefab
    let mut world = World::new();
    let template = world.spawn();
    world.insert(template, Position { x: 0.0, y: 0.0 });
    world.insert(template, Velocity { x: 1.0, y: 0.0 });
    world.insert(template, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let prefab = save_scene(&world, &registry, &[template], &asset_server, &device, &queue);

    // spawn it at a specific position
    let spawned = spawn_prefab(&mut world, &registry, &prefab, [10.0, 20.0], &mut asset_server, &device, &queue);

    assert_eq!(spawned.len(), 1);
    let entity = spawned[0];

    // Position should be overwritten to `at`, not the prefab's saved 0.0/0.0
    let position = world.get::<Position>(entity).unwrap();
    assert_eq!(position.x, 10.0);
    assert_eq!(position.y, 20.0);

    // other components should still carry over from the prefab unchanged
    assert_eq!(world.get::<Velocity>(entity), world.get::<Velocity>(template));
    assert_eq!(world.get::<Collider>(entity), world.get::<Collider>(template));
}