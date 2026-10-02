use rodio::{Decoder, Source, Player};
use rodio::mixer::Mixer;
use rodio::buffer::SamplesBuffer;
use std::io::BufReader;
use std::fs::File;
use std::num::NonZero;
use crate::assets::Handle;
use crate::slots::Slots;
use crate::ecs::{Entity, World};

#[derive(Debug, Clone, PartialEq)]
pub struct AudioClip {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioClip {
    pub fn load_from_path(path: &str) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let decoder = Decoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;

        let channels = decoder.channels();
        let sample_rate = decoder.sample_rate();

        let samples: Vec<f32> = decoder.collect();
        
        Ok(Self { samples, sample_rate: sample_rate.into(), channels: channels.into() })
    }
}

pub struct LoadedAudioClip {
    pub clip: AudioClip,
    pub path: String,
}

pub struct AudioServer {
    slots: Slots<LoadedAudioClip>,
    path_cache: std::collections::HashMap<String, Handle<AudioClip>>,
    mixer: rodio::mixer::Mixer
}

impl AudioServer {
    pub fn mixer(&self) -> &Mixer {
        &self.mixer
    }

    pub fn new(mixer: rodio::mixer::Mixer) -> Self {
        Self {
            slots: Slots::new(),
            path_cache: std::collections::HashMap::new(),
            mixer
        }
    }

    pub fn load_audio_clip(&mut self, path: &str) -> Result<Handle<AudioClip>, String> {
        if let Some(handle) = self.path_cache.get(path) {
            return Ok(handle.clone());
        }

        let clip = AudioClip::load_from_path(path)?;

        let (index, generation) = self.slots.allocate();
        self.slots.insert(index, LoadedAudioClip { clip, path: path.to_string() });
        let handle = Handle {
            index,
            generation,
            _marker: std::marker::PhantomData
        };
        self.path_cache.insert(path.to_string(), handle.clone());

        Ok(handle)
    }

    pub fn get_clip(&self, handle: Handle<AudioClip>) -> Option<&AudioClip> {
        self.slots.get(handle.index, handle.generation).map(|loaded| &loaded.clip)
    }

    pub fn unload_clip(&mut self, handle: Handle<AudioClip>) {
        if let Some(loaded) = self.slots.free(handle.index, handle.generation) {
            self.path_cache.remove(&loaded.path);
        }
    }
}

pub struct AudioSource {
    pub clip: Handle<AudioClip>,
    pub looping: bool,
    pub should_play: bool,
    sink: Option<Player>, // consider renaming this field to `player` to match the crate's new terminology — your call
}

impl AudioSource {
    pub fn new(clip: Handle<AudioClip>, looping: bool, should_play: bool) -> Self {
        Self { clip, looping, should_play, sink: None }
    }
}

pub fn audio_system(world: &mut World, audio_server: &AudioServer) {
    let entities: Vec<Entity> = world.query1::<AudioSource>()
        .map(|(entity, _)| entity)
        .collect();

    for entity in entities {
        if let Some(source) = world.get_mut::<AudioSource>(entity) {
            if let Some(player) = &source.sink {
                if player.empty() && !source.looping {
                    source.sink = None;
                    source.should_play = false;
                }
            }

            if source.should_play && source.sink.is_none() {
                if let Some(clip) = audio_server.get_clip(source.clip.clone()) {
                    let player = Player::connect_new(&audio_server.mixer);
                    let buffer = SamplesBuffer::new(
                        NonZero::new(clip.channels).unwrap(),
                        NonZero::new(clip.sample_rate).unwrap(),
                        clip.samples.clone(),
                    );
                    if source.looping {
                        player.append(buffer.repeat_infinite());
                    } else {
                        player.append(buffer);
                    }
                    source.sink = Some(player);
                }
            } else if !source.should_play && source.sink.is_some() {
                if let Some(player) = source.sink.take() {
                    player.stop();
                }
            }
        }
    }
}

pub struct AudioState {
    pub handle: rodio::MixerDeviceSink,
}

impl AudioState {
    pub fn new() -> Self {
        let handle = rodio::DeviceSinkBuilder::open_default_sink()
            .expect("open default audio system");

        Self {
            handle
        }
    }
}

pub(crate) fn test_output_stream() -> rodio::MixerDeviceSink {
    rodio::DeviceSinkBuilder::open_default_sink().expect("open default audio stream")
}

#[test]
fn audio_system_starts_playback_when_should_play_is_true() {
    let handle = test_output_stream();
    let mut audio_server = AudioServer::new(handle.mixer().clone());

    let clip_handle = audio_server.load_audio_clip("assets/test_sound.wav").unwrap();

    let mut world = World::new();
    let entity = world.spawn();
    world.insert(entity, AudioSource {
        clip: clip_handle,
        looping: false,
        should_play: true,
        sink: None,
    });

    audio_system(&mut world, &audio_server);

    let source = world.get::<AudioSource>(entity).unwrap();
    assert!(source.sink.is_some());
}

#[test]
fn audio_system_stops_playback_when_should_play_set_false() {
    let handle = test_output_stream();
    let mut audio_server = AudioServer::new(handle.mixer().clone());

    let clip_handle = audio_server.load_audio_clip("assets/test_sound.wav").unwrap();

    let mut world = World::new();
    let entity = world.spawn();
    world.insert(entity, AudioSource {
        clip: clip_handle,
        looping: false,
        should_play: true,
        sink: None,
    });

    audio_system(&mut world, &audio_server);
    assert!(world.get::<AudioSource>(entity).unwrap().sink.is_some());

    world.get_mut::<AudioSource>(entity).unwrap().should_play = false;
    audio_system(&mut world, &audio_server);

    let source = world.get::<AudioSource>(entity).unwrap();
    assert!(source.sink.is_none());
}

#[test]
fn load_audio_clip_caches_by_path() {
    let handle = test_output_stream();
    let mut server = AudioServer::new(handle.mixer().clone());

    let handle_1 = server.load_audio_clip("assets/test_sound.wav").unwrap();
    let handle_2 = server.load_audio_clip("assets/test_sound.wav").unwrap();

    assert_eq!(handle_1, handle_2);
}

#[test]
fn unload_then_reload_produces_different_clip_handle() {
    let handle = test_output_stream();
    let mut server = AudioServer::new(handle.mixer().clone());

    let handle_1 = server.load_audio_clip("assets/test_sound.wav").unwrap();
    server.unload_clip(handle_1.clone());

    assert!(server.get_clip(handle_1.clone()).is_none());

    let handle_2 = server.load_audio_clip("assets/test_sound.wav").unwrap();
    assert!(server.get_clip(handle_2.clone()).is_some());

    assert_ne!(handle_1, handle_2);
    assert_eq!(handle_1.index, handle_2.index);
}