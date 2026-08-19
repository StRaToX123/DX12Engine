use crate::{
    core::graphics::directx12::{Dx12Context, Dx12Result},
    scene::SceneReadOnly,
};

/// Implemented by render systems that live entirely on the render thread.
///
/// A renderer may own any DX12 resources it needs. `Initialize`, `Render`, and
/// `Shutdown` are always invoked on the same dedicated thread.
pub trait BaseRenderer: Send + 'static {
    fn Name(&self) -> &str;

    fn Initialize(&mut self, _context: &mut Dx12Context) -> Dx12Result {
        Ok(())
    }

    fn Render(&mut self, scene: &SceneReadOnly, context: &mut Dx12Context) -> Dx12Result;

    fn Shutdown(&mut self, _context: &mut Dx12Context) {}
}
