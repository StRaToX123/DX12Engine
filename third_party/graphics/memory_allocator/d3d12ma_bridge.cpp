#include <cstdint>
#include <d3d12.h>
#include <dxgi1_6.h>
#include "D3D12MemAlloc.h"

extern "C" {

std::int32_t dx12engine_d3d12ma_create_allocator(
    IDXGIAdapter* adapter,
    ID3D12Device* device,
    void** allocator_out)
{
    if (!adapter || !device || !allocator_out) {
        return E_INVALIDARG;
    }

    D3D12MA::ALLOCATOR_DESC desc = {};
    desc.pAdapter = adapter;
    desc.pDevice = device;
    D3D12MA::Allocator* allocator = nullptr;
    const HRESULT hr = D3D12MA::CreateAllocator(&desc, &allocator);
    *allocator_out = allocator;
    return hr;
}

void dx12engine_d3d12ma_release_allocator(void* allocator)
{
    if (allocator) {
        static_cast<D3D12MA::Allocator*>(allocator)->Release();
    }
}

std::int32_t dx12engine_d3d12ma_create_resource(
    void* allocator,
    D3D12_HEAP_TYPE heap_type,
    const D3D12_RESOURCE_DESC* resource_desc,
    D3D12_RESOURCE_STATES initial_state,
    const D3D12_CLEAR_VALUE* clear_value,
    void** allocation_out,
    void** resource_out)
{
    if (!allocator || !resource_desc || !allocation_out || !resource_out) {
        return E_INVALIDARG;
    }

    D3D12MA::ALLOCATION_DESC allocation_desc = {};
    allocation_desc.HeapType = heap_type;

    D3D12MA::Allocation* allocation = nullptr;
    ID3D12Resource* resource = nullptr;
    const HRESULT hr = static_cast<D3D12MA::Allocator*>(allocator)->CreateResource(
        &allocation_desc,
        resource_desc,
        initial_state,
        clear_value,
        &allocation,
        IID_PPV_ARGS(&resource));

    *allocation_out = allocation;
    *resource_out = resource;
    return hr;
}

void dx12engine_d3d12ma_release_allocation(void* allocation)
{
    if (allocation) {
        static_cast<D3D12MA::Allocation*>(allocation)->Release();
    }
}

std::uint64_t dx12engine_d3d12ma_allocation_size(void* allocation)
{
    return allocation
        ? static_cast<D3D12MA::Allocation*>(allocation)->GetSize()
        : 0;
}

} // extern "C"
