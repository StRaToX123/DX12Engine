mod buffer;
mod descriptor_heap;
mod dx12_context;
mod texture;

pub(crate) use crate::third_party::graphics::memory_allocator::{D3D12Allocation, D3D12Allocator};
pub use buffer::{BufferDesc, BufferMemory, GpuBuffer};
pub use descriptor_heap::{DescriptorHandle, DescriptorHeap};
pub use dx12_context::{Dx12Config, Dx12Context, QueueType};
pub use texture::{GpuTexture, TextureDesc};

pub type Dx12Result<T = ()> = windows::core::Result<T>;
