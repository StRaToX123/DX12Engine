use windows::{
    Win32::Graphics::{
        Direct3D12::{
            D3D12_CLEAR_VALUE, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
            D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATES, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Resource,
        },
        Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC},
    },
    core::Result,
};

use super::{D3D12Allocation, Dx12Context};

#[derive(Clone, Copy)]
pub struct TextureDesc {
    pub Width: u32,
    pub Height: u32,
    pub ArraySize: u16,
    pub MipLevels: u16,
    pub Format: DXGI_FORMAT,
    pub Flags: D3D12_RESOURCE_FLAGS,
    pub InitialState: D3D12_RESOURCE_STATES,
    pub ClearValue: Option<D3D12_CLEAR_VALUE>,
}

impl TextureDesc {
    pub fn Texture2D(width: u32, height: u32, format: DXGI_FORMAT) -> Self {
        Self {
            Width: width,
            Height: height,
            ArraySize: 1,
            MipLevels: 1,
            Format: format,
            Flags: Default::default(),
            InitialState: D3D12_RESOURCE_STATE_COMMON,
            ClearValue: None,
        }
    }
}

pub struct GpuTexture {
    Resource: ID3D12Resource,
    Allocation: D3D12Allocation,
    Desc: TextureDesc,
}

impl GpuTexture {
    pub fn Create(context: &Dx12Context, desc: TextureDesc) -> Result<Self> {
        let resource_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: desc.Width as u64,
            Height: desc.Height,
            DepthOrArraySize: desc.ArraySize,
            MipLevels: desc.MipLevels,
            Format: desc.Format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: desc.Flags,
            ..Default::default()
        };
        let (allocation, resource) = context.Allocator()?.CreateResource(
            D3D12_HEAP_TYPE_DEFAULT,
            &resource_desc,
            desc.InitialState,
            desc.ClearValue.as_ref(),
        )?;
        Ok(Self {
            Resource: resource,
            Allocation: allocation,
            Desc: desc,
        })
    }

    pub fn Resource(&self) -> &ID3D12Resource {
        &self.Resource
    }

    pub fn Desc(&self) -> TextureDesc {
        self.Desc
    }

    pub fn AllocationSize(&self) -> u64 {
        self.Allocation.Size()
    }
}
