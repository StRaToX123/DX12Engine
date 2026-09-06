/// A single unit of work queued onto a [`GenericThread`](super::thread::GenericThread), consumed
/// and run exactly once.
pub trait ThreadCommand: Send
{
    fn Run(self: Box<Self>);
}
