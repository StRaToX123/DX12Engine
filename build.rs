fn main() {
    println!("cargo:rerun-if-changed=native/d3d12ma_bridge.cpp");
    println!("cargo:rerun-if-changed=third_party/graphics/memory_allocator/src/D3D12MemAlloc.h");
    println!("cargo:rerun-if-changed=third_party/graphics/memory_allocator/src/D3D12MemAlloc.cpp");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .warnings(false)
        .include("third_party/graphics/memory_allocator/src")
        .file("third_party/graphics/memory_allocator/src/D3D12MemAlloc.cpp")
        .file("third_party/graphics/memory_allocator/d3d12ma_bridge.cpp")
        .compile("d3d12ma");

    println!("cargo:rustc-link-lib=d3d12");
    println!("cargo:rustc-link-lib=dxgi");
}
