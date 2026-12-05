use anyhow::Result;
use maclive_core::StreamOptions;
use maclive_core::storage::AppSettings;
use maclive_plugin::manager::PluginService;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter("info,maclive_plugin=info")
        .init();

    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://live.bilibili.com/24158116".to_string());

    let service = PluginService::start(AppSettings::default())?;
    let plugins = service.list_plugins().await;
    println!("Loaded {} plugins:", plugins.len());
    for p in &plugins {
        println!("  - {} ({}) v{}", p.name, p.id, p.version);
    }

    let resolved = service
        .resolve_room(input.clone(), StreamOptions::default())
        .await?;
    println!("Plugin: {}", resolved.plugin_id);
    println!("RoomInfo: {:#?}", resolved.room);
    println!("Found {} stream sources:", resolved.streams.len());
    for s in &resolved.streams {
        println!(
            "  - [{}] {} ({:?}, qn={}, codec={:?}) -> {}",
            s.id,
            s.label,
            s.protocol,
            s.quality,
            s.codec,
            &s.url[..s.url.len().min(96)]
        );
    }

    if std::env::var("POC_DANMAKU").ok().as_deref() == Some("1") {
        println!("Connecting danmaku for 10 seconds...");
        let mut rx = service
            .start_danmaku(
                "poc".into(),
                resolved.plugin_id.clone(),
                resolved.room.room_id.clone(),
            )
            .await?;
        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(ev) = rx.recv().await {
                println!(
                    "[DM][{:?}] {}: {}",
                    ev.kind,
                    ev.sender.as_deref().unwrap_or("anon"),
                    ev.plain_text()
                );
            }
        })
        .await;
        service.stop_danmaku("poc".into());
    }

    Ok(())
}
