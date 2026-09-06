/// A value stored in a [`ComponentArena`](super::ComponentArena).
///
/// `self` is the newly allocated entry for the current frame; a component mutates only itself
/// during its update. Reads of other components resolve to their previous-frame values through a
/// `ComponentRef`, and writes to other components are deferred as scheduled commands.
pub trait Component: Clone + Send + Sync + 'static {
    fn Update(&mut self, _delta_seconds: f32) {}

    fn Name(&self) -> &'static str;
}
