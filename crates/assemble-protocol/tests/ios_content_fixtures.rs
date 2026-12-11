//! 推送类别和示例由 Rust 导出，手机不能另存一份漂移的线协议。
use assemble_protocol::{content::ContentResource, events::Event};

#[test]
fn content_event_phone_fixture_matches_the_wire_format() {
    let value = serde_json::json!({
        "resources": ContentResource::ALL,
        "hello": Event::Hello { device_id: "phone-fixture".into() },
        "events": ContentResource::ALL.map(|resource| Event::ContentChanged { resource }),
    });
    let rendered = format!("{}\n", serde_json::to_string_pretty(&value).unwrap());
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/ios/Fixtures/content.json");
    if std::env::var_os("ASSEMBLE_UPDATE_FIXTURES").is_some_and(|value| value == "1") {
        std::fs::write(path, rendered).unwrap();
    } else {
        assert_eq!(std::fs::read_to_string(path).unwrap(), rendered);
    }
}
