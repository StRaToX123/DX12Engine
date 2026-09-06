use std::sync::mpsc::Receiver;


pub trait WorkerThread
{
    /// Takes ownership of the receiving half of the sync channel the thread manager sends
    /// commands through.
    fn New(commandReceiver: Receiver<Box<dyn ThreadCommand>>) -> Self
    where
        Self: Sized; // Makes new only callable on the type itself, not on trait objects

    /// The receiving half of the sync channel commands arrive on. The channel itself is the
    /// queue — commands sent while this thread is busy simply wait here until the next `recv`.
    fn CommandReceiver(&self) -> &Receiver<Box<dyn ThreadCommand>>;

    fn Run(&self)
    {
        while let Ok(command) = self.CommandReceiver().recv()
        {
            command.Run();
        }
    }
}
