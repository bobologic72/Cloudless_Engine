fn main() {
    ewd::run();
}

#[path = "ECS_Core.rs"]
mod ecs;

#[path= "Engine_Window.rs"]
mod ewd;

#[path = "Core_Physics.rs"]
mod physics;

#[path = "Scene.rs"]
mod scene;

#[path = "ECS_Assets.rs"]
mod assets;

#[path = "Core_Animation.rs"]
mod animation;

#[path = "Core_Audio.rs"]
mod audio;

#[path = "ECS_Slots.rs"]
mod slots;

#[path = "Core_Text.rs"]
mod text;

#[path = "Core_State_Machine.rs"]
mod state_machine;