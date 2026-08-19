/// A value stored in a [`ComponentArena`](super::ComponentArena).
///
/// Updates are versioned. `self` is the newly allocated entry for the frame and
/// `previous_frame` is its beginning-of-frame value. Normally that value comes
/// from the preceding published scene. If an `AlterComponentField` command ran,
/// it includes that command's alteration. The arena initializes `self` by
/// cloning the preceding entry before calling this method.
pub trait Component: Clone + Send + Sync + 'static {
    fn Update(&mut self, _previous_frame: &Self, _delta_seconds: f32) {}

    fn Name(&self) -> &'static str;
}
