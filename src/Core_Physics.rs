use crate::ecs::{Entity, World, Position, Velocity};
use std::collections::HashMap;
use serde::{Serialize, Deserialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum ColliderShape {
    Aabb { half_extents: [f32; 2]},
    Circle { radius: f32},
}

fn default_layer_mask() -> u32 {
    u32::MAX
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Collider {
    pub shape: ColliderShape,
    pub offset: [f32; 2],
    pub is_trigger: bool,
    #[serde(default = "default_layer_mask")]
    pub layer: u32,
    #[serde(default = "default_layer_mask")]
    pub mask: u32,
}

pub struct SpatialGrid {
    cell_size: f32,
    cells: HashMap<(i32, i32), Vec<Entity>>,
}

impl SpatialGrid {
    pub fn new(cell_size: f32) -> Self {
        Self { cell_size, cells: HashMap::new() }
    }

    pub fn clear(&mut self) {
        self.cells.clear();
    }

    pub fn insert(&mut self, entity: Entity, pos: [f32; 2], collider: &Collider) {
        let (half_extents, cx, cy) = match collider.shape {
            ColliderShape::Aabb { half_extents } => {
                (half_extents, pos[0] + collider.offset[0], pos[1] + collider.offset[1])
            }
            ColliderShape::Circle { radius } => {
                ([radius, radius], pos[0] + collider.offset[0], pos[1] + collider.offset[1])
            }
        };

        let min_x = cx - half_extents[0];
        let min_y = cy - half_extents[1];
        let max_x = cx + half_extents[0];
        let max_y = cy + half_extents[1];

        let min_cell_x = (min_x / self.cell_size).floor() as i32;
        let min_cell_y = (min_y / self.cell_size).floor() as i32;
        let max_cell_x = (max_x / self.cell_size).floor() as i32;
        let max_cell_y = (max_y / self.cell_size).floor() as i32;

        for cell_x in min_cell_x..=max_cell_x {
            for cell_y in min_cell_y..=max_cell_y {
                self.cells.entry((cell_x, cell_y)).or_insert_with(Vec::new).push(entity);
            }
        }
    }

    pub fn candidate_pairs(&self) -> Vec<(Entity, Entity)> {
        let mut pairs = Vec::new();
        for entities in self.cells.values() {
            for i in 0..entities.len() {
                for j in (i + 1)..entities.len() {
                    pairs.push((entities[i], entities[j]));
                }
            }
        }
        pairs
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CollisionInfo {
    pub normal: [f32; 2],
    pub depth: f32,
}

pub enum CollisionEvent {
    Enter(Entity, Entity, CollisionInfo),
    Stay(Entity, Entity, CollisionInfo),
    Exit(Entity, Entity)
}

#[derive(Default)]
pub struct CollisionState {
    pub active_pairs: std::collections::HashSet<(Entity, Entity)>,
}

pub(crate) fn test_aabb_aabb(a_pos: [f32; 2], a: &Collider, b_pos: [f32; 2], b: &Collider) -> Option<CollisionInfo> {
    let (a_half, a_cx, a_cy) = aabb_center_and_half_extents(a_pos, a);
    let (b_half, b_cx, b_cy) = aabb_center_and_half_extents(b_pos, b);

    let overlap_x = (a_half[0] + b_half[0]) - (a_cx - b_cx).abs();
    let overlap_y = (a_half[1] + b_half[1]) - (a_cy - b_cy).abs();

    if overlap_x <= 0.0 || overlap_y <= 0.0 {
        return None;
    }

    if overlap_x < overlap_y {
        let direction = if a_cx < b_cx { -1.0 } else { 1.0 };
        Some(CollisionInfo { normal: [direction, 0.0], depth: overlap_x})
    } else {
        let direction = if a_cy < b_cy { -1.0 } else { 1.0 };
        Some(CollisionInfo { normal: [0.0, direction], depth: overlap_y})
    }
}

fn aabb_center_and_half_extents(pos: [f32; 2], collider: &Collider) -> ([f32; 2], f32, f32) {
    let cx = pos[0] + collider.offset[0];
    let cy = pos[1] + collider.offset[1];
    let half_extents = match collider.shape{
        ColliderShape::Aabb { half_extents } => half_extents,
        ColliderShape::Circle { radius } => [radius, radius],
    };
    (half_extents, cx, cy)
}

fn normalize_pair(a: Entity, b: Entity) -> (Entity, Entity) {
    if a.index <= b.index { (a, b) } else { (b, a) }
}

pub fn diff_collisions(
    previous: &std::collections::HashSet<(Entity, Entity)>,
    current: &std::collections::HashMap<(Entity, Entity), CollisionInfo>,
) -> Vec<CollisionEvent> {
    let mut events = Vec::new();

    for (&pair, &info) in current {
        if previous.contains(&pair) {
            events.push(CollisionEvent::Stay(pair.0, pair.1, info));
        } else {
            events.push(CollisionEvent::Enter(pair.0, pair.1, info));
        }
    }

    for &pair in previous {
        if !current.contains_key(&pair) {
            events.push(CollisionEvent::Exit(pair.0, pair.1));
        }
    }
    events
}

pub fn computer_current_collision(
    world: &World,
    grid: &SpatialGrid,
) -> std::collections::HashMap<(Entity, Entity), CollisionInfo> {
    let mut current = std::collections::HashMap::new();

    for (a, b) in grid.candidate_pairs() {
        let (a_pos, a_collider) = match (world.get::<Position>(a), world.get::<Collider>(a)) {
            (Some(p), Some(c)) => (*p, *c),
            _ => continue,
        };
        let (b_pos, b_collider) = match (world.get::<Position>(b), world.get::<Collider>(b)) {
            (Some(p), Some(c)) => (*p, *c),
            _ => continue,
        };

        if !layers_can_collide(&a_collider, &b_collider) {
            continue;
        }
        
        if let Some(mut info) = test_aabb_aabb([a_pos.x, a_pos.y], &a_collider, [b_pos.x, b_pos.y], &b_collider) {
            let (first, second) = normalize_pair(a, b);
            if first != a {
                info.normal[0] = -info.normal[0];
                info.normal[1] = -info.normal[1];
            }

            current.insert(normalize_pair(a, b), info);
        }
    }
    current
}

pub fn resolve_collision(world: &mut World, a: Entity, b: Entity, info: &CollisionInfo) {
    let pos_a = world.get::<Position>(a).copied();
    let pos_b = world.get::<Position>(b).copied();
    println!("RESOLVE a={:?} b={:?} normal={:?} depth={:.4} pos_a={:?} pos_b={:?}", a, b, info.normal, info.depth, pos_a, pos_b);

    let a_trigger = world.get::<Collider>(a).map(|c| c.is_trigger).unwrap_or(true);
    let b_trigger = world.get::<Collider>(b).map(|c| c.is_trigger).unwrap_or(true);
    if a_trigger || b_trigger {
        return;
    }

    let correction = info.depth / 2.0;

    if let Some(pos_a) = world.get_mut::<Position>(a) {
        pos_a.x += info.normal[0] * correction;
        pos_a.y += info.normal[1] * correction;
    }
    if let Some(pos_b) = world.get_mut::<Position>(b) {
        pos_b.x -= info.normal[0] * correction;
        pos_b.y -= info.normal[1] * correction;
    }

    let normal = info.normal;
    let vel_a = world.get::<Velocity>(a).copied().unwrap_or(Velocity { x: 0.0, y: 0.0 });
    let vel_b = world.get::<Velocity>(b).copied().unwrap_or(Velocity { x: 0.0, y: 0.0 });

    let relative_vel = [vel_a.x - vel_b.x, vel_a.y - vel_b.y];
    let closing_speed = relative_vel[0] * normal[0] + relative_vel[1] * normal[1];

    if closing_speed >= 0.0 {
        return;
    }

    if let Some(vel_a) = world.get_mut::<Velocity>(a) {
        let dot = vel_a.x * normal[0] + vel_a.y * normal[1];
        vel_a.x -= 2.0 * dot * normal[0];
        vel_a.y -= 2.0 * dot * normal[1];
    }
    if let Some(vel_b) = world.get_mut::<Velocity>(b) {
        let dot = vel_b.x * normal[0] + vel_b.y * normal[1];
        vel_b.x -= 2.0 * dot * normal[0];
        vel_b.y -= 2.0 * dot * normal[1];
    }
}

pub(crate) fn layers_can_collide(a: &Collider, b: &Collider) -> bool {
    (a.mask & b.layer != 0) && (b.mask & a.layer != 0)
}

const EPSILON: f32 = 1e-6;

fn slab_intersect(origin: f32, direction: f32, min: f32, max: f32) -> Option<(f32, f32,)> {
    if direction.abs() < EPSILON {
        if origin < min || origin > max {
            return None;
        }

        Some((f32::NEG_INFINITY, f32::INFINITY))
    } else {
        let t1 = (min - origin) / direction;
        let t2 = (max - origin) / direction;
        Some((t1.min(t2), t1.max(t2)))
    }
}

pub(crate) fn ray_vs_aabb(
    origin: [f32; 2],
    direction: [f32; 2],
    max_distance: f32,
    aabb_center: [f32; 2],
    half_extents: [f32; 2],
) -> Option<f32> {
    let min = [aabb_center[0] - half_extents[0], aabb_center[1] - half_extents[1]];
    let max = [aabb_center[0] + half_extents[0], aabb_center[1] + half_extents[1]];

    let (entry_x, exit_x) = slab_intersect(origin[0], direction[0], min[0], max[0])?;
    let (entry_y, exit_y) = slab_intersect(origin[1], direction[1], min[1], max[1])?;

    let entry = entry_x.max(entry_y);
    let exit = exit_x.min(exit_y);

    if entry > exit {
        return None;
    }
    if exit < 0.0 {
        return None;
    }
    if entry > max_distance {
        return None;
    }

    Some(entry.max(0.0))
}

pub(crate) fn ray_vs_circle(
    origin: [f32; 2],
    direction: [f32; 2],
    max_distance: f32,
    center: [f32; 2],
    radius: f32,
) -> Option<f32> {
    let oc = [origin[0] - center[0], origin[1] - center[1]];

    let b = 2.0 * (oc[0] * direction[0] + oc[1] * direction[1]);
    let c = (oc[0] * oc[0] + oc[1] * oc[1]) - radius * radius;

    let discriminant = b * b - 4.0 * c;
    if discriminant < 0.0 {
        return None;
    }

    let sqrt_disc = discriminant.sqrt();
    let t_minus = (-b - sqrt_disc) / 2.0;
    let t_plus = (-b + sqrt_disc) / 2.0;

    if t_plus < 0.0 {
        return None;
    }
    if t_minus > max_distance {
        return None;
    }

    Some(t_minus.max(0.0))
}

pub struct RaycastHit {
    pub entity: Entity,
    pub point: [f32; 2],
    pub distance: f32,
}

pub fn raycast(
    world: &World,
    origin: [f32; 2],
    direction: [f32; 2],
    max_distance: f32,
    mask: u32,
    ignore: Option<Entity>,
) -> Option<RaycastHit> {
    let len = (direction[0] * direction[0] + direction[1] * direction[1]).sqrt();
    let dir = if len > EPSILON {
        [direction[0] / len, direction[1] / len]
    } else { 
        return None;
    };

    let mut closest: Option<RaycastHit> = None;

    for (entity, position, collider) in world.query2::<Position, Collider>() {
        if Some(entity) == ignore {
            continue;
        }

        if mask & collider.layer == 0 {
            continue;
        }

        let center = [position.x + collider.offset[0], position.y + collider.offset[1]];
        
        let hit_distance = match collider.shape {
            ColliderShape::Aabb { half_extents } => {
                ray_vs_aabb(origin, dir, max_distance, center, half_extents)
            }
            ColliderShape::Circle { radius } => {
                ray_vs_circle(origin, dir, max_distance, center, radius)
            }
        };

        if let Some(distance) = hit_distance {
            let is_closer = match &closest {
                Some(current) => distance < current.distance,
                None => true,
            };
            if is_closer {
                closest = Some(RaycastHit {
                    entity, 
                    point: [origin[0] + dir[0] * distance, origin[1] + dir[1] * distance],
                    distance,
                });
            }
        }
    }

    closest
}


#[test]
fn aabb_aabb_overlap_returns_correct_normal_and_depth() {
    let a_pos = [-0.5, 0.0];
    let b_pos = [0.1, 0.0];
    let a = Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    };

    let b = a;

    let result = test_aabb_aabb(a_pos, &a, b_pos, &b);

    assert!(result.is_some());
    let info = result.unwrap();
    assert!((info.depth - 0.4).abs() < 0.0001);
    assert_eq!(info.normal, [-1.0, 0.0]);
}

#[test]
fn aabb_aabb_no_overlap_returns_none() {
    let a_pos = [-0.5, 0.0];
    let b_pos = [5.0, 0.0];
    let a = Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    };
    let b = a;

    let result = test_aabb_aabb(a_pos, &a, b_pos, &b);
    assert!(result.is_none());
}

#[test]
fn collider_round_trips_through_ron() {
    let original = Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5]},
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    };

    let serialized = ron::to_string(&original).unwrap();
    println!("{}", serialized);

    let deserialized: Collider = ron::from_str(&serialized).unwrap();

    assert_eq!(original, deserialized);
}

#[test]
fn collider_circle_round_trips_through_ron() {
    let original = Collider {
        shape: ColliderShape::Circle { radius: 0.5 },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    };

    let serialized = ron::to_string(&original).unwrap();
    println!("{}", serialized);

    let deserialized: Collider = ron::from_str(&serialized).unwrap();

    assert_eq!(original, deserialized);
}

#[test]
fn non_overlapping_masks_do_not_collide() {
    let a_pos = [0.0, 0.0];
    let b_pos = [0.0, 0.0]; // fully overlapping shapes

    let a = Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: 0b0001,
        mask: 0b0001,
    };

    let b = Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: 0b0010,
        mask: 0b0010,
    };

    // shapes genuinely overlap
    assert!(test_aabb_aabb(a_pos, &a, b_pos, &b).is_some());

    // but layers/masks say they shouldn't interact
    assert!(!layers_can_collide(&a, &b));
}

#[test]
fn layer_filtering_allows_only_intended_pairs() {
    const PLAYER: u32 = 1 << 0;
    const ENEMY:  u32 = 1 << 1;
    const WALL:   u32 = 1 << 2;

    let mut world = World::new();

    let player = world.spawn();
    world.insert(player, Position { x: 0.0, y: 0.0 });
    world.insert(player, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: PLAYER,
        mask: WALL,
    });

    let enemy = world.spawn();
    world.insert(enemy, Position { x: 0.0, y: 0.0 });
    world.insert(enemy, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: ENEMY,
        mask: WALL,
    });

    let wall = world.spawn();
    world.insert(wall, Position { x: 0.0, y: 0.0 });
    world.insert(wall, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: WALL,
        mask: PLAYER | ENEMY,
    });

    let mut grid = SpatialGrid::new(1.0);
    grid.insert(player, [0.0, 0.0], world.get::<Collider>(player).unwrap());
    grid.insert(enemy, [0.0, 0.0], world.get::<Collider>(enemy).unwrap());
    grid.insert(wall, [0.0, 0.0], world.get::<Collider>(wall).unwrap());

    let current = computer_current_collision(&world, &grid);

    assert!(current.contains_key(&normalize_pair(player, wall)));
    assert!(current.contains_key(&normalize_pair(enemy, wall)));
    assert!(!current.contains_key(&normalize_pair(player, enemy)));
    assert_eq!(current.len(), 2);
}

#[test]
fn ray_vs_aabb_hit_within_range() {
    let hit = ray_vs_aabb(
        [0.0, 0.0],
        {
            let d = [1.0, 1.0_f32];
            let len = (d[0]*d[0] + d[1]*d[1]).sqrt();
            [d[0]/len, d[1]/len]
        },
        20.0,
        [4.0, 4.0], // center of box [2,2]..[6,6]
        [2.0, 2.0], // half_extents
    );

    assert!(hit.is_some());
    let distance = hit.unwrap();
    assert!((distance - 2.828).abs() < 0.01);
}

#[test]
fn ray_vs_aabb_too_short_max_distance_returns_none() {
    let hit = ray_vs_aabb(
        [0.0, 0.0],
        {
            let d = [1.0, 1.0_f32];
            let len = (d[0]*d[0] + d[1]*d[1]).sqrt();
            [d[0]/len, d[1]/len]
        },
        1.0, // too short — box starts at distance ~2.828
        [4.0, 4.0],
        [2.0, 2.0],
    );

    assert!(hit.is_none());
}

#[test]
fn ray_vs_aabb_clean_miss_returns_none() {
    let d = [1.0_f32, 3.0];
    let len = (d[0]*d[0] + d[1]*d[1]).sqrt();
    let hit = ray_vs_aabb(
        [0.0, 0.0],
        [d[0]/len, d[1]/len],
        20.0,
        [2.5, 2.5], // center of box [2,2]..[3,3]
        [0.5, 0.5],
    );

    assert!(hit.is_none());
}

#[test]
fn ray_vs_circle_hit_within_range() {
    let hit = ray_vs_circle(
        [0.0, 0.0],
        [1.0, 0.0],
        20.0,
        [5.0, 0.0],
        1.0,
    );

    assert!(hit.is_some());
    let distance = hit.unwrap();
    assert!((distance - 4.0).abs() < 0.0001);
}

#[test]
fn ray_vs_circle_too_short_max_distance_returns_none() {
    let hit = ray_vs_circle(
        [0.0, 0.0],
        [1.0, 0.0],
        3.0, // too short — circle's near edge is at distance 4
        [5.0, 0.0],
        1.0,
    );

    assert!(hit.is_none());
}

#[test]
fn ray_vs_circle_clean_miss_returns_none() {
    // ray moves along +x, circle is well off the x-axis and too far away
    // vertically for the ray to ever reach it
    let hit = ray_vs_circle(
        [0.0, 0.0],
        [1.0, 0.0],
        50.0,
        [5.0, 10.0],
        1.0,
    );

    assert!(hit.is_none());
}

#[test]
fn ray_vs_circle_origin_inside_circle_returns_zero_distance() {
    // origin sits at the circle's center — definitely inside
    let hit = ray_vs_circle(
        [5.0, 0.0],
        [1.0, 0.0],
        20.0,
        [5.0, 0.0],
        1.0,
    );

    assert!(hit.is_some());
    let distance = hit.unwrap();
    assert!((distance - 0.0).abs() < 0.0001);
}

#[test]
fn raycast_returns_nearest_hit_among_multiple_colliders() {
    let mut world = World::new();

    // far box: [8,-0.5]..[9,0.5], hit distance ~8
    let far = world.spawn();
    world.insert(far, Position { x: 8.5, y: 0.0 });
    world.insert(far, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    // near box: [3,-0.5]..[4,0.5], hit distance ~3 -- should win
    let near = world.spawn();
    world.insert(near, Position { x: 3.5, y: 0.0 });
    world.insert(near, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    // middle circle: center [6,0], radius 0.5, hit distance ~5.5
    let middle = world.spawn();
    world.insert(middle, Position { x: 6.0, y: 0.0 });
    world.insert(middle, Collider {
        shape: ColliderShape::Circle { radius: 0.5 },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let result = raycast(&world, [0.0, 0.0], [1.0, 0.0], 20.0, u32::MAX, None);

    assert!(result.is_some());
    let hit = result.unwrap();
    assert_eq!(hit.entity, near);
    assert!((hit.distance - 3.0).abs() < 0.01);
}

#[test]
fn raycast_respects_mask_and_skips_non_matching_layers() {
    let mut world = World::new();

    const WALL: u32 = 1 << 0;
    const ENEMY: u32 = 1 << 1;

    // nearer collider, but on a layer the ray's mask excludes
    let near_wrong_layer = world.spawn();
    world.insert(near_wrong_layer, Position { x: 3.0, y: 0.0 });
    world.insert(near_wrong_layer, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: WALL,
        mask: u32::MAX,
    });

    // farther collider, on a layer the ray's mask includes -- should win
    let far_right_layer = world.spawn();
    world.insert(far_right_layer, Position { x: 8.0, y: 0.0 });
    world.insert(far_right_layer, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: ENEMY,
        mask: u32::MAX,
    });

    let result = raycast(&world, [0.0, 0.0], [1.0, 0.0], 20.0, ENEMY, None);

    assert!(result.is_some());
    assert_eq!(result.unwrap().entity, far_right_layer);
}

#[test]
fn raycast_no_hit_returns_none() {
    let mut world = World::new();

    let entity = world.spawn();
    world.insert(entity, Position { x: 0.0, y: 10.0 });
    world.insert(entity, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let result = raycast(&world, [0.0, 0.0], [1.0, 0.0], 20.0, u32::MAX, None);
    assert!(result.is_none());
}