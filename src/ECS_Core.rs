use serde::{Serialize, Deserialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Entity {
    pub index: u32,
    pub generation: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Position {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Velocity {
    pub x: f32,
    pub y: f32,
}

#[derive(Default)]
pub struct EntityAllocator {
    generations: Vec<u32>, // generations[i] = current generation of index
    free_indices: Vec<u32>, // stack of indices available for reuse
}

impl EntityAllocator {
    fn allocate(&mut self) -> Entity {
        if let Some(index) = self.free_indices.pop(){
            Entity{
                index,
                generation: self.generations[index as usize],
            }
        } else {
            let index = self.generations.len() as u32;
            self.generations.push(0);
            Entity { index, generation: 0 }
        }
    }

    fn deallocate(&mut self, entity: Entity) {
        self.generations[entity.index as usize] += 1;
        self.free_indices.push(entity.index);
    }

    fn is_alive(&self, entity: Entity) -> bool {
        (entity.index as usize) < self.generations.len() && self.generations[entity.index as usize] == entity.generation
    }

    pub fn live_entities(&self) -> impl Iterator<Item = Entity> + '_ {
        let free: std::collections::HashSet<u32> = self.free_indices.iter().copied().collect();
        (0..self.generations.len() as u32) 
            .filter(move |index| !free.contains(index))
            .map(move |index| Entity { index, generation: self.generations[index as usize] })
    }
}

pub struct ComponentStorage<T> {
    dense: Vec<T>,
    dense_entities: Vec<Entity>,
    sparse: Vec<Option<u32>>,
}

impl<T> Default for ComponentStorage<T> {
    fn default() -> Self {
        Self {
            dense: Vec::new(),
            dense_entities: Vec::new(),
            sparse: Vec::new()
        }
    }
}

impl<T> ComponentStorage<T> {
    fn insert(&mut self, entity: Entity, component: T) {
        let idx = entity.index as usize;
        if idx >= self.sparse.len(){
            self.sparse.resize(idx + 1, None);
        }
        if let Some(existing_dense_idx) = self.sparse[idx]{
            self.dense[existing_dense_idx as usize] = component;
        } else {
            self.dense.push(component);
            self.dense_entities.push(entity);
            self.sparse[idx] = Some((self.dense.len() - 1) as u32);
        }
    }

    pub fn get(&self, entity: Entity) -> Option<&T> {
        let idx = entity.index as usize;
        let dense_idx = *self.sparse.get(idx)?.as_ref()?;
        self.dense.get(dense_idx as usize)
    }


    fn remove_component(&mut self, entity: Entity) -> Option<T>{
        let idx = entity.index as usize;
        let dense_idx = *self.sparse.get(idx)?.as_ref()? as usize;
        let last_idx = self.dense.len() - 1;
        self.dense.swap(dense_idx, last_idx);
        self.dense_entities.swap(dense_idx, last_idx);
        let removed = self.dense.pop();
        self.dense_entities.pop();
        self.sparse[idx] = None;
        if dense_idx < self.dense.len(){
            let moved_entity = self.dense_entities[dense_idx];
            self.sparse[moved_entity.index as usize] = Some(dense_idx as u32);
        }
        removed 
    }

    pub fn get_mut(&mut self, entity: Entity) -> Option<&mut T> {
        let idx = entity.index as usize;
        let dense_idx = *self.sparse.get(idx)?.as_ref()? as usize;
        self.dense.get_mut(dense_idx as usize)
    }

    pub fn contains(&self, entity: Entity) -> bool {
        let idx = entity.index as usize;
        matches!(self.sparse.get(idx), Some(Some(_)))
    }

    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)>{
        self.dense_entities.iter().copied().zip(self.dense.iter())
    }

    pub fn len(&self) -> usize {
        self.dense.len()
    }
}

use std::any::{Any, TypeId};

trait AnyStorage: Any{
    fn remove(&mut self, entity: Entity);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: 'static> AnyStorage for ComponentStorage<T> {
    fn remove(&mut self, entity: Entity){
        self.remove_component(entity);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

use std::collections::HashMap;

#[derive(Default)]
pub struct World {
    allocator: EntityAllocator,
    storages: HashMap<TypeId, Box<dyn AnyStorage>>,
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spawn(&mut self) -> Entity {
        self.allocator.allocate()
    }

    pub fn insert<T: 'static>(&mut self, entity: Entity, component: T) {
        let storage_entry = self.storages
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(ComponentStorage::<T>::default())); 
        storage_entry
            .as_any_mut()
            .downcast_mut::<ComponentStorage<T>>()
            .unwrap()
            .insert(entity, component);
    }

    pub fn get<T: 'static>(&self, entity: Entity) -> Option<&T> {
        let boxed_storage: &Box<dyn AnyStorage> = self.storages.get(&TypeId::of::<T>())?;
        let storage: &ComponentStorage<T> = boxed_storage.as_any().downcast_ref::<ComponentStorage<T>>()?;
        storage.get(entity)
    }

    pub fn get_mut<T: 'static>(&mut self, entity: Entity) -> Option<&mut T> {
        let boxed_storage: &mut Box<dyn AnyStorage> = self.storages.get_mut(&TypeId::of::<T>())?;
        let storage: &mut ComponentStorage<T> = boxed_storage.as_any_mut().downcast_mut::<ComponentStorage<T>>()?;
        storage.get_mut(entity)
    }

    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.allocator.is_alive(entity){
            return false;
        }

        for storage in self.storages.values_mut() {
            storage.remove(entity);
        }
        self.allocator.deallocate(entity);

        true
    }

    pub fn query1<T: 'static>(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.storages
            .get(&TypeId::of::<T>())
            .into_iter()
            .flat_map(|boxed| {
                boxed.as_any()
                    .downcast_ref::<ComponentStorage<T>>()
                    .unwrap()
                    .iter()
            })
    }

    pub fn query2<A: 'static, B: 'static>(&self) -> Vec<(Entity, &A, &B)> {
        let storage_a: Option<&ComponentStorage<A>> = self.storages
            .get(&TypeId::of::<A>())
            .map(|boxed| boxed.as_any().downcast_ref::<ComponentStorage<A>>().unwrap());
        let storage_b: Option<&ComponentStorage<B>> = self.storages
            .get(&TypeId::of::<B>())
            .map(|boxed| boxed.as_any().downcast_ref::<ComponentStorage<B>>().unwrap());
               
        let (storage_a, storage_b) = match (storage_a, storage_b) {
            (Some(a), Some(b)) => (a, b),
            _ => return Vec::new(),
        };

        if storage_a.len() > storage_b.len() {
            storage_b.iter()
                .filter_map(|(entity, b_component)| {
                    storage_a.get(entity).map(|a_component| (entity, a_component, b_component))
                })
                .collect()
        } else {
            storage_a.iter()
                .filter_map(|(entity, a_component)| {
                    storage_b.get(entity).map(|b_component| (entity, a_component, b_component))
                })
                .collect()
        }
    }

    pub fn live_entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.allocator.live_entities()
    }
}



#[test]
fn reused_slot_has_incremented_generation() {
    let mut alloc = EntityAllocator::default();
    let e1 = alloc.allocate();
    alloc.deallocate(e1);
    let e2 = alloc.allocate();
    assert_eq!(e1.index, e2.index);
    assert_ne!(e1.generation, e2.generation);
    assert!(!alloc.is_alive(e1));
    assert!(alloc.is_alive(e2));
}

#[test]
fn insert_then_get(){
    let mut storage = ComponentStorage::<i32>::default();
    let e = Entity{ index: 3, generation: 0 };
    storage.insert(e, 42);
    assert_eq!(storage.get(e), Some(&42));
}

#[test]
fn removing_middle_element_does_not_corrupt_others() {
    let mut storage = ComponentStorage::<i32>::default();
    let a = Entity{ index: 0, generation: 0};
    let b = Entity{ index: 1, generation: 0};
    let c = Entity{ index: 2, generation: 0};

    storage.insert(a, 100);
    storage.insert(b, 200);
    storage.insert(c, 300);

    storage.remove_component(b);

    assert_eq!(storage.get(a), Some(&100));
    assert_eq!(storage.get(c), Some(&300));
    assert_eq!(storage.get(b), None);
}

#[test]
fn iter_yields_all_inserted_components(){
    let mut storage = ComponentStorage::<i32>::default();
    let a = Entity{ index:0, generation: 0 };
    let b = Entity{ index:1, generation: 0 };
    let c = Entity{ index:2, generation: 0 };
    
    storage.insert(a, 100);
    storage.insert(b, 200);
    storage.insert(c, 300);

    let results: Vec<(Entity, &i32)> = storage.iter().collect();
    
    assert_eq!(results.len(), 3);
    assert!(results.contains(&(a, &100)));
    assert!(results.contains(&(b, &200)));
    assert!(results.contains(&(c, &300)));
}

#[test]
fn despawn_removes_from_every_storage(){
    let mut world = World::new();
    let e = world.spawn();
    world.insert(e, 42i32);
    world.insert(e, "hello");
    world.despawn(e);
    assert_eq!(world.get::<i32>(e), None);
    assert_eq!(world.get::<&str>(e), None);
}

#[test]
fn query2_excludes_partial_matches() {
    let mut world = World::new();
    let a = world.spawn();
    let b = world.spawn();
    world.insert(a, 1i32);
    world.insert(a, "has velocity");
    world.insert(b, 2i32); // no matching &str component

    let results = world.query2::<i32, &str>();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0, a);
}

#[test]
fn position_round_trips_through_ron() {
    let original = Position { x: 1.0, y: 2.0};

    let serialized = ron::to_string(&original).unwrap();
    println!("{}", serialized);

    let deserialized: Position = ron::from_str(&serialized).unwrap();

    assert_eq!(original, deserialized);
}

#[test]
fn velocity_round_trips_through_ron() {
    let original = Velocity { x: 1.0, y: 2.0};

    let serialized = ron::to_string(&original).unwrap();
    println!("{}", serialized);

    let deserialized: Velocity = ron::from_str(&serialized).unwrap();

    assert_eq!(original, deserialized);
}