use std::{
    mem::ManuallyDrop,
    sync::{Arc, Mutex, OnceLock},
};

use windows::{
    Win32::{
        Foundation::{BOOL, CloseHandle, HANDLE, HWND, WAIT_FAILED},
        Graphics::{
            Direct3D::{D3D_FEATURE_LEVEL_11_0, D3D_PRIMITIVE_TOPOLOGY},
            Direct3D12::{
                D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_COPY,
                D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
                D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC,
                D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                D3D12_FENCE_FLAG_NONE, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
                D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_FLAG_NONE,
                D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATES,
                D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_VERTEX_BUFFER_VIEW, D3D12CreateDevice,
                D3D12GetDebugInterface, ID3D12CommandAllocator, ID3D12CommandList,
                ID3D12CommandQueue, ID3D12Debug, ID3D12DescriptorHeap, ID3D12Device, ID3D12Fence,
                ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
                ID3D12RootSignature,
            },
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_UNSPECIFIED, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_DEBUG,
                DXGI_CREATE_FACTORY_FLAGS, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
                DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter1, IDXGIFactory4, IDXGISwapChain3,
            },
        },
        System::Threading::{CreateEventW, INFINITE, WaitForSingleObject},
    },
    core::{Error, HRESULT, Interface, Result},
};

use super::{D3D12Allocator, DescriptorHeap, GpuBuffer};

const E_FAIL: HRESULT = HRESULT(0x80004005u32 as i32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueType {
    Graphics,
    Compute,
    Copy,
}

#[derive(Clone, Debug)]
pub struct Dx12Config {
    pub Width: u32,
    pub Height: u32,
    pub BufferCount: u32,
    pub VSync: bool,
    pub EnableDebugLayer: bool,
}

impl Default for Dx12Config {
    fn default() -> Self {
        Self {
            Width: 1280,
            Height: 720,
            BufferCount: 2,
            VSync: true,
            EnableDebugLayer: cfg!(debug_assertions),
        }
    }
}

/// Process-wide DirectX 12 owner.
///
/// Access it through `Dx12Context::Instance()`. The mutex serializes context
/// lifecycle operations while the render thread owns command recording.
pub struct Dx12Context {
    Initialized: bool,
    Config: Dx12Config,
    Factory: Option<IDXGIFactory4>,
    Adapter: Option<IDXGIAdapter1>,
    Device: Option<ID3D12Device>,
    GraphicsQueue: Option<ID3D12CommandQueue>,
    ComputeQueue: Option<ID3D12CommandQueue>,
    CopyQueue: Option<ID3D12CommandQueue>,
    SwapChain: Option<IDXGISwapChain3>,
    RtvHeap: Option<ID3D12DescriptorHeap>,
    BackBuffers: Vec<ID3D12Resource>,
    CommandAllocators: Vec<ID3D12CommandAllocator>,
    CommandList: Option<ID3D12GraphicsCommandList>,
    GraphicsFence: Option<ID3D12Fence>,
    ComputeFence: Option<ID3D12Fence>,
    CopyFence: Option<ID3D12Fence>,
    FenceEvent: Option<HANDLE>,
    FrameFenceValues: Vec<u64>,
    NextFenceValues: [u64; 3],
    FrameIndex: u32,
    RtvDescriptorSize: u32,
    Allocator: Option<Arc<D3D12Allocator>>,
    FrameOpen: bool,
}

unsafe impl Send for Dx12Context {}
unsafe impl Sync for Dx12Context {}

impl Default for Dx12Context {
    fn default() -> Self {
        Self::New()
    }
}

impl Dx12Context {
    pub fn New() -> Self {
        Self {
            Initialized: false,
            Config: Dx12Config::default(),
            Factory: None,
            Adapter: None,
            Device: None,
            GraphicsQueue: None,
            ComputeQueue: None,
            CopyQueue: None,
            SwapChain: None,
            RtvHeap: None,
            BackBuffers: Vec::new(),
            CommandAllocators: Vec::new(),
            CommandList: None,
            GraphicsFence: None,
            ComputeFence: None,
            CopyFence: None,
            FenceEvent: None,
            FrameFenceValues: Vec::new(),
            NextFenceValues: [1; 3],
            FrameIndex: 0,
            RtvDescriptorSize: 0,
            Allocator: None,
            FrameOpen: false,
        }
    }

    pub fn Instance() -> &'static Mutex<Dx12Context> {
        static CONTEXT: OnceLock<Mutex<Dx12Context>> = OnceLock::new();
        CONTEXT.get_or_init(|| Mutex::new(Dx12Context::New()))
    }

    pub fn Initialize(&mut self, hwnd: HWND) -> Result<()> {
        self.InitializeWithConfig(hwnd, Dx12Config::default())
    }

    /// Initializes DirectX 12 and creates its swap chain for `hwnd`.
    ///
    /// Window creation, message handling, visibility, and destruction are the
    /// application's responsibility.
    pub fn InitializeWithConfig(&mut self, hwnd: HWND, config: Dx12Config) -> Result<()> {
        if self.Initialized {
            return Ok(());
        }
        if config.BufferCount < 2 {
            return Err(Error::new(
                E_FAIL,
                "DX12 requires at least two swap-chain buffers",
            ));
        }

        let mut debug_layer_enabled = false;
        if config.EnableDebugLayer {
            unsafe {
                let mut debug = None;
                if D3D12GetDebugInterface::<ID3D12Debug>(&mut debug).is_ok()
                    && let Some(debug) = debug
                {
                    debug.EnableDebugLayer();
                    debug_layer_enabled = true;
                }
            }
        }

        let factory_flags = if debug_layer_enabled {
            DXGI_CREATE_FACTORY_DEBUG
        } else {
            DXGI_CREATE_FACTORY_FLAGS(0)
        };
        let factory = unsafe { CreateDXGIFactory2::<IDXGIFactory4>(factory_flags)? };
        let (adapter, device) = SelectAdapterAndCreateDevice(&factory)?;

        let graphics_queue = CreateQueue(&device, D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let compute_queue = CreateQueue(&device, D3D12_COMMAND_LIST_TYPE_COMPUTE)?;
        let copy_queue = CreateQueue(&device, D3D12_COMMAND_LIST_TYPE_COPY)?;

        let swap_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: config.Width,
            Height: config.Height,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            Stereo: BOOL(0),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: config.BufferCount,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_UNSPECIFIED,
            Flags: 0,
        };
        let swap_chain = unsafe {
            factory
                .CreateSwapChainForHwnd(&graphics_queue, hwnd, &swap_desc, None, None)?
                .cast::<IDXGISwapChain3>()?
        };
        unsafe {
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
        }

        let rtv_desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: config.BufferCount,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            ..Default::default()
        };
        let rtv_heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&rtv_desc)? };
        let rtv_descriptor_size =
            unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) };

        let mut back_buffers = Vec::with_capacity(config.BufferCount as usize);
        let rtv_start = unsafe { rtv_heap.GetCPUDescriptorHandleForHeapStart() };
        for frame in 0..config.BufferCount {
            let resource = unsafe { swap_chain.GetBuffer::<ID3D12Resource>(frame)? };
            let handle = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: rtv_start.ptr + (frame * rtv_descriptor_size) as usize,
            };
            unsafe { device.CreateRenderTargetView(&resource, None, handle) };
            back_buffers.push(resource);
        }

        let mut command_allocators = Vec::with_capacity(config.BufferCount as usize);
        for _ in 0..config.BufferCount {
            command_allocators
                .push(unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)? });
        }
        let command_list = unsafe {
            device.CreateCommandList::<_, _, ID3D12GraphicsCommandList>(
                0,
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                &command_allocators[0],
                None,
            )?
        };
        unsafe { command_list.Close()? };

        let graphics_fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
        let compute_fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
        let copy_fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
        let fence_event = unsafe { CreateEventW(None, false, false, None)? };
        let allocator = D3D12Allocator::New(&adapter, &device)?;

        self.Config = config;
        self.Factory = Some(factory);
        self.Adapter = Some(adapter);
        self.Device = Some(device);
        self.GraphicsQueue = Some(graphics_queue);
        self.ComputeQueue = Some(compute_queue);
        self.CopyQueue = Some(copy_queue);
        self.SwapChain = Some(swap_chain.clone());
        self.RtvHeap = Some(rtv_heap);
        self.BackBuffers = back_buffers;
        self.CommandAllocators = command_allocators;
        self.CommandList = Some(command_list);
        self.GraphicsFence = Some(graphics_fence);
        self.ComputeFence = Some(compute_fence);
        self.CopyFence = Some(copy_fence);
        self.FenceEvent = Some(fence_event);
        self.FrameFenceValues = vec![0; self.Config.BufferCount as usize];
        self.NextFenceValues = [1; 3];
        self.FrameIndex = unsafe { swap_chain.GetCurrentBackBufferIndex() };
        self.RtvDescriptorSize = rtv_descriptor_size;
        self.Allocator = Some(allocator);
        self.Initialized = true;
        Ok(())
    }

    pub fn IsInitialized(&self) -> bool {
        self.Initialized
    }

    pub fn Config(&self) -> &Dx12Config {
        &self.Config
    }

    pub fn Device(&self) -> Option<&ID3D12Device> {
        self.Device.as_ref()
    }

    pub fn Allocator(&self) -> Result<&Arc<D3D12Allocator>> {
        self.Allocator
            .as_ref()
            .ok_or_else(|| Error::new(E_FAIL, "DX12 context has not been initialized"))
    }

    pub fn Queue(&self, queue_type: QueueType) -> Option<&ID3D12CommandQueue> {
        match queue_type {
            QueueType::Graphics => self.GraphicsQueue.as_ref(),
            QueueType::Compute => self.ComputeQueue.as_ref(),
            QueueType::Copy => self.CopyQueue.as_ref(),
        }
    }

    pub fn GraphicsQueue(&self) -> Option<&ID3D12CommandQueue> {
        self.Queue(QueueType::Graphics)
    }

    pub fn ComputeQueue(&self) -> Option<&ID3D12CommandQueue> {
        self.Queue(QueueType::Compute)
    }

    pub fn CopyQueue(&self) -> Option<&ID3D12CommandQueue> {
        self.Queue(QueueType::Copy)
    }

    pub fn CommandList(&self) -> Option<&ID3D12GraphicsCommandList> {
        self.CommandList.as_ref()
    }

    pub fn BeginFrame(&mut self, clear_color: [f32; 4]) -> Result<()> {
        self.RequireInitialized()?;
        if self.FrameOpen {
            return Err(Error::new(E_FAIL, "a DX12 frame is already open"));
        }

        let frame_index = self.FrameIndex as usize;
        let pending = self.FrameFenceValues[frame_index];
        if pending != 0 {
            self.WaitForFenceValue(pending)?;
        }

        let allocator = &self.CommandAllocators[frame_index];
        let list = self.CommandList.as_ref().expect("initialized command list");
        unsafe {
            allocator.Reset()?;
            list.Reset(allocator, None)?;
        }

        let back_buffer = &self.BackBuffers[frame_index];
        Self::RecordTransition(
            list,
            back_buffer,
            D3D12_RESOURCE_STATE_PRESENT,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        );

        let rtv = self.CurrentRtv();
        unsafe {
            list.OMSetRenderTargets(1, Some(&rtv), true, None);
            list.ClearRenderTargetView(rtv, &clear_color, None);
        }
        self.FrameOpen = true;
        Ok(())
    }

    pub fn EndFrame(&mut self) -> Result<()> {
        self.RequireInitialized()?;
        if !self.FrameOpen {
            return Err(Error::new(
                E_FAIL,
                "DX12 EndFrame called without BeginFrame",
            ));
        }

        let frame_index = self.FrameIndex as usize;
        let list = self.CommandList.as_ref().expect("initialized command list");
        Self::RecordTransition(
            list,
            &self.BackBuffers[frame_index],
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_PRESENT,
        );
        unsafe { list.Close()? };

        let command_list: ID3D12CommandList = list.cast()?;
        let graphics_queue = self
            .GraphicsQueue
            .as_ref()
            .expect("initialized graphics queue");
        unsafe {
            graphics_queue.ExecuteCommandLists(&[Some(command_list)]);
        }
        self.PresentSwapChain()?;

        let graphics_index = QueueIndex(QueueType::Graphics);
        let fence_value = self.NextFenceValues[graphics_index];
        self.NextFenceValues[graphics_index] += 1;
        let fence = self
            .GraphicsFence
            .as_ref()
            .expect("initialized graphics fence");
        unsafe { graphics_queue.Signal(fence, fence_value)? };
        self.FrameFenceValues[frame_index] = fence_value;
        self.FrameIndex = unsafe {
            self.SwapChain
                .as_ref()
                .expect("initialized swap chain")
                .GetCurrentBackBufferIndex()
        };
        self.FrameOpen = false;
        Ok(())
    }

    /// Compatibility helper. Normally the render thread calls `EndFrame`.
    pub fn Present(&mut self) -> Result<()> {
        if self.FrameOpen {
            self.EndFrame()
        } else {
            self.PresentSwapChain()
        }
    }

    pub fn SignalFence(&mut self, queue_type: QueueType) -> Result<u64> {
        self.RequireInitialized()?;
        let index = QueueIndex(queue_type);
        let value = self.NextFenceValues[index];
        self.NextFenceValues[index] += 1;
        let queue = self.Queue(queue_type).expect("initialized queue");
        let fence = self.Fence(queue_type).expect("initialized queue fence");
        unsafe { queue.Signal(fence, value)? };
        Ok(value)
    }

    /// Waits for graphics work, including swap-chain frame submissions.
    pub fn WaitForFenceValue(&self, value: u64) -> Result<()> {
        self.WaitForQueueFence(QueueType::Graphics, value)
    }

    pub fn WaitForQueueFence(&self, queue_type: QueueType, value: u64) -> Result<()> {
        self.RequireInitialized()?;
        let fence = self.Fence(queue_type).expect("initialized queue fence");
        if unsafe { fence.GetCompletedValue() } >= value {
            return Ok(());
        }

        let event = self.FenceEvent.expect("initialized fence event");
        unsafe {
            fence.SetEventOnCompletion(value, event)?;
            if WaitForSingleObject(event, INFINITE) == WAIT_FAILED {
                return Err(Error::from_win32());
            }
        }
        Ok(())
    }

    pub fn QueueWait(
        &self,
        waiting_queue: QueueType,
        producing_queue: QueueType,
        fence_value: u64,
    ) -> Result<()> {
        self.RequireInitialized()?;
        unsafe {
            self.Queue(waiting_queue).expect("initialized queue").Wait(
                self.Fence(producing_queue)
                    .expect("initialized producer fence"),
                fence_value,
            )
        }
    }

    pub fn WaitIdle(&mut self) -> Result<()> {
        if !self.Initialized {
            return Ok(());
        }
        for queue_type in [QueueType::Graphics, QueueType::Compute, QueueType::Copy] {
            let value = self.SignalFence(queue_type)?;
            self.WaitForQueueFence(queue_type, value)?;
        }
        Ok(())
    }

    pub fn TransitionResource(
        &self,
        resource: &ID3D12Resource,
        before: D3D12_RESOURCE_STATES,
        after: D3D12_RESOURCE_STATES,
    ) -> Result<()> {
        let list = self
            .CommandList
            .as_ref()
            .ok_or_else(|| Error::new(E_FAIL, "DX12 context has not been initialized"))?;
        if !self.FrameOpen {
            return Err(Error::new(
                E_FAIL,
                "resource transitions require an open render frame",
            ));
        }
        Self::RecordTransition(list, resource, before, after);
        Ok(())
    }

    pub fn BindDescriptorHeaps(&self, heaps: &[&DescriptorHeap]) -> Result<()> {
        let list = self.ActiveCommandList()?;
        let handles = heaps
            .iter()
            .map(|heap| Some(heap.Heap().clone()))
            .collect::<Vec<_>>();
        unsafe { list.SetDescriptorHeaps(&handles) };
        Ok(())
    }

    pub fn BindPipeline(&self, pipeline: &ID3D12PipelineState) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe { list.SetPipelineState(pipeline) };
        Ok(())
    }

    pub fn BindGraphicsRootSignature(&self, root_signature: &ID3D12RootSignature) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe { list.SetGraphicsRootSignature(root_signature) };
        Ok(())
    }

    pub fn BindGraphicsDescriptorTable(
        &self,
        root_parameter: u32,
        handle: windows::Win32::Graphics::Direct3D12::D3D12_GPU_DESCRIPTOR_HANDLE,
    ) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe { list.SetGraphicsRootDescriptorTable(root_parameter, handle) };
        Ok(())
    }

    pub fn BindVertexBuffer(&self, slot: u32, buffer: &GpuBuffer) -> Result<()> {
        self.BindVertexBufferViews(slot, &[buffer.VertexView()])
    }

    pub fn BindVertexBufferViews(
        &self,
        start_slot: u32,
        views: &[D3D12_VERTEX_BUFFER_VIEW],
    ) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe { list.IASetVertexBuffers(start_slot, Some(views)) };
        Ok(())
    }

    pub fn BindIndexBuffer(
        &self,
        buffer: &GpuBuffer,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    ) -> Result<()> {
        let list = self.ActiveCommandList()?;
        let view = buffer.IndexView(format);
        unsafe { list.IASetIndexBuffer(Some(&view)) };
        Ok(())
    }

    pub fn SetPrimitiveTopology(&self, topology: D3D_PRIMITIVE_TOPOLOGY) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe { list.IASetPrimitiveTopology(topology) };
        Ok(())
    }

    pub fn CopyBufferRegion(
        &self,
        destination: &GpuBuffer,
        destination_offset: u64,
        source: &GpuBuffer,
        source_offset: u64,
        bytes: u64,
    ) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe {
            list.CopyBufferRegion(
                destination.Resource(),
                destination_offset,
                source.Resource(),
                source_offset,
                bytes,
            )
        };
        Ok(())
    }

    pub fn Draw(
        &self,
        vertex_count: u32,
        instance_count: u32,
        first_vertex: u32,
        first_instance: u32,
    ) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe { list.DrawInstanced(vertex_count, instance_count, first_vertex, first_instance) };
        Ok(())
    }

    pub fn DrawIndexed(
        &self,
        index_count: u32,
        instance_count: u32,
        first_index: u32,
        base_vertex: i32,
        first_instance: u32,
    ) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe {
            list.DrawIndexedInstanced(
                index_count,
                instance_count,
                first_index,
                base_vertex,
                first_instance,
            )
        };
        Ok(())
    }

    pub fn Dispatch(&self, groups_x: u32, groups_y: u32, groups_z: u32) -> Result<()> {
        let list = self.ActiveCommandList()?;
        unsafe { list.Dispatch(groups_x, groups_y, groups_z) };
        Ok(())
    }

    fn ActiveCommandList(&self) -> Result<&ID3D12GraphicsCommandList> {
        if !self.FrameOpen {
            return Err(Error::new(
                E_FAIL,
                "DX12 resource binding requires an open render frame",
            ));
        }
        self.CommandList
            .as_ref()
            .ok_or_else(|| Error::new(E_FAIL, "DX12 context has not been initialized"))
    }

    fn Fence(&self, queue_type: QueueType) -> Option<&ID3D12Fence> {
        match queue_type {
            QueueType::Graphics => self.GraphicsFence.as_ref(),
            QueueType::Compute => self.ComputeFence.as_ref(),
            QueueType::Copy => self.CopyFence.as_ref(),
        }
    }

    fn CurrentRtv(&self) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let start = unsafe {
            self.RtvHeap
                .as_ref()
                .expect("initialized RTV heap")
                .GetCPUDescriptorHandleForHeapStart()
        };
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start.ptr + (self.FrameIndex * self.RtvDescriptorSize) as usize,
        }
    }

    fn PresentSwapChain(&self) -> Result<()> {
        self.RequireInitialized()?;
        let sync_interval = u32::from(self.Config.VSync);
        unsafe {
            self.SwapChain
                .as_ref()
                .expect("initialized swap chain")
                .Present(sync_interval, DXGI_PRESENT(0))
                .ok()
        }
    }

    fn RequireInitialized(&self) -> Result<()> {
        if self.Initialized {
            Ok(())
        } else {
            Err(Error::new(E_FAIL, "DX12 context has not been initialized"))
        }
    }

    fn RecordTransition(
        list: &ID3D12GraphicsCommandList,
        resource: &ID3D12Resource,
        before: D3D12_RESOURCE_STATES,
        after: D3D12_RESOURCE_STATES,
    ) {
        if before == after {
            return;
        }
        let transition = D3D12_RESOURCE_TRANSITION_BARRIER {
            pResource: ManuallyDrop::new(Some(resource.clone())),
            Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
            StateBefore: before,
            StateAfter: after,
        };
        let mut barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: ManuallyDrop::new(transition),
            },
        };
        unsafe {
            list.ResourceBarrier(&[barrier.clone()]);
            // The generated ABI type wraps COM fields in ManuallyDrop. Release
            // the temporary clone once the command has been recorded.
            let transition = &mut *barrier.Anonymous.Transition;
            ManuallyDrop::drop(&mut transition.pResource);
        }
    }
}

impl Drop for Dx12Context {
    fn drop(&mut self) {
        let _ = self.WaitIdle();
        if let Some(event) = self.FenceEvent.take() {
            unsafe {
                let _ = CloseHandle(event);
            }
        }
    }
}

fn CreateQueue(
    device: &ID3D12Device,
    queue_type: windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE,
) -> Result<ID3D12CommandQueue> {
    let desc = D3D12_COMMAND_QUEUE_DESC {
        Type: queue_type,
        ..Default::default()
    };
    unsafe { device.CreateCommandQueue(&desc) }
}

const fn QueueIndex(queue_type: QueueType) -> usize {
    match queue_type {
        QueueType::Graphics => 0,
        QueueType::Compute => 1,
        QueueType::Copy => 2,
    }
}

fn SelectAdapterAndCreateDevice(factory: &IDXGIFactory4) -> Result<(IDXGIAdapter1, ID3D12Device)> {
    let mut index = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
        index += 1;
        let desc = unsafe { adapter.GetDesc1()? };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }

        let mut device = None;
        if unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }.is_ok() {
            return Ok((adapter, device.expect("device creation succeeded")));
        }
    }
    Err(Error::new(
        E_FAIL,
        "no hardware adapter supporting DirectX 12 was found",
    ))
}
