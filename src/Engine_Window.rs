use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};
use std::sync::Arc;
use wgpu::util::DeviceExt;
use std::collections::HashSet;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::event::ElementState;
use crate::ecs::{World, Position, Velocity, Entity,};
use crate::physics::{
    Collider, ColliderShape, SpatialGrid, CollisionState, CollisionEvent,
    computer_current_collision, diff_collisions, resolve_collision, test_aabb_aabb,
    raycast, RaycastHit,
};
use crate::assets::{AssetServer, Handle, Texture, Sprite, DrawOrder};
use crate::animation::{ClipServer, Animator, animation_system, Frame, AnimationClip};
use crate::audio::{AudioState, AudioServer, AudioClip, AudioSource, audio_system};
use rodio::Player;
use rodio::buffer::SamplesBuffer;
use std::num::NonZero;
use crate::text::{FontServer, FontAtlas, string_to_quads};
use glam::{Mat4, Vec3, Quat};
use crate::scene::{Scene, save_scene, load_scene, ComponentRegistry, NotSaveable};
use crate::state_machine::{StateMachineServer, State, state_machine_system};

#[derive(Default)]
struct InputState {
    keys_held: HashSet<KeyCode>,
}

impl InputState {
    fn is_held(&self, key: KeyCode) -> bool {
        self.keys_held.contains(&key)
    }
}

struct App{
    window: Option<Arc<Window>>,
    gpu_state: Option<GpuState>,
    audio_state: Option<AudioState>,
    audio_server: Option<AudioServer>,
    state_machine_server: StateMachineServer,
    test_player: Option<Player>,
    last_update: Option<std::time::Instant>,
    accumulator: f32,
    input: InputState,
    world: World,
    spatial_grid: SpatialGrid,
    collision_state: CollisionState,
    hit_clip: Option<Handle<AudioClip>>,
    selected_entity: Option<Entity>,
    component_registry: ComponentRegistry,
    egui_state: Option<egui_winit::State>,
    debug_text: String,
}

const FIX_TIMESTEP: f32 = 1.0 / 60.0;

fn physics_system(world: &mut World, dt: f32, grid: &mut SpatialGrid, collision_state: &mut CollisionState) -> Vec<CollisionEvent> {
    let velocities: Vec<(Entity, Velocity)> = world.query1::<Velocity>()
        .map(|(entity, v)| (entity, *v))
        .collect();
    
    for (entity, velocity) in velocities {
        if let Some(position) = world.get_mut::<Position>(entity) {
            position.x += velocity.x * dt;
            position.y += velocity.y * dt;
        }
    }

    grid.clear();
    
    let collidables: Vec<(Entity, Position, Collider)> = world.query2::<Position, Collider>()
        .into_iter()
        .map(|(e, p, c)| (e, *p, *c))
        .collect();

    for (entity, position, collider) in &collidables {
        grid.insert(*entity, [position.x, position.y], collider);
    }

    let current = computer_current_collision(world, grid);

    for (&(a, b), info) in &current {
        resolve_collision(world, a, b, info);
    }

    let events = diff_collisions(&collision_state.active_pairs, &current);

    for event in &events {
        match event {
            CollisionEvent::Enter(a, b, _) => println!("Enter: {:?} <-> {:?}", a, b),
            CollisionEvent::Exit(a, b) => println!("Exit: {:?} <-> {:?}", a, b),
            CollisionEvent::Stay(_, _, _,) => {}
        }
    }

    collision_state.active_pairs = current.keys().copied().collect();

    events
}

struct DrawBatch {
    texture: Handle<Texture>,
    range: std::ops::Range<u32>
}

fn collect_sprite_instances(world: &World, clip_server: &ClipServer) -> (Vec<InstanceData>, Vec<(Handle<Texture>, std::ops::Range<u32>)>, ) {
    let mut entries: Vec<(Entity, Position, Sprite, DrawOrder)> = world.query2::<Position, Sprite>()
        .into_iter()
        .map(|(entity, position, sprite)| {
            let draw_order = world.get::<DrawOrder>(entity).copied().unwrap_or(DrawOrder(0));
            (entity, *position, *sprite, draw_order)
        })
        .collect();
    
    entries.sort_by_key(|(_, _, _, draw_order)| draw_order.0);

    let mut instances = Vec::new();
    let mut batches: Vec<(Handle<Texture>, std::ops::Range<u32>)> = Vec::new();

    for (entity, position, sprite, _) in &entries {
        let transform = Mat4::from_translation(Vec3::new(position.x, position.y, 0.0));

        let (uv_offset, uv_scale) = match world.get::<Animator>(*entity) {
            Some(animator) => clip_server.get_clip(animator.clip.clone())
                .and_then(|clip| clip.frames.get(animator.frame as usize))
                .map(|frame| (frame.offset, frame.size))
                .unwrap_or(([0.0, 0.0], [1.0, 1.0])),
            None => ([0.0, 0.0], [1.0, 1.0]),
        };

        let instance_data = InstanceData {
            transform: transform.to_cols_array_2d(),
            uv_offset,
            uv_scale,
            color: [1.0, 1.0, 1.0, 1.0],
        };

        let start_index = instances.len() as u32;
        instances.push(instance_data);

        match batches.last_mut() {
            Some((last_texture, range)) if *last_texture == sprite.texture => {
                range.end = start_index + 1;
            }

            _ => {
                batches.push((sprite.texture, start_index..start_index + 1));
            }
        }
    }

    (instances, batches)
}

fn ui_rect_instance(pos: [f32; 2], size: [f32; 2], color: [f32; 4]) -> InstanceData {
    let transform = Mat4::from_scale_rotation_translation(
        Vec3::new(size[0], -size[1], 1.0),
        Quat:: IDENTITY,
        Vec3::new(pos[0], pos[1], 0.0),
    );

    InstanceData {
        transform: transform.to_cols_array_2d(),
        uv_offset: [0.0, 0.0],
        uv_scale: [1.0, 1.0],
        color,
    }
}

impl ApplicationHandler for App{
    fn resumed(&mut self, event_loop: &ActiveEventLoop){
        let window_attributes = Window::default_attributes()
            .with_title("Cloudless Engine");
        
        let window = Arc::new(event_loop
            .create_window(window_attributes)
            .unwrap()
        );

        let mut gpu_state = pollster::block_on(GpuState::new(window.clone()));
        let egui_state = egui_winit::State::new(
            egui::Context::default(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            None,
            Some(gpu_state.device.limits().max_texture_dimension_2d as usize),
        );
        self.egui_state = Some(egui_state);
        let audio_state = AudioState::new();
        let mut audio_server = AudioServer::new(audio_state.handle.mixer().clone());
        self.audio_state = Some(audio_state);

        let test_clip = audio_server.load_audio_clip("assets/test_sound.wav").unwrap();
        self.hit_clip = Some(test_clip.clone());

        let font_handle = gpu_state.font_server.load_font(
            &gpu_state.device,
            &gpu_state.queue,
            &mut gpu_state.asset_server,
            "assets/jetbrains_mono_font.ron",
            "assets/jetbrains_mono_atlas.png",
        );
        gpu_state.ui_font = Some(font_handle);

        let panel_texture = gpu_state.asset_server.load_texture(&gpu_state.device, &gpu_state.queue, "assets/white_pixel.png");
        gpu_state.ui_panel_texture = Some(panel_texture);

        self.audio_server = Some(audio_server);
        self.window = Some(window.clone());
        self.gpu_state = Some(gpu_state);

        {
            let gpu_state = self.gpu_state.as_mut().unwrap();
            let handle = gpu_state.asset_server.load_texture (
                &gpu_state.device,
                &gpu_state.queue,
                "assets/placeholder.png"
            );
            
            let white_pixel_handle = gpu_state.asset_server.load_texture(
                &gpu_state.device,
                &gpu_state.queue,
                "assets/white_pixel.png"
            );

            let draw_order_test_a = self.world.spawn();
            self.world.insert(draw_order_test_a, Position { x: -0.3, y: 0.0 });
            self.world.insert(draw_order_test_a, Sprite { texture: handle });
            self.world.insert(draw_order_test_a, DrawOrder(0));

            let draw_order_test_b = self.world.spawn();
            self.world.insert(draw_order_test_b, Position { x: 0.0, y: 0.0 });
            self.world.insert(draw_order_test_b, Sprite { texture: white_pixel_handle });
            self.world.insert(draw_order_test_b, DrawOrder(1));

            let draw_order_test_c = self.world.spawn();
            self.world.insert(draw_order_test_c, Position { x: 0.3, y: 0.0 });
            self.world.insert(draw_order_test_c, Sprite { texture: handle });
            self.world.insert(draw_order_test_c, DrawOrder(2));

            let clip_handle = gpu_state.clip_server.load_clip("assets/placeholder_anim.ron");

            let state_machine_handle = self.state_machine_server.load_state_machine(
                "assets/test_state_machine.ron",
                &mut gpu_state.clip_server,
            );

            let idle_clip = self.state_machine_server
                .get(state_machine_handle.clone())
                .unwrap()
                .states
                .get("idle")
                .unwrap()
                .clip.clone();

            let entities_needing_sprite: Vec<Entity> = self.world.query1::<Velocity>()
                .map(|(entity, _)| entity)
                .collect();            
                        
            for (i, entity) in entities_needing_sprite.into_iter().enumerate() {
                self.world.insert(entity, Sprite { texture: handle });

                if i == 0 {
                    self.world.insert(entity, Animator {
                        clip: idle_clip.clone(),
                        elapsed: 0.0,
                        frame: 0,
                        playing: true,
                    });
                    self.world.insert(entity, State {
                        machine: state_machine_handle.clone(),
                        current: "idle".to_string(),
                    });
                }
            }
        }
       

        window.request_redraw();
    }

    fn window_event(
        &mut self, 
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let egui_consumed = match (self.egui_state.as_mut(), self.window.as_ref()) {
            (Some(state), Some(window)) => state.on_window_event(window, &event).consumed,
            _ => false,
        };

        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::RedrawRequested => {
                let now = std::time::Instant::now();
                let last = self.last_update.get_or_insert(now);
                let mut frame_time = (now - *last).as_secs_f32();
                *last = now;

                frame_time = frame_time.min(0.25);
                self.accumulator += frame_time;

                let mut collision_events: Vec<CollisionEvent> = Vec::new();

                while self.accumulator >= FIX_TIMESTEP {
                    let events = physics_system(&mut self.world, FIX_TIMESTEP, &mut self.spatial_grid, &mut self.collision_state);
                    collision_events.extend(events);
                    self.accumulator -= FIX_TIMESTEP;
                }

                if let Some(clip) = &self.hit_clip {
                    for event in &collision_events {
                        if let CollisionEvent::Enter(a, b, _) = event {
                            let a_busy = self.world.get::<AudioSource>(*a).map_or(false, |s| s.should_play);
                            if !a_busy {
                                self.world.insert(*a, AudioSource::new(clip.clone(), false, true));
                            }

                            let b_busy = self.world.get::<AudioSource>(*b).map_or(false, |s| s.should_play);
                            if !b_busy {
                                self.world.insert(*b, AudioSource::new(clip.clone(), false, true));
                            }
                        }
                    }
                }

                if let Some(audio_server) = self.audio_server.as_ref() {
                    audio_system(&mut self.world, audio_server)
                }

                state_machine_system(&mut self.world, &self.state_machine_server);

                if let Some(gpu_state) = self.gpu_state.as_mut(){
                    animation_system(&mut self.world, &gpu_state.clip_server, frame_time);                    
                    editor_system(&mut self.world, &self.input, self.selected_entity, frame_time);

                    let selected_text = match self.selected_entity {
                        Some(entity) => format!("Selected: {:?}", entity),
                        None => "Selcted: none".to_string()
                    };

                    let mut ui_lines = vec![
                        format!("Collisions: {}", self.collision_state.active_pairs.len()),
                        format!("Entities: {}", self.world.live_entities().count()),
                        selected_text,
                    ];

                    let game_texture_id = gpu_state.game_texture_id;
                    let tex_w = gpu_state.config.width;
                    let tex_h = gpu_state.config.height;
                    let mut viewport_px = [tex_w, tex_h];
                    let mut pick_request: Option<(egui::Pos2, egui::Rect)> = None;


                    let (paint_jobs, mut texture_delta, screen) = {
                        let window = self.window.as_ref().unwrap();
                        let egui_state = self.egui_state.as_mut().unwrap();
                        let raw_input = egui_state.take_egui_input(window);
                        let ctx = egui_state.egui_ctx().clone();

                        let full_output = ctx.run_ui(raw_input, |ui| {
                            egui::Panel::left("inspector").show(ui, |ui| {
                                ui.label("side panel");
                                ui.text_edit_singleline(&mut self.debug_text);
                                ui.take_available_space();
                            });
                            egui::CentralPanel::no_frame().show(ui, |ui| {
                                let size = ui.available_size();
                                let ppp = ui.pixels_per_point();
                                let w_px = ((size.x * ppp).round() as u32).clamp(1, tex_w);
                                let h_px = ((size.y * ppp).round() as u32).clamp(1, tex_h);
                                viewport_px = [w_px, h_px];

                                let uv = egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(w_px as f32 / tex_w as f32, h_px as f32 / tex_h as f32),
                                );

                                let response = ui.add(
                                    egui::Image::new((game_texture_id, size))
                                        .uv(uv)
                                        .sense(egui::Sense::click()),
                                );
                                if response.clicked() {
                                    if let Some(pos) = response.interact_pointer_pos() {
                                        pick_request = Some((pos, response.rect));
                                    }
                                }   
                            });
                        });

                        egui_state.handle_platform_output(window, full_output.platform_output);
                        let paint_jobs = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
                        let screen = egui_wgpu::ScreenDescriptor {
                            size_in_pixels: [gpu_state.config.width, gpu_state.config.height],
                            pixels_per_point: full_output.pixels_per_point,
                        };
                        (paint_jobs, full_output.textures_delta, screen)
                    };

                    gpu_state.set_game_viewport(viewport_px);

                    if let Some((pos, rect)) = pick_request {
                        let world_point = gpu_state.camera.screen_to_world(
                            pos.x - rect.min.x,
                            pos.y - rect.min.y,
                            rect.width(),
                            rect.height(),
                        );
                        self.selected_entity = pick_entity(&self.world, world_point);
                    }

                    if let Some(entity) = self.selected_entity {
                        let draw_order_text = match self.world.get::<DrawOrder>(entity) {
                            Some(drawo_order) => format!("Draw Order: {}", drawo_order.0),
                            None => "Draw Order: 0 (default)".to_string(),
                        };
                        ui_lines.push(draw_order_text);

                        if let Some(state) = self.world.get::<State>(entity) {
                            let animator_path = self.world.get::<Animator>(entity) 
                                .and_then(|animator| gpu_state.clip_server.get_path(animator.clip.clone()))
                                .unwrap_or("?");
                        
                            let resolved_path = self.state_machine_server.get(state.machine.clone())
                                .and_then(|machine| machine.states.get(&state.current))
                                .and_then(|def| gpu_state.clip_server.get_path(def.clip.clone()))
                                .unwrap_or("?");
                            
                            ui_lines.push(format!(
                                "State: {} (Playing: {}, Resolved: {})",
                                state.current, animator_path, resolved_path
                            ));
                        }
                    }

                    gpu_state.game_render(&self.world, &ui_lines, self.selected_entity);
                    if gpu_state.present_frame(&paint_jobs, &mut texture_delta, &screen).is_err() {
                        event_loop.exit();
                    }
                }
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
            }

            WindowEvent::Resized(new_size) => {
                if let Some(gpu_state) = self.gpu_state.as_mut() {
                    gpu_state.resize(new_size.width, new_size.height);
                }
            }
            
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(key_code) = event.physical_key {
                    match event.state {
                        ElementState::Pressed if !egui_consumed => {
                            self.input.keys_held.insert(key_code);

                            if !event.repeat {
                                if key_code == KeyCode::KeyN {
                                    self.world.spawn();
                                }

                                if key_code == KeyCode::F5 {
                                    if let Some(gpu_state) = self.gpu_state.as_ref() {
                                        let saveable: Vec<Entity> = self.world.live_entities()
                                            .filter(|&e| self.world.get::<NotSaveable>(e).is_none())
                                            .collect();

                                        let scene = save_scene(
                                            &self.world,
                                            &self.component_registry,
                                            &saveable,
                                            &gpu_state.asset_server,
                                            &gpu_state.device,
                                            &gpu_state.queue,
                                        );

                                        let pretty = ron::ser::PrettyConfig::default();
                                        if let Ok(ron_string) = ron::ser::to_string_pretty(&scene, pretty) {
                                            let _ = std::fs::write("assets/editor_scene.ron", ron_string);
                                        }
                                    }
                                }

                                if key_code == KeyCode::F9 {
                                    let to_despawn: Vec<Entity> = self.world.live_entities().collect();
                                    for entity in to_despawn {
                                        self.world.despawn(entity);
                                    }
                                    self.selected_entity = None;

                                    if let Some(gpu_state) = self.gpu_state.as_mut() {
                                        if let Ok(contents) = std::fs::read_to_string("assets/editor_scene.ron") {
                                            if let Ok(scene) = ron::from_str::<Scene>(&contents) {
                                                let (spawned, errors) = load_scene(
                                                    &mut self.world,
                                                    &self.component_registry,
                                                    &scene,
                                                    &mut gpu_state.asset_server,
                                                    &gpu_state.device,
                                                    &gpu_state.queue,
                                                );

                                                for &entity in &spawned {
                                                    let pos = self.world.get::<Position>(entity);
                                                    let vel = self.world.get::<Velocity>(entity);
                                                    println!("LOADED entity={:?} pos={:?} vel={:?}", entity, pos, vel);
                                                }

                                                for error in errors {
                                                    eprintln!("Load Scene: {}", error);
                                                }
                                            }
                                        }
                                    }
                                    self.last_update = Some(std::time::Instant::now());
                                    self.accumulator = 0.0;
                                }

                                if key_code == KeyCode::KeyV {
                                    let stateful: Vec<Entity> = self.world.query1::<State>()
                                        .map(|(entity, _)| entity)
                                        .collect();
                                    
                                    for entity in stateful {
                                        if let Some(velocity) = self.world.get_mut::<Velocity>(entity) {
                                            if velocity.x.abs() < 0.05 {
                                                velocity.x = 0.5;
                                            } else {
                                                velocity.x = 0.0;
                                            }                          
                                        }
                                    }
                                }

                                if key_code == KeyCode::KeyR {
                                    if let Some(entity) = self.selected_entity {
                                        if let Some(position) = self.world.get::<Position>(entity) {
                                            let origin = [position.x, position.y];
                                            let direction = [1.0, 0.0];
                                            let max_distance =  50.0;
                                            let mask = u32::MAX;

                                            match raycast(&self.world, origin, direction, max_distance, mask, Some(entity)) {
                                                Some(hit) => {
                                                    println!(
                                                        "RAYCAST from={:?} origin={:?} dir={:?} -> hit={:?} point={:?} distance={:.4}",
                                                        entity, origin, direction, hit.entity, hit.point, hit.distance
                                                    );
                                                }
                                                None => {
                                                    println!(
                                                        "RAYCAST from={:?} origin={:?} dir={:?} -> no hit",
                                                        entity, origin, direction
                                                    );
                                                }
                                            }
                                        }
                                    } else {
                                        println!("RAYCAST: no entity selected");
                                    }
                                }
                            }
                        }
                        ElementState::Pressed => {}
                        ElementState::Released => { self.input.keys_held.remove(&key_code); }
                    }
                }
            }        

            WindowEvent::Focused(false) => self.input.keys_held.clear(),
            _ => {}
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct CameraUniform {
    view_proj: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct SpriteVertex {
    position: [f32; 2],
    uv: [f32; 2],
}

const QUAD_VERTICES: &[SpriteVertex] = &[
    SpriteVertex { position: [-0.5, 0.5], uv: [0.0, 0.0]},
    SpriteVertex { position: [-0.5, -0.5], uv: [0.0, 1.0]},
    SpriteVertex { position: [0.5, -0.5], uv: [1.0, 1.0]},
    SpriteVertex { position: [0.5, 0.5], uv: [1.0, 0.0]},
];
const QUAD_INDICES: &[u16] = &[0, 1, 2, 0, 2, 3,];

struct Camera {
    position: glam::Vec3,
    half_width: f32,
    half_height: f32,
}

impl Camera {
    fn build_view_project_matrix(&self) -> Mat4 {
        let view = Mat4::from_translation(-self.position);
        let proj = Mat4::orthographic_rh(
            -self.half_width, self.half_width,
            -self.half_height, self.half_height,
            -1.0, 1.0
        );
        proj * view
    }

    fn screen_to_world(
        &self,
        pixel_x: f32,
        pixel_y: f32,
        window_width: f32,
        window_height: f32,
    ) -> glam::Vec2 {
        let ndc_x = (pixel_x / window_width) * 2.0 - 1.0;
        let ndc_y = -((pixel_y / window_height) * 2.0 - 1.0);

        let view_proj = self.build_view_project_matrix();
        let inverse = view_proj.inverse();

        let world_pos = inverse * glam::Vec4::new(ndc_x, ndc_y, 0.0, 1.0);

        glam::Vec2::new(world_pos.x, world_pos.y)
    }

}

fn ui_view_proj(width: f32, height: f32,) -> Mat4 {
    Mat4::orthographic_rh(0.0, width, height, 0.0, -1.0, 1.0)
}

fn create_game_target(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> (wgpu::Texture, wgpu::TextureView, wgpu::TextureView) {
    let egui_format = config.format.remove_srgb_suffix();
    let view_formats: &[wgpu::TextureFormat] = if config.format.is_srgb() { &[egui_format] } else { &[] };

    
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Game Target"),
        size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
             | wgpu::TextureUsages::TEXTURE_BINDING
             | wgpu::TextureUsages::COPY_SRC,
        view_formats,
    });

    let render_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let egui_view = texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(egui_format),
        ..Default::default()
    });
    
    (texture, render_view, egui_view)
}

fn selection_outline_instances(world: &World, selected: Option<Entity>) -> Vec<InstanceData> {
    let Some(entity) = selected else { return Vec::new() };
    let Some(position) = world.get::<Position>(entity) else { return Vec::new() };
    let Some(collider) = world.get::<Collider>(entity) else { return Vec::new() };

    let half_extents = match collider.shape {
        ColliderShape::Aabb { half_extents } => half_extents,
        ColliderShape::Circle { radius } => [radius, radius],
    };

    let cx = position.x + collider.offset[0];
    
    let cy = position.y + collider.offset[1];

    const THICKNESS: f32 = 0.05;
    const PADDING: f32 = 0.05;

    let w = half_extents[0] * 2.0 + PADDING * 2.0;
    let h = half_extents[1] * 2.0 + PADDING * 2.0;
    let color = [1.0, 1.0, 0.0, 1.0];

    vec![
        ui_rect_instance([cx, cy + h / 2.0 - THICKNESS / 2.0], [w, THICKNESS], color), // top
        ui_rect_instance([cx, cy - h / 2.0 + THICKNESS / 2.0], [w, THICKNESS], color), // bottom
        ui_rect_instance([cx - w / 2.0 + THICKNESS / 2.0, cy], [THICKNESS, h - 2.0 * THICKNESS], color), // left
        ui_rect_instance([cx + w / 2.0 - THICKNESS / 2.0, cy], [THICKNESS, h - 2.0 * THICKNESS], color), // right
    ]
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct InstanceData {
    pub(crate) transform: [[f32; 4]; 4],
    pub(crate) uv_offset: [f32; 2],
    pub(crate) uv_scale: [f32; 2],
    pub(crate) color: [f32; 4],
}

struct GpuState {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    vertex_buffer: wgpu::Buffer,
    ui_camera_buffer: wgpu::Buffer,
    ui_camera_bind_group: wgpu::BindGroup,
    font_server: FontServer,
    ui_font: Option<Handle<FontAtlas>>,
    render_pipeline: wgpu::RenderPipeline,
    camera: Camera,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    index_buffer: wgpu::Buffer,
    instance_buffer: wgpu::Buffer,
    asset_server: AssetServer,
    clip_server: ClipServer,
    ui_panel_texture: Option<Handle<Texture>>,
    instance_capacity: usize,
    egui_renderer: egui_wgpu::Renderer,
    game_texture: wgpu::Texture,
    game_view: wgpu::TextureView,
    game_texture_id: egui::TextureId,
    game_viewport: [u32; 2],
}

impl GpuState {
    async fn new(window: Arc<Window>) -> Self {
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).unwrap();
        
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::default(),
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                ..Default::default()
            })
            .await
            .unwrap();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: None,
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            })
            .await
            .unwrap();
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width, size.height)
            .unwrap();
        let caps = surface.get_capabilities(&adapter);
        if caps.usages.contains(wgpu::TextureUsages::COPY_DST) {
            config.usage |= wgpu::TextureUsages::COPY_DST;
        }
        surface.configure(&device, &config);
        let (game_texture, game_view, game_egui_view) = create_game_target(&device, &config);

        let camera = Camera {
            position: glam::Vec3::ZERO,
            half_width: 1.0,
            half_height: 1.0,
        };

        let camera_uniform = CameraUniform {
            view_proj : camera.build_view_project_matrix().to_cols_array_2d(),
        };

        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Camera Buffer"),
            contents: bytemuck::cast_slice(&[camera_uniform]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let camera_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Camera Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Camera Bind Group"),
            layout: &camera_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let ui_camera_uniform = CameraUniform {
            view_proj: ui_view_proj(config.width as f32, config.height as f32,).to_cols_array_2d(),
        };

        let ui_camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("UI Camera Buffer"),
            contents: bytemuck::cast_slice(&[ui_camera_uniform]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let ui_camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UI Camera Bind Group"),
            layout: &camera_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: ui_camera_buffer.as_entire_binding(),
            }],
        });
        let font_server = FontServer::new();

        let asset_server = AssetServer::new(&device);

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor{
            label: Some("Vertex Buffer"),
            contents: bytemuck::cast_slice(QUAD_VERTICES),
            usage: wgpu::BufferUsages::VERTEX
        });

        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor{
            label: Some("Index Buffer"),
            contents: bytemuck::cast_slice(QUAD_INDICES),
            usage: wgpu::BufferUsages::INDEX
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor{
            label: Some("Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor{
            label: Some("Pipeline Layout"),
            bind_group_layouts: &[Some(&camera_bind_group_layout), Some(asset_server.bind_group_layout())],
            immediate_size: 0,
        });

        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor{
            label: Some("Render Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState{
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[
                    Some(wgpu::VertexBufferLayout{
                        array_stride: std::mem::size_of::<SpriteVertex>() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: std::mem::size_of::<[f32; 2]>() as wgpu::BufferAddress,
                            shader_location: 1,
                        },
                    ],
                }),
                    Some(wgpu::VertexBufferLayout{
                        array_stride: std::mem::size_of::<InstanceData>() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &[
                            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 0, shader_location: 2 },
                            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 16, shader_location: 3 },
                            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 32, shader_location: 4 },
                            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 48, shader_location: 5 },
                            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 64, shader_location: 6 },
                            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 72, shader_location: 7 },
                            wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: 80, shader_location: 8 },
                        ]
                    })                           
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState{
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState{
                    format: config.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Instance Buffer"),
            size: (std::mem::size_of::<InstanceData>() * 64) as wgpu::BufferAddress,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut egui_renderer = egui_wgpu::Renderer::new(
            &device,
            config.format,
            egui_wgpu::RendererOptions::default(),
        );

        let game_texture_id = egui_renderer.register_native_texture(
            &device, &game_egui_view, wgpu::FilterMode::Nearest,
        );

        let clip_server = ClipServer::new();

        let game_viewport = [config.width, config.height];

        Self {
            surface,
            device,
            queue,
            config: config,
            vertex_buffer,
            render_pipeline,
            camera,
            camera_buffer,
            camera_bind_group,
            index_buffer,
            instance_buffer,
            instance_capacity: 64,
            asset_server,
            clip_server,
            ui_camera_bind_group,
            ui_camera_buffer,
            font_server,
            ui_font: None,
            ui_panel_texture: None,
            egui_renderer,
            game_texture,
            game_view,
            game_texture_id,
            game_viewport,
        }
    }

    fn game_render(
        &mut self, 
        world: &World, 
        ui_lines: &[String], 
        selected: Option<Entity>,
        ) {
        let (mut instances, batches) = collect_sprite_instances(&world, &self.clip_server);

        let selection_range = self.ui_panel_texture.map(|texture| {
            let start = instances.len() as u32;
            instances.extend(selection_outline_instances(world, selected));
            (texture, start..(instances.len() as u32))
        });

        let ui_rect_range = self.ui_panel_texture.map(|texture| {
            let start = instances.len() as u32;
            const CHAR_WIDTH: f32 = 16.0;
            const LINE_HEIGHT: f32 = 28.0;
            const PADDING: f32 = 8.0;

            let max_chars = ui_lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
            let panel_w = (max_chars as f32) * CHAR_WIDTH + PADDING * 2.0;
            let panel_h = (ui_lines.len() as f32) * LINE_HEIGHT + PADDING;

            instances.push(ui_rect_instance([6.0, 6.0], [panel_w, panel_h], [0.05, 0.05, 0.5, 1.0]));
            (texture, start..(instances.len() as u32))
        });
        
        let ui_range = self.ui_font.as_ref().and_then(|handle| {
            self.font_server.get_font(handle.clone()).map(|font| {
                let start = instances.len() as u32;
                const LINE_HEIGHT: f32 = 28.0;
                for (i, line) in ui_lines.iter().enumerate() {
                    let y = 10.0 + (i as f32) * LINE_HEIGHT;
                    instances.extend(string_to_quads(line, font, [10.0, y], [16.0, 24.0]));
                }
                (font.texture, start..(instances.len() as u32))
            })
        });

        if instances.len() > self.instance_capacity {
            let mut new_capacity = self.instance_capacity.max(1);
            while new_capacity < instances.len() {
                new_capacity += 2;
            }

            self.instance_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Instance Buffer"),
                size: (std::mem::size_of::<InstanceData>() * new_capacity) as wgpu::BufferAddress,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instance_capacity = new_capacity;
        }

        self.queue.write_buffer(
            &self.instance_buffer,
            0,
            bytemuck::cast_slice(&instances),
        );
        
        let view_proj = self.camera.build_view_project_matrix();
        self.queue.write_buffer(
            &self.camera_buffer,
            0,
            bytemuck::cast_slice(&[CameraUniform { view_proj: view_proj.to_cols_array_2d() }]),
        );

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });
        
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Clear Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.game_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.1,
                            g: 0.2, 
                            b: 0.3,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                        
                    }
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            render_pass.set_pipeline(&self.render_pipeline);
            render_pass.set_viewport(
                0.0, 0.0,
                self.game_viewport[0] as f32, self.game_viewport[1] as f32,
                0.0, 1.0,
            );
            render_pass.set_bind_group(0, &self.camera_bind_group, &[]);
            render_pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            render_pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
            render_pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
            
            for batch in batches {
                if let Some(bind_group) = self.asset_server.get_bind_group(batch.0) {
                    render_pass.set_bind_group(1, bind_group, &[]);
                    render_pass.draw_indexed(0..6, 0, batch.1.clone());
                }
            }

            if let Some((texture, range)) = selection_range {
                if let Some(bind_group) = self.asset_server.get_bind_group(texture) {
                    render_pass.set_bind_group(1, bind_group, &[]);
                    render_pass.draw_indexed(0..6, 0, range);
                }
            }

            render_pass.set_bind_group(0, &self.ui_camera_bind_group, &[]);

            if let Some((texture, range)) = ui_rect_range {
                if let Some(bind_group) = self.asset_server.get_bind_group(texture) {
                    render_pass.set_bind_group(1, bind_group, &[]);
                    render_pass.draw_indexed(0..6, 0, range);
                }
            }
            if let Some((texture, range)) = ui_range {
                if let Some(bind_group) = self.asset_server.get_bind_group(texture) {
                    render_pass.set_bind_group(1, bind_group, &[]);
                    render_pass.draw_indexed(0..6, 0, range);
                }
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
    }

    fn present_frame(
        &mut self,
        paint_jobs: &[egui::ClippedPrimitive],
        texture_delta: &mut egui::TexturesDelta,
        screen: &egui_wgpu::ScreenDescriptor,
    ) -> Result<(), ()> {
        for (id, image_deltas) in texture_delta.set.drain() {
            for image_delta in image_deltas {
                self.egui_renderer.update_texture(&self.device, &self.queue, id, &image_delta);
            }
        }
        let to_free: Vec<egui::TextureId> = texture_delta.free.drain().collect();

        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => {t},
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => {
                println!("Suboptimal");
                self.surface.configure(&self.device, &self.config);
                t
            }
            wgpu::CurrentSurfaceTexture::Timeout => { println!("Timeout"); return Ok(()); }
            wgpu::CurrentSurfaceTexture::Occluded => { println!("Occluded"); return Ok(()); }
            wgpu::CurrentSurfaceTexture::Validation => { println!("Validation"); return Ok(()); }
            wgpu::CurrentSurfaceTexture::Outdated => {
                println!("Outdated");
                self.surface.configure(&self.device, &self.config);
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                println!("Lost");
                return Err(());
            }
        };

        let view = surface_texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Present Encoder")
        });
        
        let egui_cmd_bufs = self.egui_renderer.update_buffers(
            &self.device, &self.queue, &mut encoder, paint_jobs, screen,
        );

        {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui Pass"), 
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None, 
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut render_pass = render_pass.forget_lifetime();
            self.egui_renderer.render(&mut render_pass, paint_jobs, screen);
        }

        for id in &to_free {
            self.egui_renderer.free_texture(id);
        }

        self.queue.submit(egui_cmd_bufs.into_iter().chain(std::iter::once(encoder.finish())));
        self.queue.present(surface_texture);
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);

            let (game_texture, game_view, game_egui_view) = create_game_target(&self.device, &self.config);
            self.game_texture = game_texture;
            self.game_view = game_view;

            self.egui_renderer.update_egui_texture_from_wgpu_texture(
                &self.device, &game_egui_view, wgpu::FilterMode::Nearest, self.game_texture_id,
            );

            let view_proj = ui_view_proj(width as f32, height as f32);
            self.queue.write_buffer(
                &self.ui_camera_buffer,
                0,
                bytemuck::cast_slice(&[CameraUniform { view_proj: view_proj.to_cols_array_2d() }])
            )
        }
    }   

    fn set_game_viewport(&mut self, size: [u32; 2]) {
        let w = size[0].clamp(1, self.config.width);
        let h = size[1].clamp(1, self.config.height);
        self.game_viewport = [w, h];
        self.camera.half_width = self.camera.half_height * (w as f32 / h as f32);
    }
}

pub fn pick_entity(world: &World, point: glam::Vec2) -> Option<Entity> {
    let point_collider = Collider {
        shape: ColliderShape::Aabb{ half_extents: [0.0, 0.0] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    };

    let mut best: Option<(Entity, f32)> = None;

    for (entity, position, collider) in world.query2::<Position, Collider>() {
        if test_aabb_aabb([point.x, point.y], &point_collider, [position.x, position.y], collider).is_some() {
            let area = collider_area(collider);
            if best.map_or(true, |(_, best_area)| area < best_area) {
                best = Some((entity, area));
            }
        }
    }

    best.map(|(entity, _)| entity)
}

fn collider_area(collider: &Collider) -> f32 {
    match collider.shape {
        ColliderShape::Aabb { half_extents } => (2.0 * half_extents[0]) * (2.0 * half_extents[1]),
        ColliderShape::Circle { radius } => std::f32::consts::PI * radius * radius
    }
}

const EDIT_MOVE_SPEED: f32 = 1.0;

pub fn editor_system(world: &mut World, input: &InputState, selected: Option<Entity>, dt: f32) {
    let Some(entity) = selected else { return };

    let Some(position) = world.get_mut::<Position>(entity) else { return };

    if input.is_held(KeyCode::ArrowLeft) { position.x -= EDIT_MOVE_SPEED * dt; }
    if input.is_held(KeyCode::ArrowRight) { position.x += EDIT_MOVE_SPEED * dt; }
    if input.is_held(KeyCode::ArrowUp) { position.y += EDIT_MOVE_SPEED * dt; }
    if input.is_held(KeyCode::ArrowDown) { position.y -= EDIT_MOVE_SPEED * dt; }
}

pub fn run() {
    let event_loop = EventLoop::new().unwrap();

    let mut world = World::new();

    let e1 = world.spawn();
    world.insert(e1, Position {x: -0.9, y: 0.0});
    world.insert(e1, Velocity {x: 0.3, y: 0.0});
    world.insert(e1, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let e2 = world.spawn();
    world.insert(e2, Position {x: 0.9, y: 0.0});
    world.insert(e2, Velocity {x: -0.2, y: -0.1});
    world.insert(e2, Collider {
        shape: ColliderShape::Aabb { half_extents: [0.5, 0.5] },
        offset: [0.0, 0.0],
        is_trigger: false,
        layer: u32::MAX,
        mask: u32::MAX,
    });

    let mut component_registry = ComponentRegistry::new();
    component_registry.register::<Position>("Position");
    component_registry.register::<Velocity>("Velocity");
    component_registry.register::<Collider>("Collider");
    component_registry.register::<Animator>("Animator");
    component_registry.register::<State>("State");
    component_registry.register::<DrawOrder>("DrawOrder");



    let mut app = App { 
        window: None,
        gpu_state: None,
        audio_state: None,
        audio_server: None,
        state_machine_server: StateMachineServer::new(),
        test_player: None,
        hit_clip: None,
        last_update: None,
        accumulator: 0.0,
        input: InputState::default(),
        world,
        spatial_grid: SpatialGrid::new(1.0),
        collision_state: CollisionState::default(),
        selected_entity: None,
        component_registry,
        egui_state: None,
        debug_text: String::new(),
    };
    event_loop.run_app(&mut app).unwrap();
}

#[test]
fn generate_placeholder_animation_clip() {
    let clip = AnimationClip {
        frames: vec![
            Frame { offset: [0.0, 0.0], size: [0.5, 0.5], duration: 0.5},
            Frame { offset: [0.5, 0.0], size: [0.5, 0.5], duration: 0.5},
            Frame { offset: [0.0, 0.5], size: [0.5, 0.5], duration: 0.5},
            Frame { offset: [0.5, 0.5], size: [0.5, 0.5], duration: 0.5},
        ],
        looping: true,
    };

    let ron_string = ron::to_string(&clip).unwrap();
    std::fs::write("assets/placeholder_anim.ron", ron_string).unwrap();
}

#[test]
fn draw_order_overrides_texture_batching() {
    let texture_1 = Handle::<Texture> { index: 0, generation: 0, _marker: std::marker::PhantomData };
    let texture_2 = Handle::<Texture> { index: 1, generation: 0, _marker: std::marker::PhantomData };

    let mut world = World::new();

    let a = world.spawn();
    world.insert(a, Position { x: 0.0, y: 0.0 });
    world.insert(a, Sprite { texture: texture_1 });
    world.insert(a, DrawOrder(0));

    let b = world.spawn();
    world.insert(b, Position { x: 0.0, y: 0.0 });
    world.insert(b, Sprite { texture: texture_2 });
    world.insert(b, DrawOrder(1));

    let c = world.spawn();
    world.insert(c, Position { x: 0.0, y: 0.0 });
    world.insert(c, Sprite { texture: texture_1 });
    world.insert(c, DrawOrder(2));

    let clip_server = ClipServer::new();

    let (instances, batches) = collect_sprite_instances(&world, &clip_server);

    assert_eq!(instances.len(), 3);

    // A and C share texture_1 but must NOT be merged, since B (a different
    // texture) sits between them in draw order — three batches, not two.
    assert_eq!(batches.len(), 3);
    assert_eq!(batches[0], (texture_1, 0..1)); // A
    assert_eq!(batches[1], (texture_2, 1..2)); // B
    assert_eq!(batches[2], (texture_1, 2..3)); // C
}