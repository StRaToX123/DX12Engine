use crate::core::managers::threading::ThreadCommand;
use std::ops::ControlFlow;

pub(crate) struct ThreadCommandMemoryPoolManagerCollectGarbage
{

}

impl ThreadCommand for ThreadCommandMemoryPoolManagerCollectGarbage
{
    fn Name(&self) -> &str 
    {
        "MemoryPoolManagerCollectGarbageCommand"
    }

    fn Run(self: Box<Self>) -> ControlFlow<()> 
    {
        // Implement the logic for collecting garbage in the memory pool manager here.
        todo!()
    }
}

pub(crate) struct ThreadCommandMemoryPoolManagerConsolidateResidualMultithreadSplits : ThreadCommandSplittableWorkload
{

}