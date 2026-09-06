
use super::{WorkerThread, ThreadCommand};

struct GameThread
{
    commandReceiver: std::sync::mpsc::Receiver<Box<dyn ThreadCommand>>,
}

impl WorkerThread for GameThread
{
    fn New(commandReceiver: std::sync::mpsc::Receiver<Box<dyn ThreadCommand>>) -> Self
    where
        Self: Sized 
    {
        Self {
            commandReceiver
        }
    }

    fn CommandReceiver(&self) -> &std::sync::mpsc::Receiver<Box<dyn ThreadCommand>> 
    {
        &self.commandReceiver
    }
    
    fn Run(&self) 
    {
        while let Ok(command) = self.CommandReceiver().recv()
        {
            command.Run();
        }
    }
}

impl GameThread
{

}