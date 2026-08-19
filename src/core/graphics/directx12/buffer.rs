use std::{ffi::c_void, mem::size_of, ptr};

use windows::{
    Win32::Graphics::{
        Direct3D12::{
            D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
            D3D12_HEAP_TYPE_UPLOAD, D3D12_INDEX_BUFFER_VIEW, D3D12_RANGE, D3D12_RESOURCE_DESC,
            D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ,
            D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER, D3D12_RESOURCE_STATES,
            D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_VERTEX_BUFFER_VIEW, ID3D12Resource,
        },
        Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC},
    },
    core::Result,
};

use super::{D3D12Allocation, Dx12Context};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BufferMemory {
    GpuOnly,
    Upload,
    Readback,
}

#[derive(Clone, Copy, Debug)]
pub struct BufferDesc {
    pub Size: u64,
    pub Stride: u32,
    pub Memory: BufferMemory,
    pub InitialState: Option<D3D12_RESOURCE_STATES>,
}

impl BufferDesc {
    pub fn Vertex<T>(element_count: usize, memory: BufferMemory) -> Self {
        Self {
            Size: (element_count * size_of::<T>()) as u64,
            Stride: size_of::<T>() as u32,
            Memory: memory,
            InitialState: None,
        }
    }
}

pub struct GpuBuffer {
    Resource: ID3D12Resource,
    Allocation: D3D12Allocation,
    Size: u64,
    Stride: u32,
    Memory: BufferMemory,
}

impl GpuBuffer {
    pub fn Create(context: &Dx12Context, desc: BufferDesc) -> Result<Self> {
        let heap_type: D3D12_HEAP_TYPE = match desc.Memory {
            BufferMemory::GpuOnly => D3D12_HEAP_TYPE_DEFAULT,
            BufferMemory::Upload => D3D12_HEAP_TYPE_UPLOAD,
            BufferMemory::Readback => D3D12_HEAP_TYPE_READBACK,
        };
        let initial_state = desc.InitialState.unwrap_or(match desc.Memory {
            BufferMemory::GpuOnly => D3D12_RESOURCE_STATE_COMMON,
            BufferMemory::Upload => D3D12_RESOURCE_STATE_GENERIC_READ,
            BufferMemory::Readback => D3D12_RESOURCE_STATE_COPY_DEST,
        });
        let resource_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: desc.Size.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..Default::default()
        };
        let (allocation, resource) =
            context
                .Allocator()?
                .CreateResource(heap_type, &resource_desc, initial_state, None)?;
        Ok(Self {
            Resource: resource,
            Allocation: allocation,
            Size: desc.Size,
            Stride: desc.Stride,
            Memory: desc.Memory,
        })
    }

    pub fn Resource(&self) -> &ID3D12Resource {
        &self.Resource
    }

    pub fn Size(&self) -> u64 {
        self.Size
    }

    pub fn AllocationSize(&self) -> u64 {
        self.Allocation.Size()
    }

    pub fn Write<T: Copy>(&self, values: &[T], byte_offset: usize) -> Result<()> {
        assert!(
            self.Memory != BufferMemory::GpuOnly,
            "GpuBuffer::Write requires an upload or readback allocation"
        );
        let byte_count = std::mem::size_of_val(values);
        assert!(
            byte_offset + byte_count <= self.Size as usize,
            "buffer write is out of bounds"
        );

        let mut mapped: *mut c_void = ptr::null_mut();
        unsafe {
            self.Resource.Map(0, None, Some(&mut mapped))?;
            ptr::copy_nonoverlapping(
                values.as_ptr().cast::<u8>(),
                mapped.cast::<u8>().add(byte_offset),
                byte_count,
            );
            let written = D3D12_RANGE {
                Begin: byte_offset,
                End: byte_offset + byte_count,
            };
            self.Resource.Unmap(0, Some(&written));
        }
        Ok(())
    }

    pub fn VertexView(&self) -> D3D12_VERTEX_BUFFER_VIEW {
        D3D12_VERTEX_BUFFER_VIEW {
            BufferLocation: unsafe { self.Resource.GetGPUVirtualAddress() },
            SizeInBytes: self.Size as u32,
            StrideInBytes: self.Stride,
        }
    }

    pub fn IndexView(&self, format: DXGI_FORMAT) -> D3D12_INDEX_BUFFER_VIEW {
        D3D12_INDEX_BUFFER_VIEW {
            BufferLocation: unsafe { self.Resource.GetGPUVirtualAddress() },
            SizeInBytes: self.Size as u32,
            Format: format,
        }
    }

    pub fn ConstantBufferState() -> D3D12_RESOURCE_STATES {
        D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER
    }
}
