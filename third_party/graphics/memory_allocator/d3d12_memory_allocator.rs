use std::{
    ffi::c_void,
    ptr::{NonNull, null_mut},
    sync::Arc,
};

use windows::{
    Win32::Graphics::{
        Direct3D12::{
            D3D12_CLEAR_VALUE, D3D12_HEAP_TYPE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES,
            ID3D12Device, ID3D12Resource,
        },
        Dxgi::IDXGIAdapter1,
    },
    core::{HRESULT, Interface, Result},
};

unsafe extern "C" {
    fn dx12engine_d3d12ma_create_allocator(
        adapter: *mut c_void,
        device: *mut c_void,
        allocator_out: *mut *mut c_void,
    ) -> i32;
    fn dx12engine_d3d12ma_release_allocator(allocator: *mut c_void);
    fn dx12engine_d3d12ma_create_resource(
        allocator: *mut c_void,
        heap_type: D3D12_HEAP_TYPE,
        resource_desc: *const D3D12_RESOURCE_DESC,
        initial_state: D3D12_RESOURCE_STATES,
        clear_value: *const D3D12_CLEAR_VALUE,
        allocation_out: *mut *mut c_void,
        resource_out: *mut *mut c_void,
    ) -> i32;
    fn dx12engine_d3d12ma_release_allocation(allocation: *mut c_void);
    fn dx12engine_d3d12ma_allocation_size(allocation: *mut c_void) -> u64;
}

/// Thread-safe owner of AMD's D3D12 Memory Allocator.
pub struct D3D12Allocator {
    Raw: NonNull<c_void>,
}

unsafe impl Send for D3D12Allocator {}
unsafe impl Sync for D3D12Allocator {}

impl D3D12Allocator {
    pub(crate) fn New(adapter: &IDXGIAdapter1, device: &ID3D12Device) -> Result<Arc<Self>> {
        let mut raw = null_mut();
        let status = unsafe {
            dx12engine_d3d12ma_create_allocator(adapter.as_raw(), device.as_raw(), &mut raw)
        };
        HRESULT(status).ok()?;
        Ok(Arc::new(Self {
            Raw: NonNull::new(raw).expect("D3D12MA succeeded without returning an allocator"),
        }))
    }

    pub fn CreateResource(
        self: &Arc<Self>,
        heap_type: D3D12_HEAP_TYPE,
        desc: &D3D12_RESOURCE_DESC,
        initial_state: D3D12_RESOURCE_STATES,
        clear_value: Option<&D3D12_CLEAR_VALUE>,
    ) -> Result<(D3D12Allocation, ID3D12Resource)> {
        let mut allocation = null_mut();
        let mut resource = null_mut();
        let status = unsafe {
            dx12engine_d3d12ma_create_resource(
                self.Raw.as_ptr(),
                heap_type,
                desc,
                initial_state,
                clear_value.map_or(null_mut(), |value| value as *const _ as *mut _),
                &mut allocation,
                &mut resource,
            )
        };
        HRESULT(status).ok()?;

        let allocation = D3D12Allocation {
            Raw: NonNull::new(allocation)
                .expect("D3D12MA succeeded without returning an allocation"),
            Allocator: Arc::clone(self),
        };
        let resource = unsafe { ID3D12Resource::from_raw(resource) };
        Ok((allocation, resource))
    }
}

impl Drop for D3D12Allocator {
    fn drop(&mut self) {
        unsafe { dx12engine_d3d12ma_release_allocator(self.Raw.as_ptr()) };
    }
}

/// Owns one D3D12MA allocation. Dropping it returns the allocation to D3D12MA.
pub struct D3D12Allocation {
    Raw: NonNull<c_void>,
    // Keeps the allocator alive if resources outlive the context.
    Allocator: Arc<D3D12Allocator>,
}

unsafe impl Send for D3D12Allocation {}
unsafe impl Sync for D3D12Allocation {}

impl D3D12Allocation {
    pub fn Size(&self) -> u64 {
        unsafe { dx12engine_d3d12ma_allocation_size(self.Raw.as_ptr()) }
    }

    pub fn Allocator(&self) -> &Arc<D3D12Allocator> {
        &self.Allocator
    }
}

impl Drop for D3D12Allocation {
    fn drop(&mut self) {
        unsafe { dx12engine_d3d12ma_release_allocation(self.Raw.as_ptr()) };
    }
}
