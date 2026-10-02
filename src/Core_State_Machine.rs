use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use crate::assets::Handle;
use crate::animation::{AnimationClip, ClipServer, Frame, Animator};
use crate::slots::Slots;
use crate::ecs::{Entity, World, Velocity};


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Condition {
    SpeedAbove(f32),
    SpeedBelow(f32),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Transition {
    pub target: String,
    pub condition: Condition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDefData {
    pub clip_path: String,
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateMachineData {
    pub initial: String,
    pub states: HashMap<String, StateDefData>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateDef {
    pub clip: Handle<AnimationClip>,
    pub transitions: Vec<Transition>
}

#[derive(Debug, Clone, PartialEq,)]
pub struct StateMachine {
    pub initial: String, 
    pub states: HashMap<String, StateDef>
}

pub struct LoadedStateMachine {
    pub machine: StateMachine,
    pub path: String,
}

pub struct StateMachineServer {
    slots: Slots<LoadedStateMachine>,
    path_cache: HashMap<String, Handle<StateMachine>>,
}

impl StateMachineServer {
    pub fn new() -> Self {
        Self {
            slots: Slots::new(),
            path_cache: HashMap::new(),
        }
    }

    pub fn load_state_machine(
        &mut self,
        path: &str,
        clip_server: &mut ClipServer,
    ) -> Handle<StateMachine> {
        if let Some(handle) = self.path_cache.get(path) {
            return handle.clone();
        }

        let ron_str = std::fs::read_to_string(path)
            .expect("failed to read state machine RON file");
        let data: StateMachineData = ron::from_str(&ron_str)
            .expect("failed to read state machine RON");

        let mut states = HashMap::new();
        for (name, def_data) in data.states {
            let clip = clip_server.load_clip(&def_data.clip_path);
            states.insert(name, StateDef {
                clip, 
                transitions: def_data.transitions
            });
        }

        let machine = StateMachine { initial: data.initial, states };
        let loaded = LoadedStateMachine { machine, path: path.to_string() };

        let (index, generation) = self.slots.allocate();
        self.slots.insert(index, loaded);
        let handle = Handle {
            index, 
            generation,
            _marker: std::marker::PhantomData
        };
        self.path_cache.insert(path.to_string(), handle.clone());

        handle
    }

    pub fn get(&self, handle: Handle<StateMachine>) -> Option<&StateMachine> {
        self.slots.get(handle.index, handle.generation).map(|loaded| &loaded.machine)
    }
}

fn write_test_state_clip(path: &str) {
    let clip = AnimationClip {
        frames: vec![
            Frame { offset: [0.0, 0.0], size: [0.25, 1.0], duration: 0.1 },
            Frame { offset: [0.25, 0.0], size: [0.25, 1.0], duration: 0.1 },
        ],
        looping: true,
    };
    let ron_string = ron::to_string(&clip).unwrap();
    std::fs::write(path, ron_string).unwrap();
}

fn write_test_state_machine(path: &str, idle_clip_path: &str, walking_clip_path: &str) {
    let mut states = HashMap::new();

    states.insert("idle".to_string(), StateDefData {
        clip_path: idle_clip_path.to_string(),
        transitions: vec![
            Transition {
                target: "walking".to_string(),
                condition: Condition::SpeedAbove(0.1),
            },
        ],
    });

    states.insert("walking".to_string(), StateDefData {
        clip_path: walking_clip_path.to_string(),
        transitions: vec![
            Transition {
                target: "idle".to_string(),
                condition: Condition::SpeedBelow(0.1),
            },
        ],
    });

    let data = StateMachineData {
        initial: "idle".to_string(),
        states,
    };

    let ron_string = ron::to_string(&data).unwrap();
    std::fs::write(path, ron_string).unwrap();
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    pub machine: Handle<StateMachine>,
    pub current: String,
}

pub fn restart_animator(animator: &mut Animator, clip: Handle<AnimationClip>) {
    animator.clip = clip;
    animator.elapsed = 0.0;
    animator.frame = 0;
    animator.playing = true;
}

pub fn state_machine_system(
    world: &mut World,
    state_machine_server: &StateMachineServer,
) {
    let entities: Vec<Entity> = world.query1::<State>()
        .map(|(entity, _)| entity)
        .collect();

    for entity in entities {
        let (current_name, machine_handle) = match world.get::<State>(entity) {
            Some(state) => (state.current.clone(), state.machine.clone()),
            None => continue,
        };

        let velocity = world.get::<Velocity>(entity).copied();

        let machine = match state_machine_server.get(machine_handle) {
            Some(m) => m,
            None => continue,
        };
        let current_state_def = match machine.states.get(&current_name) {
            Some(def) => def,
            None => continue,
        };

        let mut new_target: Option<(String, Handle<AnimationClip>)> = None;
        for transition in &current_state_def.transitions {
            let satisfied = match transition.condition {
                Condition::SpeedAbove(threshold) => velocity
                    .map(|v| (v.x * v.x + v.y * v.y).sqrt() > threshold)
                    .unwrap_or(false),
                Condition::SpeedBelow(threshold) => velocity
                    .map(|v| (v.x * v.x + v.y * v.y).sqrt() < threshold)
                    .unwrap_or(false),
            };
            if satisfied {
                if let Some(target_def) = machine.states.get(&transition.target) {
                    new_target = Some((transition.target.clone(), target_def.clip.clone()));
                }
                break;
            }
        }

        if let Some((target_name, target_clip)) = new_target {
            println!("TRANSITION FIRED: {} -> {}", current_name, target_name);
            if let Some(state) = world.get_mut::<State>(entity) {
                state.current = target_name;
            }
            if let Some(animator) = world.get_mut::<Animator>(entity) {
                restart_animator(animator, target_clip);
            }
        }
    }
}

#[test]
fn load_state_machine_caches_by_path_and_resolves_clips() {
    let idle_clip_path = "test_idle_clip.ron";
    let walking_clip_path = "test_walking_clip.ron";
    write_test_state_clip(idle_clip_path);
    write_test_state_clip(walking_clip_path);

    let machine_path = "test_state_machine.ron";
    write_test_state_machine(machine_path, idle_clip_path, walking_clip_path);

    let mut clip_server = ClipServer::new();
    let mut state_machine_server = StateMachineServer::new();

    let handle_1 = state_machine_server.load_state_machine(machine_path, &mut clip_server);
    let handle_2 = state_machine_server.load_state_machine(machine_path, &mut clip_server);

    assert_eq!(handle_1, handle_2);

    let machine = state_machine_server.get(handle_1.clone()).unwrap();
    assert_eq!(machine.initial, "idle");

    let idle_state = machine.states.get("idle").unwrap();
    assert!(clip_server.get_clip(idle_state.clip.clone()).is_some());
    assert_eq!(idle_state.transitions.len(), 1);
    assert_eq!(idle_state.transitions[0].target, "walking");

    let walking_state = machine.states.get("walking").unwrap();
    assert!(clip_server.get_clip(walking_state.clip.clone()).is_some());
} 

#[test]
fn generate_test_state_machine() {
    // Reuses write_test_state_clip's shape, but writes into assets/ instead
    // of the project root, so resumed() can load real, permanent files —
    // not files a plain `cargo test` run would leave scattered in cwd.
    let idle_clip = AnimationClip {
        frames: vec![
            Frame { offset: [0.0, 0.0], size: [0.25, 1.0], duration: 0.3 },
            Frame { offset: [0.25, 0.0], size: [0.25, 1.0], duration: 0.3 },
        ],
        looping: true,
    };
    let idle_ron = ron::to_string(&idle_clip).unwrap();
    std::fs::write("assets/idle_clip.ron", idle_ron).unwrap();

    let walking_clip = AnimationClip {
        frames: vec![
            Frame { offset: [0.5, 0.0], size: [0.25, 1.0], duration: 0.1 },
            Frame { offset: [0.75, 0.0], size: [0.25, 1.0], duration: 0.1 },
        ],
        looping: true,
    };
    let walking_ron = ron::to_string(&walking_clip).unwrap();
    std::fs::write("assets/walking_clip.ron", walking_ron).unwrap();

    write_test_state_machine(
        "assets/test_state_machine.ron",
        "assets/idle_clip.ron",
        "assets/walking_clip.ron",
    );
}