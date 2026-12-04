use std::sync::mpsc::Receiver;
use crate::core::ThreadCommand;

pub struct WorkerThread
{
    name: String,
    threadIndex: usize,
    commandReceiver: Receiver<Box<dyn ThreadCommand>>,
}

impl WorkerThread
{
    /// Takes ownership of the receiving half of the sync channel the thread manager sends
    /// commands through.
    pub fn New(name: String, threadIndex: usize, commandReceiver: Receiver<Box<dyn ThreadCommand>>) -> Self
    {
        WorkerThread {
            name: name,
            threadIndex: threadIndex,
            commandReceiver: commandReceiver,
        }
    }

    /// The receiving half of the sync channel commands arrive on. The channel itself is the
    /// queue — commands sent while this thread is busy simply wait here until the next `recv`.
    pub fn CommandReceiver(&self) -> &Receiver<Box<dyn ThreadCommand>> {
        &self.commandReceiver
    }

    pub fn ThreadIndex(&self) -> usize {
        self.threadIndex
    }

    pub fn Run(&self)
    {
        while let Ok(command) = self.CommandReceiver().recv()
        {
            if command.Run().is_break()
            {
                break;
            }
        }
    }
}
