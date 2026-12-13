//! Manual read-only preview against a connected calculator and a locally supplied ROM.

use std::path::PathBuf;
use std::time::Duration;

use tiboy_link_core::engine::Engine;
use tiboy_link_core::usb::Source;

#[tokio::test]
#[ignore = "requires one connected TI-84 Plus CE and TIBOY_TEST_CRYSTAL_ROM"]
async fn crystal_setup_previews_over_usb() {
    let rom = PathBuf::from(std::env::var_os("TIBOY_TEST_CRYSTAL_ROM").unwrap());
    let scratch = std::env::temp_dir().join(format!("tiboy-setup-preview-{}", std::process::id()));
    let data = scratch.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), r#"{"autoBackup":false,"setupSeen":true}"#).unwrap();
    let engine = Engine::start(Source::Usb, &scratch.join("saves"), &data).unwrap();
    let calc = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            let state = engine.snapshot();
            if state.calcs.len() == 1 {
                let c = &state.calcs[0];
                if c.device_id.is_some() && c.job.is_none() {
                    break c.clone();
                }
                if let Some(error) = &c.error {
                    panic!("USB file listing failed: {error}");
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }).await.expect("expected one readable calculator at the TI-OS home screen");
    let plan = engine.preview_setup(&calc.port, calc.device_id.as_deref().unwrap(), &rom).await.unwrap();
    let after = engine.snapshot();
    assert!(after.backups.is_empty(), "preview does not make or write saves");
    let result = serde_json::to_value(plan).unwrap();
    assert!(result["freeArchive"].is_u64(), "TI-OS reports available Archive");
    println!("{} OS {}: {result}", calc.model.unwrap(), calc.os.unwrap());
}
