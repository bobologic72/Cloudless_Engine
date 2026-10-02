use serde::{Serialize, Deserialize};
use crate::assets::{Handle};
use crate::slots::Slots;
use crate::ecs::{Entity, World};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq,)]
pub struct Frame {
    pub offset: [f32; 2],
    pub size: [f32; 2],
    pub duration: f32,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq,)]
pub struct AnimationClip {
    pub frames: Vec<Frame>,
    pub looping: bool,
}

pub struct ClipServer {
    slots: Slots<LoadedClip>,
    path_cache: std::collections::HashMap<String, Handle<AnimationClip>>,
}

pub struct LoadedClip{
    pub clip: AnimationClip,
    pub path: String,
}

impl ClipServer {
    pub fn new() -> Self {
        Self {
            slots: Slots::new(),
            path_cache: std::collections::HashMap::new(),
        }
    }


    pub fn load_clip(&mut self, path: &str,) -> Handle<AnimationClip> {
        if let Some(handle) = self.path_cache.get(path) {
            return handle.clone()
        }

        let contents = std::fs::read_to_string(path).unwrap();
        let clip: AnimationClip = ron::from_str(&contents).unwrap();

        let (index, generation) = self.slots.allocate();    
        self.slots.insert(index, LoadedClip { clip, path: path.to_string() });
        let handle = Handle {
            index, 
            generation,
            _marker: std::marker::PhantomData,
        };
        self.path_cache.insert(path.to_string(), handle.clone());

        handle
    }

    pub fn get_clip(&self, handle: Handle<AnimationClip>) ->  Option<&AnimationClip> {
        self.slots.get(handle.index, handle.generation).map(|loaded| &loaded.clip)
    }

    pub fn unload_clip(&mut self, handle: Handle<AnimationClip>) {
        if let Some(loaded) = self.slots.free(handle.index, handle.generation) {
            self.path_cache.remove(&loaded.path);
        }
    }

    pub fn get_path(&self, handle: Handle<AnimationClip>) -> Option<&str> {
        self.slots.get(handle.index, handle.generation).map(|loaded| loaded.path.as_str())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Animator {
    pub clip: Handle<AnimationClip>,
    pub elapsed: f32,
    pub frame: u32,
    pub playing: bool,
}

pub fn animation_system(world: &mut World, clip_server: &ClipServer, dt: f32) {
    let entities: Vec<Entity> = world.query1::<Animator>()
        .map(|(entity, _)| entity)
        .collect();
    
    for entity in entities {
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            if !animator.playing {
                continue;
            }
            
            if let Some(clip) = clip_server.get_clip(animator.clip.clone()) {
                animator.elapsed += dt;

                while animator.elapsed >= clip.frames[animator.frame as usize].duration {
                    animator.elapsed -= clip.frames[animator.frame as usize].duration;
                    animator.frame += 1;

                    if animator.frame as usize == clip.frames.len() {
                        if clip.looping{
                            animator.frame = 0;
                        } else {
                            animator.frame = (clip.frames.len() - 1) as u32;
                            animator.playing = false;
                            break;
                        }
                    }
                }
            }
        }
    }
}

fn write_test_clip(path: &str) {
    let clip = AnimationClip {
        frames: vec![
            Frame { offset: [0.0, 0.0], size: [0.25, 1.0], duration: 0.1 },
            Frame { offset: [0.25, 0.0], size: [0.25, 1.0], duration: 0.1},
        ],
        looping: true
    };
    let ron_string = ron::to_string(&clip).unwrap();
    std::fs::write(path, ron_string).unwrap();
}

#[test]
fn load_clip_caches_by_path() {
    let path = "test_walk_clip.ron";
    write_test_clip(path);

    let mut server = ClipServer::new();

    let handle_1 = server.load_clip(path);
    let handle_2 = server.load_clip(path);

    assert_eq!(handle_1, handle_2);
}

#[test]
fn unload_then_reload_produced_different_clip_handle() {
    let path = "test_walk_clip_2.ron";
    write_test_clip(path);

    let mut server = ClipServer::new();

    let handle_1 = server.load_clip(path);
    server.unload_clip(handle_1.clone());

    assert!(server.get_clip(handle_1.clone()).is_none());

    let handle_2 = server.load_clip(path);
    assert!(server.get_clip(handle_2.clone()).is_some());

    assert_ne!(handle_1, handle_2);
    assert_eq!(handle_1.index, handle_2.index);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_clip_round_trip_through_ron() {
        let clip = AnimationClip {
            frames: vec![
                Frame {
                    offset: [0.0, 0.0],
                    size: [0.25, 1.0],
                    duration: 0.1,
                },
                Frame {
                    offset: [0.25, 0.0],
                    size: [0.25, 1.0],
                    duration: 0.15,
                },
                Frame {
                    offset: [0.5, 0.0],
                    size: [0.25, 1.0],
                    duration: 0.1,
                },
                Frame {
                    offset: [0.55, 0.0],
                    size: [0.25, 1.0],
                    duration: 0.2,
                },
            ],
            looping: true,
        };

        let serialized = ron::to_string(&clip).unwrap();
        let deserialized: AnimationClip = ron::from_str(&serialized).unwrap();

        assert_eq!(clip, deserialized);
    }
}

#[test]
fn animation_system_advances_frame_at_expected_time() {
    let path = "test_anim_advance.ron";
    write_test_clip(path); // 2 frames, each duration 0.1, looping: true

    let mut clip_server = ClipServer::new();
    let clip_handle = clip_server.load_clip(path);

    let mut world = World::new();
    let entity = world.spawn();
    world.insert(entity, Animator {
        clip: clip_handle,
        elapsed: 0.0,
        frame: 0,
        playing: true,
    });

    // Not enough time yet to advance past frame 0 (duration 0.1)
    animation_system(&mut world, &clip_server, 0.05);
    assert_eq!(world.get::<Animator>(entity).unwrap().frame, 0);

    // Push elapsed past the frame-0 boundary (0.05 + 0.06 = 0.11 >= 0.1)
    animation_system(&mut world, &clip_server, 0.06);
    assert_eq!(world.get::<Animator>(entity).unwrap().frame, 1);

    // Push past frame 1's boundary too — clip loops, so it should wrap to 0
    animation_system(&mut world, &clip_server, 0.11);
    assert_eq!(world.get::<Animator>(entity).unwrap().frame, 0);
}

#[test]
fn animation_system_stops_at_last_frame_when_not_looping() {
    let path = "test_anim_nonloop.ron";
    let clip = AnimationClip {
        frames: vec![
            Frame { offset: [0.0, 0.0], size: [0.5, 1.0], duration: 0.1 },
            Frame { offset: [0.5, 0.0], size: [0.5, 1.0], duration: 0.1 },
        ],
        looping: false,
    };
    let ron_string = ron::to_string(&clip).unwrap();
    std::fs::write(path, ron_string).unwrap();

    let mut clip_server = ClipServer::new();
    let clip_handle = clip_server.load_clip(path);

    let mut world = World::new();
    let entity = world.spawn();
    world.insert(entity, Animator {
        clip: clip_handle,
        elapsed: 0.0,
        frame: 0,
        playing: true,
    });

    // Drive well past the end of the clip in one big dt
    animation_system(&mut world, &clip_server, 10.0);

    let animator = world.get::<Animator>(entity).unwrap();
    assert_eq!(animator.frame, 1); // clamped to last valid index, not out of bounds
    assert!(!animator.playing);    // playback stopped

    // Calling again should be a no-op — playing is false, so it should be skipped entirely
    animation_system(&mut world, &clip_server, 5.0);
    let animator = world.get::<Animator>(entity).unwrap();
    assert_eq!(animator.frame, 1);
}