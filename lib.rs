#![allow(non_snake_case)]

#[path = "src/application.rs"]
pub mod application;

#[path = "src/core/mod.rs"]
pub mod core;

#[path = "src/game_thread.rs"]
pub mod game_thread;

#[path = "src/scene/mod.rs"]
pub mod scene;

mod third_party;

pub mod prelude {
    pub use crate::register_component;
    pub use crate::{
        application::Application,
        core::{
            components::{
                CameraComponent, Component, ComponentArena, ComponentArenaError,
                ComponentArenaStats, ComponentHandle, ComponentId, ComponentMut, ComponentRef,
                LightComponent, ReadOnlyComponentHandle, TransformComponent,
            },
            graphics::directx12::{
                BufferDesc, BufferMemory, DescriptorHeap, Dx12Config, Dx12Context, Dx12Result,
                GpuBuffer, GpuTexture, QueueType, TextureDesc,
            },
            managers::{
                BaseRenderer, GraphicsManager, GraphicsManagerError, InputManager, KeyboardKey,
                MouseButton, SceneError, SceneManager,
            },
        },
        game_thread::{
            BoxedGameThreadCommand, CurrentGameThreadIndex, GameThreadCommand,
            GameThreadCommandResult, GameThreadContext, ProcessSceneComponentsCommand,
            QueueBoxedGameThreadCommand, QueueGameThreadCommand,
        },
        scene::{Object, ObjectId, ObjectReadOnly, SceneReadOnly},
    };
}
