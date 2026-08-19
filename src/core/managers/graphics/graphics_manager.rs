use std::{
    error::Error,
    fmt,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
};

use crate::{core::graphics::directx12::Dx12Context, scene::SceneReadOnly};
use windows::Win32::Foundation::HWND;

use super::{base_renderer::BaseRenderer, render_thread::RenderThread};

pub type RendererId = u64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GraphicsManagerError {
    RenderThreadStopped,
    InitializationFailed(String),
}

impl fmt::Display for GraphicsManagerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RenderThreadStopped => write!(formatter, "the render thread has stopped"),
            Self::InitializationFailed(message) => formatter.write_str(message),
        }
    }
}

impl Error for GraphicsManagerError {}

#[derive(Clone, Copy, Debug, Default)]
pub struct GraphicsManagerStats {
    pub submittedFrames: u64,
    pub renderedFrames: u64,
    pub rendererCount: u64,
}

pub(super) enum RenderCommand {
    AddRenderer(RendererId, Box<dyn BaseRenderer>),
    RemoveRenderer(RendererId),
    Scene(SceneReadOnly),
    Flush(mpsc::Sender<()>),
}

pub(super) struct GraphicsManagerInner {
    pub(super) commandsSender: SyncSender<RenderCommand>,
    pub(super) nextRendererId: AtomicU64,
    pub(super) submittedFrames: AtomicU64,
    pub(super) renderedFrames: AtomicU64,
    pub(super) rendererCount: AtomicU64,
    pub(super) lastError: Mutex<Option<String>>,
}

/// Cloneable handle to the process-wide graphics queue and render thread.
#[derive(Clone, Copy)]
pub struct GraphicsManager {
    inner: &'static GraphicsManagerInner,
}

impl Default for GraphicsManager {
    fn default() -> Self {
        Self::New()
    }
}

impl GraphicsManager {
    pub fn Instance() -> &'static Self {
        static MANAGER: OnceLock<GraphicsManager> = OnceLock::new();
        MANAGER.get_or_init(|| {
            let (sender, receiver) = mpsc::sync_channel(2);
            let inner: &'static GraphicsManagerInner = Box::leak(Box::new(GraphicsManagerInner {
                commandsSender: sender,
                nextRendererId: AtomicU64::new(1),
                submittedFrames: AtomicU64::new(0),
                renderedFrames: AtomicU64::new(0),
                rendererCount: AtomicU64::new(0),
                lastError: Mutex::new(None),
            }));
            RenderThread::Spawn(receiver, inner)
                .expect("failed to spawn the DX12Engine render thread");
            GraphicsManager { inner }
        })
    }

    pub fn New() -> Self {
        *Self::Instance()
    }

    pub fn Initialize(&self, hwnd: HWND) -> Result<(), GraphicsManagerError> {
        let mut context = Dx12Context::Instance().lock().map_err(|_| {
            GraphicsManagerError::InitializationFailed(
                "the DirectX 12 context mutex is poisoned".to_string(),
            )
        })?;
        context.Initialize(hwnd).map_err(|error| {
            GraphicsManagerError::InitializationFailed(format!(
                "failed to initialize DirectX 12: {error}"
            ))
        })
    }

    pub fn AddRenderer<R: BaseRenderer>(
        &self,
        renderer: R,
    ) -> Result<RendererId, GraphicsManagerError> {
        let id = self.inner.nextRendererId.fetch_add(1, Ordering::Relaxed);
        self.Send(RenderCommand::AddRenderer(id, Box::new(renderer)))?;
        Ok(id)
    }

    pub fn CommandAddRenderer<R: BaseRenderer>(
        &self,
        renderer: R,
    ) -> Result<RendererId, GraphicsManagerError> {
        self.AddRenderer(renderer)
    }

    pub fn RemoveRenderer(&self, id: RendererId) -> Result<(), GraphicsManagerError> {
        self.Send(RenderCommand::RemoveRenderer(id))
    }

    pub fn CommandRemoveRenderer(&self, id: RendererId) -> Result<(), GraphicsManagerError> {
        self.RemoveRenderer(id)
    }

    /// Queues a scene read lease. The bounded queue may let the game workers run
    /// ahead, but arena entries remain pinned until the render command is dropped.
    pub fn SubmitScene(&self, scene: SceneReadOnly) -> Result<(), GraphicsManagerError> {
        self.Send(RenderCommand::Scene(scene))?;
        self.inner.submittedFrames.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    pub fn CommandSubmitScene(&self, scene: SceneReadOnly) -> Result<(), GraphicsManagerError> {
        self.SubmitScene(scene)
    }

    pub fn Flush(&self) -> Result<(), GraphicsManagerError> {
        let (sender, receiver) = mpsc::channel();
        self.Send(RenderCommand::Flush(sender))?;
        receiver
            .recv()
            .map_err(|_| GraphicsManagerError::RenderThreadStopped)
    }

    pub fn CommandFlush(&self) -> Result<(), GraphicsManagerError> {
        self.Flush()
    }

    pub fn Stats(&self) -> GraphicsManagerStats {
        GraphicsManagerStats {
            submittedFrames: self.inner.submittedFrames.load(Ordering::Acquire),
            renderedFrames: self.inner.renderedFrames.load(Ordering::Acquire),
            rendererCount: self.inner.rendererCount.load(Ordering::Acquire),
        }
    }

    pub fn TakeLastError(&self) -> Option<String> {
        self.inner
            .lastError
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    fn Send(&self, command: RenderCommand) -> Result<(), GraphicsManagerError> {
        self.inner
            .commandsSender
            .send(command)
            .map_err(|_| GraphicsManagerError::RenderThreadStopped)
    }
}
