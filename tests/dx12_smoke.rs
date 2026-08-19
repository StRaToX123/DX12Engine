use DX12Engine::prelude::*;

/// Explicit opt-in because CI runners do not always expose a DX12 adapter.
#[test]
#[ignore = "requires a Windows machine with a DirectX 12 adapter"]
fn InitializesAndPresentsTwoFrames() -> Result<(), String> {
    Application::New()?;
    let application = Application::Get()?;
    application.borrow_mut().Initialize()?;

    for _ in 0..2 {
        let scene = application.borrow_mut().ProcessCurrentScene(1.0 / 60.0)?;
        GraphicsManager::Instance()
            .SubmitScene(scene)
            .map_err(|error| error.to_string())?;
    }

    GraphicsManager::Instance()
        .Flush()
        .map_err(|error| error.to_string())?;
    assert_eq!(GraphicsManager::Instance().Stats().renderedFrames, 2);
    Ok(())
}
