use std::{
    sync::{atomic::Ordering, mpsc::Receiver},
    thread,
};

use crate::{
    core::{graphics::directx12::Dx12Context, managers::SceneManager},
    scene::SceneReadOnly,
};

use super::{
    base_renderer::BaseRenderer,
    graphics_manager::{GraphicsManagerInner, RenderCommand, RendererId},
};

/// Owns the graphics command-consumption loop and every renderer instance.
pub(super) struct RenderThread;

impl RenderThread {
    pub(super) fn Spawn(
        commandReceiver: Receiver<RenderCommand>,
        inner: &'static GraphicsManagerInner,
    ) -> std::io::Result<()> {
        thread::Builder::new()
            .name("DX12Engine Render Thread".into())
            .spawn(move || Self::Run(commandReceiver, inner))
            .map(|_| ())
    }

    fn Run(commandReceiver: Receiver<RenderCommand>, inner: &'static GraphicsManagerInner) {
        let mut renderers: Vec<(RendererId, Box<dyn BaseRenderer>)> = Vec::new();

        while let Ok(command) = commandReceiver.recv() {
            match command {
                RenderCommand::AddRenderer(id, mut renderer) => {
                    let mut context = Dx12Context::Instance()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    match renderer.Initialize(&mut context) {
                        Ok(()) => {
                            renderers.push((id, renderer));
                            inner
                                .rendererCount
                                .store(renderers.len() as u64, Ordering::Release);
                        }
                        Err(error) => Self::RecordError(
                            inner,
                            format!(
                                "renderer '{}' failed to initialize: {error}",
                                renderer.Name()
                            ),
                        ),
                    }
                }
                RenderCommand::RemoveRenderer(id) => {
                    if let Some(index) = renderers
                        .iter()
                        .position(|(rendererId, _)| *rendererId == id)
                    {
                        let (_, mut renderer) = renderers.remove(index);
                        let mut context = Dx12Context::Instance()
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        renderer.Shutdown(&mut context);
                        inner
                            .rendererCount
                            .store(renderers.len() as u64, Ordering::Release);
                    }
                }
                RenderCommand::Scene(scene) => {
                    Self::RenderScene(&mut renderers, &scene, inner);
                    inner.renderedFrames.fetch_add(1, Ordering::Release);
                    if let Err(error) = SceneManager::Instance()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .CompleteRenderedScene(scene.FrameIndex())
                    {
                        Self::RecordError(inner, error.to_string());
                    }
                }
                RenderCommand::Flush(done) => {
                    let _ = done.send(());
                }
            }
        }
    }

    fn RenderScene(
        renderers: &mut [(RendererId, Box<dyn BaseRenderer>)],
        scene: &SceneReadOnly,
        inner: &GraphicsManagerInner,
    ) {
        let mut context = Dx12Context::Instance()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !context.IsInitialized() {
            Self::RecordError(
                inner,
                "a scene was submitted before DX12 initialization".into(),
            );
            return;
        }

        if let Err(error) = context.BeginFrame([0.025, 0.03, 0.04, 1.0]) {
            Self::RecordError(inner, format!("could not begin DX12 frame: {error}"));
            return;
        }

        for (_, renderer) in renderers {
            if let Err(error) = renderer.Render(scene, &mut context) {
                Self::RecordError(
                    inner,
                    format!("renderer '{}' failed: {error}", renderer.Name()),
                );
            }
        }

        if let Err(error) = context.EndFrame() {
            Self::RecordError(
                inner,
                format!("could not submit/present DX12 frame: {error}"),
            );
        }
    }

    fn RecordError(inner: &GraphicsManagerInner, message: String) {
        inner
            .lastError
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .replace(message);
    }
}
