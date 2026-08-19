# DX12Engine

DX12Engine is a Windows-first Rust library for rapidly prototyping DirectX 12
graphics applications. It supplies a game loop, component/object model, scene
graph, input state, explicitly read-only scene versions, persistent game/render
threads, and a native DX12 layer.

## What is implemented

- `Application` owns the main/game loop and Win32 message pump.
- Each scene version's `Object`s store `ComponentHandle`s; component values live
  inline in chunked, per-type buckets in a shared `ComponentArena`.
- Every logical component has a stable `ComponentId`, while its physical chunk
  and entry change between scene versions. There are no arena generations.
- An object can contain at most one component of each Rust type.
- `SceneManager::Instance()` owns a linked list of scene versions. The front is
  consumed by rendering while the back is the next `Processing` version. Scene
  versions have only `Processing` and `Published` states.
- Scene mutations implement the generic `GameThreadCommand` interface and are
  grouped into dependency-aware bundles. Object/component creation, deletion,
  hierarchy changes, and field setters queued during one frame execute on the
  originating game thread at the beginning of the following frame.
- `InputManager::Instance()` is the process-wide keyboard/mouse state and callback
  registry, protected by a mutex.
- `Application` owns persistent game threads driven by bounded command channels.
  Each worker executes a queue of generic `GameThreadCommand` values. The scene
  update is itself a `ProcessSceneComponentsCommand` which queues its successor
  after every frame. Batched preparation, field setters, and updates remain
  separated by worker fences.
- Workers process the component arena rather than object-array chunks. Typed
  component arrays form one deterministic logical sequence, partitioned only by
  `threadId` using `start = total * threadId / threadCount`.
- `SceneManager::PublishCurrentFrame` refuses incomplete frames and returns a
  `SceneReadOnly`. Its `ObjectReadOnly` values cannot outlive their scene version.
- Once rendering and the manager's latest-published lease release a
  `SceneReadOnly`, its arena entries can be recycled automatically.
- `GraphicsManager::Instance()` only submits graphics commands and exposes
  statistics. `render_thread.rs` owns command consumption and renderer execution.
- `Dx12Context::Instance()` owns the DXGI factory, hardware adapter, device,
  direct/compute/copy queues, flip-model swap chain, back buffers, RTV heap,
  per-frame command allocators, command list, and timeline fence.
- `GpuBuffer` and `GpuTexture` use AMD's official D3D12 Memory Allocator v3.1.0.
  `DescriptorHeap` provides thread-safe linear descriptor allocation.
- The context exposes resource transitions, descriptor-table binding,
  vertex/index binding, queue signaling/waits, and idle synchronization.

AMD ships D3D12MA as source-integrated C++, so `build.rs` compiles the vendored
official source and the small bridge in `native/`. Building requires the MSVC
toolchain and Windows SDK.

## Use from another Rust application

```toml
[dependencies]
DX12Engine = { path = "../DX12Engine" }
```

```rust,no_run
use DX12Engine::prelude::*;

#[derive(Clone)]
struct Spinner(f32);

impl Spinner {
    fn SetAngle(&mut self, angle: f32) { self.0 = angle; }
}

impl Component for Spinner {
    fn Name(&self) -> &'static str { "Spinner" }
    fn Update(&mut self, previous_frame: &Self, dt: f32) {
        self.0 = previous_frame.0 + dt;
    }
}

fn main() -> Result<(), String> {
    Application::New()?;

    {
        let mut scene = SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())?;
        let cube = scene.CreateObject("Cube");
        scene
            .CreateComponent(cube, Spinner(0.0))
            .map_err(|error| error.to_string())?;
    }

    let application = Application::Get()?;
    application.borrow_mut().Initialize()?;
    application.borrow_mut().Run()
}
```

Components can read the latest published version while a future version is
processing. Cross-component writes are queued through a typed setter:

```rust,ignore
let latest = scene.LatestPublishedScene().expect("a frame was published");
let spinnerId = latest
    .Object(cube)
    .and_then(|object| object.ComponentId::<Spinner>())
    .expect("spinner exists");
scene.AlterComponentField(spinnerId, Spinner::SetAngle, 90.0)?;
```

The setter is applied to the writable beginning-of-frame value before that
component's next `Update`. Published scene data remains explicitly read-only.

Engine extensions can use the same game-thread queue. A command can queue its
successor through its context, or library code called from deeper in the stack
can use `QueueGameThreadCommand` to target the currently executing worker:

```rust,ignore
struct UpdatePhysics;

impl GameThreadCommand for UpdatePhysics {
    fn Execute(
        self: Box<Self>,
        context: &mut GameThreadContext,
    ) -> GameThreadCommandResult {
        // Update the range owned by context.ThreadIndex().
        context.QueueCommand(*self)
    }
}

application.QueueGameThreadCommand(0, UpdatePhysics)?;
```

Commands added while a worker is executing do not run until the following
frame, which lets recurring commands safely enqueue themselves exactly once.

Implement `BaseRenderer` and register it with
`GraphicsManager::Instance().AddRenderer(renderer)`. `Initialize`, `Render`, and
`Shutdown` for that renderer are all executed on the render thread. See
`examples/basic.rs` for a complete skeleton.

User component types register automatically on first insertion. They can also be
declared up front, and the game-worker count can be selected explicitly:

```rust,ignore
register_component!(scene.Arena(), Spinner);
application.SetGameThreadCount(4)?;
```

The application loop performs the frame transition as follows:

```rust,ignore
let scene_read_only = application.ProcessCurrentScene(delta_seconds)?;
graphics.SubmitScene(scene_read_only)?;
```

## Build and test

```powershell
cargo build
cargo test
```

The crate deliberately keeps its original PascalCase engine API for compatibility
while providing a `prelude` for downstream projects.
