use anyhow::Result;
use maclive_core::ProxyPolicy;
use maclive_player::MpvPlayer;
use maclive_player::proxy::StreamProxy;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() -> Result<()> {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8".to_string());

    let proxy = StreamProxy::start().await?;
    let proxied = proxy.register_stream(url.clone(), HashMap::new(), &ProxyPolicy::InheritSystem)?;
    println!("StreamProxy URL: {proxied} -> {url}");

    let player = MpvPlayer::new(1280, 720)?;
    println!("Loaded libmpv: {}", player.libmpv_path().display());
    println!("Render mode: {}", player.render_mode().as_str());

    player.load_url(&proxied)?;

    let start = Instant::now();
    let timeout = Duration::from_secs(12);
    while start.elapsed() < timeout {
        let frames = player.frame_count();
        if frames >= 10 {
            let pb = player.latest_frame().expect("frame should exist");
            println!(
                "SUCCESS: decoded {frames} frames into IOSurface-backed CVPixelBuffer ({}x{}) in {:.2}s",
                pb.get_width(),
                pb.get_height(),
                start.elapsed().as_secs_f32()
            );
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    anyhow::bail!(
        "timed out waiting for frames (got {} frames)",
        player.frame_count()
    );
}
