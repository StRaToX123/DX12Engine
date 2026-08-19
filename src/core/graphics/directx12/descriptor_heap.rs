use std::sync::atomic::{AtomicU32, Ordering};

use windows::{
    Win32::Graphics::Direct3D12::{
        D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAGS,
        D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_GPU_DESCRIPTOR_HANDLE, ID3D12DescriptorHeap,
        ID3D12Device,
    },
    core::{Error, HRESULT, Result},
};

const E_OUTOFMEMORY: HRESULT = HRESULT(0x8007000Eu32 as i32);

#[derive(Clone, Copy, Debug)]
pub struct DescriptorHandle {
    pub Index: u32,
    pub Cpu: D3D12_CPU_DESCRIPTOR_HANDLE,
    pub Gpu: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
}

pub struct DescriptorHeap {
    Heap: ID3D12DescriptorHeap,
    Type: D3D12_DESCRIPTOR_HEAP_TYPE,
    Capacity: u32,
    Increment: u32,
    Next: AtomicU32,
}

impl DescriptorHeap {
    pub fn Create(
        device: &ID3D12Device,
        heap_type: D3D12_DESCRIPTOR_HEAP_TYPE,
        capacity: u32,
        flags: D3D12_DESCRIPTOR_HEAP_FLAGS,
    ) -> Result<Self> {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: heap_type,
            NumDescriptors: capacity,
            Flags: flags,
            ..Default::default()
        };
        let heap = unsafe { device.CreateDescriptorHeap(&desc)? };
        let increment = unsafe { device.GetDescriptorHandleIncrementSize(heap_type) };
        Ok(Self {
            Heap: heap,
            Type: heap_type,
            Capacity: capacity,
            Increment: increment,
            Next: AtomicU32::new(0),
        })
    }

    pub fn Allocate(&self) -> Result<DescriptorHandle> {
        let index = self.Next.fetch_add(1, Ordering::Relaxed);
        if index >= self.Capacity {
            self.Next.fetch_sub(1, Ordering::Relaxed);
            return Err(Error::new(
                E_OUTOFMEMORY,
                "the DX12 descriptor heap is full",
            ));
        }

        let mut cpu = unsafe { self.Heap.GetCPUDescriptorHandleForHeapStart() };
        cpu.ptr += (index * self.Increment) as usize;
        let gpu_start = unsafe { self.Heap.GetGPUDescriptorHandleForHeapStart() };
        let gpu = (gpu_start.ptr != 0).then_some(D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: gpu_start.ptr + (index * self.Increment) as u64,
        });
        Ok(DescriptorHandle {
            Index: index,
            Cpu: cpu,
            Gpu: gpu,
        })
    }

    pub fn Reset(&self) {
        self.Next.store(0, Ordering::Release);
    }

    pub fn Heap(&self) -> &ID3D12DescriptorHeap {
        &self.Heap
    }

    pub fn Type(&self) -> D3D12_DESCRIPTOR_HEAP_TYPE {
        self.Type
    }

    pub fn Capacity(&self) -> u32 {
        self.Capacity
    }
}
